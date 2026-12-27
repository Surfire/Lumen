use super::{ScanProgressReporter, Scope};
use anyhow::Result;
use std::path::Path;

#[cfg(target_os = "macos")]
mod fsevents;
#[cfg(target_os = "macos")]
mod resume;
#[cfg(any(windows, test))]
pub(crate) mod windows;

#[cfg(target_os = "macos")]
pub(crate) use engine::checkpoint_before_scan;
#[cfg(windows)]
pub(crate) use engine::execute_windows_scan_with_policy;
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

/// Cooperative stop handle that wakes an idle watcher immediately without periodic polling.
#[derive(Default)]
pub struct WatchStop {
    stopped: std::sync::atomic::AtomicBool,
    #[cfg(any(target_os = "macos", windows))]
    waker: std::sync::Mutex<Option<std::sync::mpsc::SyncSender<engine::Event>>>,
}

impl WatchStop {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop(&self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
        #[cfg(any(target_os = "macos", windows))]
        if let Ok(guard) = self.waker.lock()
            && let Some(sender) = guard.as_ref()
        {
            let _ = sender.try_send(engine::Event::Stop);
        }
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(std::sync::atomic::Ordering::Acquire)
    }

    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(crate) fn atomic_flag(&self) -> &std::sync::atomic::AtomicBool {
        &self.stopped
    }

    #[cfg(any(target_os = "macos", windows))]
    fn attach(&self, sender: std::sync::mpsc::SyncSender<engine::Event>) {
        if let Ok(mut guard) = self.waker.lock() {
            if self.is_stopped() {
                let _ = sender.try_send(engine::Event::Stop);
            }
            *guard = Some(sender);
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn detach(&self) {
        if let Ok(mut guard) = self.waker.lock() {
            *guard = None;
        }
    }
}

pub fn watch_with_launch_progress(
    database: &Path,
    scope: &Scope,
    progress: Option<&ScanProgressReporter>,
    guarded_cache: bool,
    emit: impl FnMut(WatchEvent) -> Result<()>,
) -> Result<()> {
    watch_with_stop(database, scope, progress, guarded_cache, None, emit)
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn watch_with_stop(
    _: &Path,
    _: &Scope,
    _: Option<&ScanProgressReporter>,
    _: bool,
    _: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    _: impl FnMut(WatchEvent) -> Result<()>,
) -> Result<()> {
    anyhow::bail!(
        "live indexing currently requires macOS FSEvents or Windows ReadDirectoryChangesW"
    );
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn watch_with_control(
    _: &Path,
    _: &Scope,
    _: Option<&ScanProgressReporter>,
    _: bool,
    _: Option<std::sync::Arc<WatchStop>>,
    _: impl FnMut(WatchEvent) -> Result<()>,
) -> Result<()> {
    anyhow::bail!(
        "live indexing currently requires macOS FSEvents or Windows ReadDirectoryChangesW"
    );
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn watch_with_policy(
    _: &Path,
    _: &Scope,
    _: Option<&ScanProgressReporter>,
    _: bool,
    _: Option<std::sync::Arc<WatchStop>>,
    _: crate::WindowsInitialIndexPolicy,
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
    use super::{Path, Result, ScanProgressReporter, Scope, WatchEvent, WatchStop};
    #[cfg(target_os = "macos")]
    use super::{fsevents, resume as backend};
    #[cfg(target_os = "macos")]
    use crate::index::reconcile_tracked;
    use crate::index::{
        Coverage, apply_changes_tracked, index_is_complete_conn, restrict_scope, startup_scope,
    };
    #[cfg(windows)]
    use crate::index::{
        MftVolumeIngestOutcome, VolumeInitialScanTelemetry, WindowsInitialIndexPolicy,
        commit_scan_with_windows_checkpoints, reconcile_mft_roots_tracked,
        reconcile_roots_tracked_with_stop,
    };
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

    #[cfg(test)]
    #[derive(Default)]
    pub(super) struct TestClock {
        offset_ns: std::sync::atomic::AtomicU64,
    }

    #[cfg(test)]
    impl TestClock {
        #[cfg_attr(windows, allow(dead_code))]
        pub(super) fn advance(&self, delta: Duration) {
            let nanos = u64::try_from(delta.as_nanos()).unwrap_or(u64::MAX);
            self.offset_ns.fetch_add(nanos, Ordering::AcqRel);
        }

        fn at(&self, now: Instant) -> Instant {
            now + Duration::from_nanos(self.offset_ns.load(Ordering::Acquire))
        }
    }

    pub(super) struct MaintenancePolicy {
        pub(super) periodic: Duration,
        pub(super) recovery_cooldown: Duration,
        pub(super) persistent: bool,
        pub(super) guarded_cache: bool,
        #[cfg(test)]
        pub(super) min_update_interval: Duration,
        #[cfg(test)]
        pub(super) burst_quiet: Duration,
        #[cfg(test)]
        pub(super) burst_max_hold: Duration,
        #[cfg(test)]
        pub(super) periodic_clock: Option<Arc<TestClock>>,
    }

    pub(super) const MIN_UPDATE_INTERVAL: Duration = Duration::from_millis(300);
    #[cfg(target_os = "macos")]
    pub(super) const NOOP_CURSOR_SAVE_INTERVAL: Duration = Duration::from_secs(20);
    pub(super) const QUEUE_CAPACITY: usize = 32_768;
    const BATCH_SIZE: usize = 512;
    pub(super) const REPLAY_LIMIT: Duration = Duration::from_secs(4);
    const MAX_PERSISTED_RECONCILIATION_AGE: Duration = Duration::from_secs(24 * 60 * 60);
    const BURST_WINDOW: Duration = Duration::from_secs(1);
    pub(super) const BURST_THRESHOLD: usize = 64;
    pub(super) const GLOBAL_BURST_THRESHOLD: usize = 512;
    pub(super) const GLOBAL_BURST_MIN_PARENTS: usize = 4;
    pub(super) const BURST_QUIET: Duration = Duration::from_secs(3);
    pub(super) const BURST_MAX_HOLD: Duration = Duration::from_secs(10);
    pub(super) const MAX_BURST_PARENTS: usize = 256;
    pub(super) const MAX_BURST_PENDING_PER_PARENT: usize = 1024;
    pub(super) const MAX_GLOBAL_BURST_PENDING: usize = 2048;
    const MAX_UNREADABLE_RETRY_TARGETS: usize = 64;
    const UNREADABLE_BACKOFF_CAP_AC: Duration = Duration::from_secs(30 * 60);
    const UNREADABLE_BACKOFF_CAP_BATTERY: Duration = Duration::from_secs(60 * 60);
    const PERIODIC_BATTERY_DEFER_THRESHOLD: Duration = Duration::from_secs(60 * 60);
    const PERIODIC_BATTERY_DEFER_STEP: Duration = Duration::from_secs(30 * 60);
    const PERIODIC_BATTERY_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

    #[derive(Clone, Copy)]
    pub(super) enum StopSignal<'a> {
        Flag(&'a AtomicBool),
        Control(&'a WatchStop),
    }

    impl<'a> StopSignal<'a> {
        fn flag(self) -> &'a AtomicBool {
            match self {
                Self::Flag(flag) => flag,
                Self::Control(ctrl) => ctrl.atomic_flag(),
            }
        }

        fn is_stopped(&self) -> bool {
            self.flag().load(Ordering::Acquire)
        }

        fn needs_poll(&self) -> bool {
            matches!(self, Self::Flag(_))
        }

        fn attach(&self, sender: &SyncSender<Event>) {
            if let Self::Control(ctrl) = self {
                ctrl.attach(sender.clone());
            }
        }

        fn detach(&self) {
            if let Self::Control(ctrl) = self {
                ctrl.detach();
            }
        }
    }

    pub(super) fn backoff_duration(base: Duration, step: u32, cap: Duration) -> Duration {
        let mult = 1u32.checked_shl(step.min(16)).unwrap_or(u32::MAX);
        base.saturating_mul(mult).min(cap.max(base))
    }

    fn unreadable_backoff_cap(periodic: Duration) -> Duration {
        let cap = if platform::on_battery_power() || platform::low_power_mode() {
            UNREADABLE_BACKOFF_CAP_BATTERY
        } else {
            UNREADABLE_BACKOFF_CAP_AC
        };
        cap.min(periodic)
    }

    fn is_covered_by_unreadable(path: &Path, unreadable: &BTreeMap<PathBuf, bool>) -> bool {
        unreadable
            .keys()
            .any(|blocked| path_starts_with(path, blocked))
    }

    fn merge_unreadable_paths(
        unreadable: &mut BTreeMap<PathBuf, bool>,
        paths: Vec<PathBuf>,
    ) -> (bool, bool) {
        let mut added_new = false;
        for path in paths {
            if is_covered_by_unreadable(&path, unreadable) {
                continue;
            }
            unreadable.retain(|existing, _| !path_starts_with(existing, &path));
            if unreadable.len() >= MAX_UNREADABLE_RETRY_TARGETS {
                return (added_new, true);
            }
            unreadable.insert(path, true);
            added_new = true;
        }
        (added_new, false)
    }

    pub(super) struct BurstWindow {
        started: Instant,
        last_event: Instant,
        pub(super) pending: BTreeMap<PathBuf, bool>,
        pub(super) collapsed: bool,
    }

    impl BurstWindow {
        fn deadline(&self, quiet: Duration, max_hold: Duration) -> Instant {
            (self.last_event + quiet).min(self.started + max_hold)
        }
    }

    pub(super) struct ParentBurstState {
        recent: VecDeque<Instant>,
        last_seen_seq: u64,
        pub(super) burst: Option<BurstWindow>,
    }

    /// Coalesces FSEvents write storms both per parent directory and across
    /// multiple directories (global rate burst) while leaving low-rate edits
    /// and `rearm` events completely unbuffered.
    pub(super) struct BurstCoalescer {
        pub(super) parents: HashMap<PathBuf, ParentBurstState>,
        pub(super) seq: u64,
        global_recent: VecDeque<Instant>,
        pub(super) global_burst: Option<BurstWindow>,
        #[cfg(test)]
        quiet: Duration,
        #[cfg(test)]
        max_hold: Duration,
    }

    impl BurstCoalescer {
        #[cfg(any(not(test), target_os = "macos"))]
        pub(super) fn new() -> Self {
            Self {
                parents: HashMap::new(),
                seq: 0,
                global_recent: VecDeque::new(),
                global_burst: None,
                #[cfg(test)]
                quiet: BURST_QUIET,
                #[cfg(test)]
                max_hold: BURST_MAX_HOLD,
            }
        }

        #[cfg(test)]
        pub(super) fn with_bounds(quiet: Duration, max_hold: Duration) -> Self {
            Self {
                parents: HashMap::new(),
                seq: 0,
                global_recent: VecDeque::new(),
                global_burst: None,
                quiet,
                max_hold,
            }
        }

        fn quiet(&self) -> Duration {
            #[cfg(test)]
            {
                self.quiet
            }
            #[cfg(not(test))]
            {
                BURST_QUIET
            }
        }

        fn max_hold(&self) -> Duration {
            #[cfg(test)]
            {
                self.max_hold
            }
            #[cfg(not(test))]
            {
                BURST_MAX_HOLD
            }
        }

        pub(super) fn clear(&mut self) {
            self.parents.clear();
            self.global_recent.clear();
            self.global_burst = None;
        }

        #[cfg_attr(windows, allow(dead_code))]
        pub(super) fn has_pending(&self) -> bool {
            self.global_burst
                .as_ref()
                .is_some_and(|b| !b.pending.is_empty())
                || self
                    .parents
                    .values()
                    .any(|state| state.burst.as_ref().is_some_and(|b| !b.pending.is_empty()))
        }

        pub(super) fn next_deadline(&self) -> Option<Instant> {
            let (quiet, max_hold) = (self.quiet(), self.max_hold());
            self.parents
                .values()
                .filter_map(|state| {
                    state
                        .burst
                        .as_ref()
                        .map(|burst| burst.deadline(quiet, max_hold))
                })
                .chain(
                    self.global_burst
                        .as_ref()
                        .map(|burst| burst.deadline(quiet, max_hold)),
                )
                .min()
        }

        pub(super) fn flush_due(&mut self, now: Instant, targets: &mut BTreeMap<PathBuf, bool>) {
            let (quiet, max_hold) = (self.quiet(), self.max_hold());
            for state in self.parents.values_mut() {
                if state
                    .burst
                    .as_ref()
                    .is_some_and(|burst| now >= burst.deadline(quiet, max_hold))
                    && let Some(burst) = state.burst.take()
                {
                    for (path, subtree) in burst.pending {
                        merge_target(targets, path, subtree);
                    }
                }
            }
            if self
                .global_burst
                .as_ref()
                .is_some_and(|burst| now >= burst.deadline(quiet, max_hold))
                && let Some(burst) = self.global_burst.take()
            {
                for (path, subtree) in burst.pending {
                    merge_target(targets, path, subtree);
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
                self.observe_global(now);
            }
            for change in batch.drain(..) {
                let parent = parent_key(&change.path);
                if let Some(burst) = self
                    .parents
                    .get_mut(parent)
                    .and_then(|state| state.burst.as_mut())
                {
                    if burst.collapsed {
                        continue;
                    }
                    if burst.pending.len() >= MAX_BURST_PENDING_PER_PARENT
                        && !burst.pending.contains_key(&change.path)
                    {
                        burst.pending.clear();
                        burst.pending.insert(parent.to_path_buf(), true);
                        burst.collapsed = true;
                        continue;
                    }
                    merge_target(&mut burst.pending, change.path, change.subtree);
                } else if let Some(global) = self.global_burst.as_mut() {
                    if !global.collapsed
                        && global.pending.len() >= MAX_GLOBAL_BURST_PENDING
                        && !global.pending.contains_key(&change.path)
                    {
                        let existing = std::mem::take(&mut global.pending);
                        for (path, _) in existing {
                            merge_target(
                                &mut global.pending,
                                parent_key(&path).to_path_buf(),
                                true,
                            );
                        }
                        global.collapsed = true;
                    }
                    if global.collapsed {
                        let pbuf = parent.to_path_buf();
                        if global.pending.len() >= MAX_GLOBAL_BURST_PENDING
                            && !global.pending.contains_key(&pbuf)
                        {
                            merge_target(targets, pbuf, true);
                        } else {
                            merge_target(&mut global.pending, pbuf, true);
                        }
                    } else {
                        merge_target(&mut global.pending, change.path, change.subtree);
                    }
                } else {
                    add_target(targets, change);
                }
            }
        }

        fn observe_global(&mut self, now: Instant) {
            while self
                .global_recent
                .front()
                .is_some_and(|&ts| now.saturating_duration_since(ts) >= BURST_WINDOW)
            {
                self.global_recent.pop_front();
            }
            self.global_recent.push_back(now);
            if self.global_recent.len() > GLOBAL_BURST_THRESHOLD + 1 {
                self.global_recent.pop_front();
            }
            if let Some(burst) = &mut self.global_burst {
                burst.last_event = now;
            } else if self.global_recent.len() > GLOBAL_BURST_THRESHOLD {
                let active_parents = self
                    .parents
                    .values()
                    .filter(|s| {
                        s.recent
                            .back()
                            .is_some_and(|&ts| now.saturating_duration_since(ts) < BURST_WINDOW)
                    })
                    .count();
                if active_parents >= GLOBAL_BURST_MIN_PARENTS {
                    self.global_burst = Some(BurstWindow {
                        started: now,
                        last_event: now,
                        pending: BTreeMap::new(),
                        collapsed: false,
                    });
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
            let state = if let Some(state) = self.parents.get_mut(parent) {
                state
            } else {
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
                self.parents
                    .entry(parent.to_path_buf())
                    .or_insert_with(|| ParentBurstState {
                        recent: VecDeque::new(),
                        last_seen_seq: seq,
                        burst: None,
                    })
            };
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
                    collapsed: false,
                });
            }
        }
    }

    fn parent_key(path: &Path) -> &Path {
        path.parent().unwrap_or(path)
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn merge_target(
        targets: &mut BTreeMap<PathBuf, bool>,
        path: PathBuf,
        subtree: bool,
    ) {
        targets
            .entry(path)
            .and_modify(|existing| *existing |= subtree)
            .or_insert(subtree);
    }

    #[cfg(target_os = "macos")]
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

    pub fn watch_with_stop(
        database: &Path,
        scope: &Scope,
        progress: Option<&ScanProgressReporter>,
        guarded_cache: bool,
        stop: Option<Arc<AtomicBool>>,
        emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        let signal = stop.as_deref().map(StopSignal::Flag);
        let policy = crate::WindowsInitialIndexPolicy::default();
        watch_internal(
            database,
            scope,
            progress,
            guarded_cache,
            signal,
            &policy,
            emit,
        )
    }

    pub fn watch_with_control(
        database: &Path,
        scope: &Scope,
        progress: Option<&ScanProgressReporter>,
        guarded_cache: bool,
        stop: Option<Arc<WatchStop>>,
        emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        watch_with_policy(
            database,
            scope,
            progress,
            guarded_cache,
            stop,
            crate::WindowsInitialIndexPolicy::default(),
            emit,
        )
    }

    pub fn watch_with_policy(
        database: &Path,
        scope: &Scope,
        progress: Option<&ScanProgressReporter>,
        guarded_cache: bool,
        stop: Option<Arc<WatchStop>>,
        policy: crate::WindowsInitialIndexPolicy,
        emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        let signal = stop.as_deref().map(StopSignal::Control);
        watch_internal(
            database,
            scope,
            progress,
            guarded_cache,
            signal,
            &policy,
            emit,
        )
    }

    fn watch_internal(
        database: &Path,
        scope: &Scope,
        progress: Option<&ScanProgressReporter>,
        guarded_cache: bool,
        stop: Option<StopSignal<'_>>,
        initial_policy: &crate::WindowsInitialIndexPolicy,
        mut emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        let is_stopped = || stop.is_some_and(|s| s.is_stopped());
        if is_stopped() {
            return Ok(());
        }
        crate::external::check_primary_scope(scope)?;
        #[cfg(target_os = "macos")]
        let _io = platform::NoMaterialization::enter()?;
        let file = absolute(database)?;
        if scope.unspecified() && !file.try_exists()? {
            anyhow::bail!(
                "no saved scope; pass --root or --allow to start an index (use --root / for the startup volume)"
            );
        }
        if is_stopped() {
            return Ok(());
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
            && index_is_complete_conn(&conn)?;
        restrict_scope(&mut conn, &coverage)
            .context("apply watch scope before filesystem traversal")?;
        if is_stopped() {
            return Ok(());
        }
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
            #[cfg(test)]
            min_update_interval: MIN_UPDATE_INTERVAL,
            #[cfg(test)]
            burst_quiet: BURST_QUIET,
            #[cfg(test)]
            burst_max_hold: BURST_MAX_HOLD,
            #[cfg(test)]
            periodic_clock: None,
        };
        backend::install_invalidation(&conn)?;
        let res = maintain_with_stop(
            &mut conn,
            coverage,
            policy,
            initial_policy,
            progress,
            stop,
            start_stream,
            emit,
        );
        if let Some(signal) = stop {
            signal.detach();
        }
        res
    }

    pub(super) struct Subscription<S> {
        sink: Arc<Sink>,
        receiver: Receiver<Event>,
        _stream: S,
        pub(super) journal: Option<backend::Journal>,
        #[cfg(target_os = "macos")]
        pub(super) cursor: u64,
        #[cfg(windows)]
        pub(super) checkpoints: BTreeMap<u8, backend::VolumeCheckpoint>,
    }

    #[cfg(target_os = "macos")]
    struct History {
        targets: BTreeMap<PathBuf, bool>,
        cursor: u64,
        overlap: Option<String>,
    }

    #[cfg(target_os = "macos")]
    impl<S> Subscription<S> {
        pub(super) fn start(
            conn: &mut Connection,
            coverage: &Arc<Coverage>,
            persistent: bool,
            allow_resume: bool,
            start: &impl Fn(&Arc<Sink>, Option<(&backend::Journal, u64)>) -> Result<S>,
        ) -> Result<(Self, bool)> {
            let roots = configured_watches(coverage);
            let db_path = conn_db_path(conn);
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
                    let (sink, receiver) =
                        Sink::new(coverage, roots.clone(), db_path.clone(), true);
                    let start_replay = Some((&journal, cursor));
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

            let (sink, receiver) = Sink::new(coverage, roots, db_path, false);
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

    #[cfg(windows)]
    impl<S> Subscription<S> {
        pub(super) fn start(
            conn: &mut Connection,
            coverage: &Arc<Coverage>,
            persistent: bool,
            allow_resume: bool,
            start: &impl Fn(&Arc<Sink>, Option<(&backend::Journal, u64)>) -> Result<S>,
        ) -> Result<(Self, bool)> {
            let roots = configured_watches(coverage);
            let db_path = conn_db_path(conn);
            let journal = persistent
                .then(|| backend::Journal::open(coverage, &roots))
                .flatten();
            let (sink, receiver) = Sink::new(coverage, roots, db_path, journal.is_some());
            // Start live ReadDirectoryChangesW watchers FIRST so every mutation
            // after the USN fence is buffered in `receiver`.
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
            let checkpoints = journal
                .as_ref()
                .map(backend::Journal::current_checkpoints)
                .unwrap_or_default();
            let attempt_resume = allow_resume && journal.is_some();
            Ok((
                Self {
                    sink,
                    receiver,
                    _stream: stream,
                    journal,
                    checkpoints,
                },
                attempt_resume,
            ))
        }

        // Returns None if the baseline cannot be trusted. Bound the drain to the
        // maximum backlog already present, so live writers cannot starve startup.
        fn drain_before_ready(
            &self,
            conn: &mut Connection,
        ) -> Result<Option<(Vec<PathBuf>, bool)>> {
            let mut targets = BTreeMap::new();
            for event in self.receiver.try_iter().take(QUEUE_CAPACITY) {
                match event {
                    Event::Change(change) if !change.rearm && !change.uncertain => {
                        add_target(&mut targets, change);
                    }
                    Event::Change(_) | Event::Lost => return Ok(None),
                    Event::Stop => break,
                }
            }
            if self.sink.is_lost() {
                return Ok(None);
            }
            if targets.is_empty() {
                return Ok(Some((Vec::new(), false)));
            }
            let outcome = apply_changes_tracked(conn, &self.sink.coverage, targets)
                .context("apply queued Windows watch backlog before Ready")?;
            report_unreadable(&outcome.stats);
            Ok((!self.sink.is_lost())
                .then_some((outcome.unreadable_paths, outcome.unreadable_overflow)))
        }

        fn save_checkpoints(
            &mut self,
            conn: &Connection,
            checkpoints: BTreeMap<u8, backend::VolumeCheckpoint>,
        ) -> Result<()> {
            backend::Journal::save_checkpoints(conn, &self.sink.coverage.scope, &checkpoints)?;
            self.checkpoints = checkpoints;
            Ok(())
        }
    }

    #[cfg(windows)]
    struct SingleVolumeBuildResult {
        stats: ScanStats,
        readable_roots: usize,
        unreadable_paths: Vec<PathBuf>,
        unreadable_overflow: bool,
        checkpoint: Option<backend::VolumeCheckpoint>,
        telemetry: VolumeInitialScanTelemetry,
        cancelled: bool,
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    fn build_single_windows_volume(
        conn: &mut Connection,
        coverage: &Coverage,
        drive: u8,
        vol_roots: &[PathBuf],
        vol: Option<&backend::VolumeJournal>,
        policy: &WindowsInitialIndexPolicy,
        recovery_reason: Option<String>,
        progress: Option<&ScanProgressReporter>,
        stop: Option<StopSignal<'_>>,
        sink_lost: Option<&AtomicBool>,
    ) -> Result<SingleVolumeBuildResult> {
        let drive_label = format!("{}:", drive as char);
        let started = Instant::now();
        let requested_engine = if policy.mft_enabled {
            "mft"
        } else {
            "standard"
        }
        .to_string();
        let stop_ctrl = match stop {
            Some(StopSignal::Control(ctrl)) => Some(ctrl),
            _ => None,
        };
        let is_stopped = || stop.is_some_and(|s| s.is_stopped());
        let is_lost = || sink_lost.is_some_and(|flag| flag.load(Ordering::Acquire));

        let mut telemetry = VolumeInitialScanTelemetry {
            drive: drive_label,
            requested_engine,
            effective_engine: "standard".to_string(),
            fallback_reason: None,
            phase: "probing".to_string(),
            recovery_reason,
            ..VolumeInitialScanTelemetry::default()
        };

        if is_stopped() {
            telemetry.phase = "cancelled".to_string();
            telemetry.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            return Ok(SingleVolumeBuildResult {
                stats: ScanStats::default(),
                readable_roots: 0,
                unreadable_paths: Vec::new(),
                unreadable_overflow: false,
                checkpoint: None,
                telemetry,
                cancelled: true,
            });
        }

        // Capture fixed baseline U0 before any MFT enumeration.
        let baseline_u0 = vol.and_then(|v| {
            let live = v.query_live_bounds()?;
            (live.journal_id == v.identity.journal_id && live.next_usn > 0)
                .then_some(live.next_usn as u64)
        });
        telemetry.baseline_usn = baseline_u0;

        // Try MFT + USN atomic handoff when enabled, provider present, and NTFS USN journal active.
        if policy.mft_enabled {
            if let (Some(provider), Some(vol_journal), Some(u0)) =
                (policy.provider.as_deref(), vol, baseline_u0)
            {
                telemetry.phase = "enumerating".to_string();
                match reconcile_mft_roots_tracked(
                    conn,
                    coverage,
                    vol_roots,
                    drive,
                    provider,
                    Some(vol_journal.identity.journal_id),
                    Some(u0 as i64),
                    progress,
                    stop_ctrl,
                )? {
                    MftVolumeIngestOutcome::Cancelled => {
                        // An independent provider cancellation has no WatchStop
                        // for the outer watch loop to observe.
                        anyhow::ensure!(is_stopped(), "Windows MFT enumeration cancelled");
                        telemetry.phase = "cancelled".to_string();
                        telemetry.elapsed_ms =
                            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                        return Ok(SingleVolumeBuildResult {
                            stats: ScanStats::default(),
                            readable_roots: 0,
                            unreadable_paths: Vec::new(),
                            unreadable_overflow: false,
                            checkpoint: None,
                            telemetry,
                            cancelled: true,
                        });
                    }
                    MftVolumeIngestOutcome::Fallback { reason } => {
                        telemetry.fallback_reason = Some(reason);
                    }
                    MftVolumeIngestOutcome::Completed { outcome, summary } => {
                        telemetry.effective_engine = "mft".to_string();
                        telemetry.enumerated = summary.enumerated;
                        telemetry.peak_working_set_bytes = summary.peak_working_set_bytes;
                        telemetry.phase = "replaying_usn".to_string();

                        // Verify U0 / JournalId consistency and replay [U0, U1) atomically.
                        let journal_matches = summary.journal_id == vol_journal.identity.journal_id
                            && summary.baseline_usn == u0 as i64;
                        let live_after_enum = vol_journal.query_live_bounds();
                        let bounds_valid = live_after_enum.is_some_and(|live| {
                            let min_valid = live.first_usn.max(live.lowest_valid_usn);
                            live.journal_id == vol_journal.identity.journal_id
                                && live.first_usn >= 0
                                && live.lowest_valid_usn >= 0
                                && live.next_usn >= u0 as i64
                                && u0 >= min_valid as u64
                        });

                        if journal_matches && bounds_valid && vol_journal.unchanged(coverage) {
                            let running = AtomicBool::new(false);
                            let replay_stop = stop.map_or(&running, StopSignal::flag);
                            match vol_journal.replay_into_targets(u0, coverage, replay_stop) {
                                backend::VolumeReplayOutcome::Stopped => {
                                    telemetry.phase = "cancelled".to_string();
                                    telemetry.elapsed_ms =
                                        u64::try_from(started.elapsed().as_millis())
                                            .unwrap_or(u64::MAX);
                                    return Ok(SingleVolumeBuildResult {
                                        stats: outcome.stats,
                                        readable_roots: outcome.readable_roots,
                                        unreadable_paths: outcome.unreadable_paths,
                                        unreadable_overflow: outcome.unreadable_overflow,
                                        checkpoint: None,
                                        telemetry,
                                        cancelled: true,
                                    });
                                }
                                backend::VolumeReplayOutcome::Replayed {
                                    targets,
                                    end_usn,
                                    replayed_records,
                                } => {
                                    telemetry.replayed_changes = replayed_records;
                                    let mut total_stats = outcome.stats;
                                    let mut unreadable_paths = outcome.unreadable_paths;
                                    let mut unreadable_overflow = outcome.unreadable_overflow;
                                    let mut replay_unreadable = false;
                                    if !targets.is_empty() {
                                        let delta = apply_changes_tracked(conn, coverage, targets)
                                            .context("apply MFT-to-USN handoff delta")?;
                                        report_unreadable(&delta.stats);
                                        replay_unreadable = delta.stats.entries_unreadable != 0
                                            || delta.unreadable_overflow;
                                        total_stats.entries_unreadable +=
                                            delta.stats.entries_unreadable;
                                        total_stats.entries_visited += delta.stats.entries_visited;
                                        unreadable_overflow |= delta.unreadable_overflow;
                                        unreadable_paths.extend(delta.unreadable_paths);
                                    }
                                    let access_ok =
                                        backend::verify_access_for_roots(conn, &vol_journal.roots)?;
                                    let cp = if access_ok
                                        && !replay_unreadable
                                        && total_stats.entries_unreadable == 0
                                        && !unreadable_overflow
                                        && vol_journal.unchanged(coverage)
                                        && !is_lost()
                                    {
                                        Some(backend::VolumeCheckpoint {
                                            identity: vol_journal.identity.clone(),
                                            next_usn: end_usn,
                                        })
                                    } else {
                                        None
                                    };
                                    telemetry.indexed = total_stats.items;
                                    telemetry.skipped =
                                        total_stats.skipped + summary.skipped_cyclic_or_deep;
                                    telemetry.unreadable = total_stats.entries_unreadable;
                                    telemetry.committed_usn = cp.as_ref().map(|c| c.next_usn);
                                    telemetry.phase = "done".to_string();
                                    telemetry.elapsed_ms =
                                        u64::try_from(started.elapsed().as_millis())
                                            .unwrap_or(u64::MAX);
                                    return Ok(SingleVolumeBuildResult {
                                        stats: total_stats,
                                        readable_roots: outcome.readable_roots,
                                        unreadable_paths,
                                        unreadable_overflow,
                                        checkpoint: cp,
                                        telemetry,
                                        cancelled: false,
                                    });
                                }
                                backend::VolumeReplayOutcome::Failed(reason) => {
                                    let msg = format!("usn_handoff_{reason}");
                                    telemetry.fallback_reason = Some(msg.clone());
                                    telemetry.recovery_reason.get_or_insert(msg);
                                }
                            }
                        } else {
                            let msg = "usn_handoff_bounds_changed".to_string();
                            telemetry.fallback_reason = Some(msg.clone());
                            telemetry.recovery_reason.get_or_insert(msg);
                        }
                    }
                }
            } else if policy.provider.is_none() {
                telemetry.fallback_reason = Some("mft_provider_unavailable".to_string());
            } else if vol.is_none() || baseline_u0.is_none() {
                telemetry.fallback_reason = Some("usn_journal_unavailable".to_string());
            }
        }

        // Seamless Standard + USN fence fallback (or requested Standard engine).
        telemetry.effective_engine = "standard".to_string();
        telemetry.phase = "scanning".to_string();
        let fence_cp = vol.and_then(backend::VolumeJournal::current_checkpoint);
        telemetry.baseline_usn = fence_cp.as_ref().map(|c| c.next_usn);
        telemetry.full_scan_count = telemetry.full_scan_count.saturating_add(1);

        let outcome =
            match reconcile_roots_tracked_with_stop(conn, coverage, vol_roots, progress, stop_ctrl)
            {
                Ok(outcome) => outcome,
                Err(err) if is_stopped() => {
                    let _ = err;
                    telemetry.phase = "cancelled".to_string();
                    telemetry.elapsed_ms =
                        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    return Ok(SingleVolumeBuildResult {
                        stats: ScanStats::default(),
                        readable_roots: 0,
                        unreadable_paths: Vec::new(),
                        unreadable_overflow: false,
                        checkpoint: None,
                        telemetry,
                        cancelled: true,
                    });
                }
                Err(err) => return Err(err),
            };
        report_unreadable(&outcome.stats);

        let cp = if outcome.stats.entries_unreadable == 0
            && !outcome.unreadable_overflow
            && !is_lost()
            && let Some(cp) = fence_cp
            && vol.is_some_and(|v| v.unchanged(coverage))
        {
            Some(cp)
        } else {
            None
        };
        telemetry.enumerated = outcome.stats.entries_visited;
        telemetry.indexed = outcome.stats.items;
        telemetry.skipped = outcome.stats.skipped;
        telemetry.unreadable = outcome.stats.entries_unreadable;
        telemetry.committed_usn = cp.as_ref().map(|c| c.next_usn);
        telemetry.phase = "done".to_string();
        telemetry.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);

        Ok(SingleVolumeBuildResult {
            stats: outcome.stats,
            readable_roots: outcome.readable_roots,
            unreadable_paths: outcome.unreadable_paths,
            unreadable_overflow: outcome.unreadable_overflow,
            checkpoint: cp,
            telemetry,
            cancelled: false,
        })
    }

    #[cfg(windows)]
    fn merge_scan_stats(dst: &mut ScanStats, src: &ScanStats) {
        dst.items += src.items;
        dst.skipped += src.skipped;
        dst.entries_unreadable += src.entries_unreadable;
        dst.entries_visited += src.entries_visited;
        dst.bulk_directories += src.bulk_directories;
        dst.fallback_directories += src.fallback_directories;
        dst.provider_metadata_only += src.provider_metadata_only;
        dst.placeholders += src.placeholders;
        dst.documents += src.documents;
        dst.documents_not_read += src.documents_not_read;
    }

    #[cfg(windows)]
    pub(crate) fn execute_windows_scan_with_policy(
        conn: &mut Connection,
        coverage: &Coverage,
        progress: Option<&ScanProgressReporter>,
        stop: Option<&WatchStop>,
        policy: &WindowsInitialIndexPolicy,
    ) -> Result<(ScanStats, Vec<PathBuf>, bool)> {
        backend::install_invalidation(conn)?;
        let roots = configured_watches(coverage);
        let journal = backend::Journal::open(coverage, &roots);
        let signal = stop.map(StopSignal::Control);
        let saved = BTreeMap::new();
        let (stats, unreadable, overflow, _checkpoints, cancelled) = execute_windows_initial_build(
            conn,
            coverage,
            true,
            progress,
            signal,
            policy,
            journal.as_ref(),
            None,
            None,
            &saved,
        )?;
        if cancelled {
            anyhow::bail!("scan cancelled");
        }
        Ok((stats, unreadable, overflow))
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn execute_windows_initial_build(
        conn: &mut Connection,
        coverage: &Coverage,
        manual: bool,
        progress: Option<&ScanProgressReporter>,
        stop: Option<StopSignal<'_>>,
        policy: &WindowsInitialIndexPolicy,
        journal: Option<&backend::Journal>,
        sink_lost: Option<&AtomicBool>,
        existing_building: Option<backend::InitialBuildState>,
        saved_checkpoints: &BTreeMap<u8, backend::VolumeCheckpoint>,
    ) -> Result<(
        ScanStats,
        Vec<PathBuf>,
        bool,
        BTreeMap<u8, backend::VolumeCheckpoint>,
        bool,
    )> {
        let started = Instant::now();
        let is_stopped = || stop.is_some_and(|s| s.is_stopped());
        let stop_ctrl = match stop {
            Some(StopSignal::Control(ctrl)) => Some(ctrl),
            _ => None,
        };
        if let Some(progress) = progress {
            progress.phase(ScanPhase::Scanning, 0, None);
        }

        let (by_drive, untracked_roots) = backend::partition_roots_by_drive(&coverage.scope.roots);
        let recovering_incomplete = existing_building
            .as_ref()
            .is_some_and(|prev| prev.scope == coverage.scope);
        let mut building = match existing_building {
            Some(prev) if prev.scope == coverage.scope => prev,
            _ => {
                let mut volumes = BTreeMap::new();
                for &drive in by_drive.keys() {
                    let vol = journal.and_then(|j| j.volumes.get(&drive));
                    let baseline_usn = vol.and_then(|v| {
                        let live = v.query_live_bounds()?;
                        (live.journal_id == v.identity.journal_id && live.next_usn > 0)
                            .then_some(live.next_usn as u64)
                    });
                    volumes.insert(
                        drive,
                        backend::VolumeBuildRecord {
                            drive,
                            identity: vol.map(|v| v.identity.clone()),
                            baseline_usn,
                            engine: if policy.mft_enabled {
                                "mft".to_string()
                            } else {
                                "standard".to_string()
                            },
                            completed: false,
                            committed_usn: None,
                        },
                    );
                }
                backend::InitialBuildState {
                    scope: coverage.scope.clone(),
                    volumes,
                    untracked_completed: untracked_roots.is_empty(),
                }
            }
        };

        // Persist `building` before any enumeration so a crash or cancel never appears Ready.
        backend::save_building_state(conn, &building)?;

        let mut total_stats = ScanStats {
            roots: coverage
                .scope
                .roots
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
            ..ScanStats::default()
        };
        let mut total_readable_roots = 0usize;
        let mut unreadable_paths = Vec::new();
        let mut unreadable_overflow = false;
        // Keep valid progress for later drives even if we crash again while
        // rebuilding an earlier one. Older builds can leave unrelated cursors.
        let mut final_checkpoints = saved_checkpoints.clone();
        final_checkpoints.retain(|drive, cp| {
            by_drive.contains_key(drive)
                && building
                    .volumes
                    .get(drive)
                    .is_some_and(|record| record.owns_checkpoint(cp))
        });
        let mut telemetries: Vec<VolumeInitialScanTelemetry> = Vec::with_capacity(by_drive.len());

        for (drive, vol_roots) in &by_drive {
            if is_stopped() {
                policy.emit_telemetry(telemetries);
                return Ok((
                    total_stats,
                    unreadable_paths,
                    unreadable_overflow,
                    final_checkpoints,
                    true,
                ));
            }
            // A journal may cover only some configured roots on this drive.
            // A cursor for that subset cannot certify the rest after a crash.
            let vol = journal
                .filter(|j| {
                    !j.untracked_roots.iter().any(|root| {
                        backend::drive_letter_from_str(&root.to_string_lossy()) == Some(*drive)
                    })
                })
                .and_then(|j| j.volumes.get(drive));
            let previously_completed = building.volumes.get(drive).is_some_and(|rec| rec.completed);

            // Crash-recovery fast path: if this drive already finished before crash and its
            // saved USN cursor is still valid, replay ONLY its delta instead of rescanning!
            let mut resumed_this_drive = false;
            let mut rebuild_reason = if recovering_incomplete {
                Some(if previously_completed {
                    "incomplete_initial_build_cursor_invalid".to_string()
                } else {
                    "incomplete_initial_build".to_string()
                })
            } else {
                None
            };

            if previously_completed
                && let Some(vol_journal) = vol
                && let Some(saved_usn) = backend::validate_volume_cursor(
                    &vol_journal.identity,
                    final_checkpoints.get(drive),
                    vol_journal.query_live_bounds(),
                )
            {
                let vol_start = Instant::now();
                let running = AtomicBool::new(false);
                let replay_stop = stop.map_or(&running, StopSignal::flag);
                match vol_journal.replay_into_targets(saved_usn, coverage, replay_stop) {
                    backend::VolumeReplayOutcome::Stopped => {
                        policy.emit_telemetry(telemetries);
                        return Ok((
                            total_stats,
                            unreadable_paths,
                            unreadable_overflow,
                            final_checkpoints,
                            true,
                        ));
                    }
                    backend::VolumeReplayOutcome::Replayed {
                        targets,
                        end_usn,
                        replayed_records,
                    } => {
                        let mut replay_unreadable = false;
                        if !targets.is_empty() {
                            let delta = apply_changes_tracked(conn, coverage, targets)
                                .context("commit recovered volume delta")?;
                            report_unreadable(&delta.stats);
                            merge_scan_stats(&mut total_stats, &delta.stats);
                            replay_unreadable =
                                delta.stats.entries_unreadable != 0 || delta.unreadable_overflow;
                            unreadable_overflow |= delta.unreadable_overflow;
                            unreadable_paths.extend(delta.unreadable_paths);
                        }
                        if !replay_unreadable
                            && backend::verify_access_for_roots(conn, &vol_journal.roots)?
                            && vol_journal.unchanged(coverage)
                            && !sink_lost.is_some_and(|f| f.load(Ordering::Acquire))
                        {
                            let cp = backend::VolumeCheckpoint {
                                identity: vol_journal.identity.clone(),
                                next_usn: end_usn,
                            };
                            final_checkpoints.insert(*drive, cp);
                            if let Some(rec) = building.volumes.get_mut(drive) {
                                rec.committed_usn = Some(end_usn);
                            }
                            total_readable_roots += vol_roots.len();
                            telemetries.push(VolumeInitialScanTelemetry {
                                drive: format!("{}:", *drive as char),
                                requested_engine: if policy.mft_enabled {
                                    "mft".to_string()
                                } else {
                                    "standard".to_string()
                                },
                                effective_engine: "usn_replay".to_string(),
                                fallback_reason: None,
                                phase: "done".to_string(),
                                elapsed_ms: u64::try_from(vol_start.elapsed().as_millis())
                                    .unwrap_or(u64::MAX),
                                baseline_usn: Some(saved_usn),
                                committed_usn: Some(end_usn),
                                replayed_changes: replayed_records,
                                recovery_reason: Some("resumed_completed_volume".to_string()),
                                ..VolumeInitialScanTelemetry::default()
                            });
                            resumed_this_drive = true;
                        } else {
                            rebuild_reason =
                                Some("resumed_volume_access_or_identity_changed".to_string());
                        }
                    }
                    backend::VolumeReplayOutcome::Failed(reason) => {
                        rebuild_reason = Some(format!("resumed_volume_replay_{reason}"));
                    }
                }
            }

            if resumed_this_drive {
                continue;
            }

            let res = build_single_windows_volume(
                conn,
                coverage,
                *drive,
                vol_roots,
                vol,
                policy,
                rebuild_reason,
                progress,
                stop,
                sink_lost,
            )?;
            if res.cancelled {
                telemetries.push(res.telemetry);
                policy.emit_telemetry(telemetries);
                return Ok((
                    total_stats,
                    unreadable_paths,
                    unreadable_overflow,
                    final_checkpoints,
                    true,
                ));
            }
            merge_scan_stats(&mut total_stats, &res.stats);
            total_readable_roots += res.readable_roots;
            unreadable_overflow |= res.unreadable_overflow;
            unreadable_paths.extend(res.unreadable_paths);
            final_checkpoints.remove(drive);
            if let Some(cp) = res.checkpoint {
                final_checkpoints.insert(*drive, cp);
            }
            if let Some(rec) = building.volumes.get_mut(drive) {
                rec.baseline_usn = res.telemetry.baseline_usn;
                rec.identity = vol.map(|v| v.identity.clone());
                rec.engine = res.telemetry.effective_engine.clone();
                rec.completed = true;
                rec.committed_usn = res.telemetry.committed_usn;
            }
            // Persist per-volume progress & valid checkpoints before moving to next drive
            // so a crash on drive #2 never forces a rescan of completed drive #1.
            {
                let tx =
                    conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                backend::save_building_state(&tx, &building)?;
                backend::save_volume_checkpoints(&tx, &coverage.scope, &final_checkpoints)?;
                tx.commit()?;
            }
            telemetries.push(res.telemetry);
        }

        // Without a journal there is no way to replay changes made while offline.
        if !untracked_roots.is_empty() {
            if is_stopped() {
                policy.emit_telemetry(telemetries);
                return Ok((
                    total_stats,
                    unreadable_paths,
                    unreadable_overflow,
                    final_checkpoints,
                    true,
                ));
            }
            match reconcile_roots_tracked_with_stop(
                conn,
                coverage,
                &untracked_roots,
                progress,
                stop_ctrl,
            ) {
                Ok(outcome) => {
                    report_unreadable(&outcome.stats);
                    merge_scan_stats(&mut total_stats, &outcome.stats);
                    total_readable_roots += outcome.readable_roots;
                    unreadable_overflow |= outcome.unreadable_overflow;
                    unreadable_paths.extend(outcome.unreadable_paths);
                    building.untracked_completed = true;
                    backend::save_building_state(conn, &building)?;
                }
                Err(_) if is_stopped() => {
                    policy.emit_telemetry(telemetries);
                    return Ok((
                        total_stats,
                        unreadable_paths,
                        unreadable_overflow,
                        final_checkpoints,
                        true,
                    ));
                }
                Err(err) => return Err(err),
            }
        }

        if is_stopped() {
            policy.emit_telemetry(telemetries);
            return Ok((
                total_stats,
                unreadable_paths,
                unreadable_overflow,
                final_checkpoints,
                true,
            ));
        }

        if sink_lost.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            // The startup loop will re-arm and recover completed drives.
            // Preserve the build marker; don't publish scan or report Done.
            return Ok((
                total_stats,
                unreadable_paths,
                unreadable_overflow,
                final_checkpoints,
                false,
            ));
        }

        total_stats.elapsed_ms = started.elapsed().as_millis();
        let total_entries = total_stats.entries_visited;
        // Final atomic SQLite transaction:
        // 1. Write `info.scan` (trigger deletes stale checkpoints)
        // 2. Write valid `watch_win_usn_v2` checkpoints AFTER `info.scan`
        // 3. Clear `watch_win_initial_build_v1` (`building`)
        commit_scan_with_windows_checkpoints(
            conn,
            coverage,
            &total_stats,
            total_entries,
            total_readable_roots,
            manual,
            &final_checkpoints,
            progress,
        )?;
        policy.emit_telemetry(telemetries);

        Ok((
            total_stats,
            unreadable_paths,
            unreadable_overflow,
            final_checkpoints,
            false,
        ))
    }

    #[cfg(windows)]
    #[allow(clippy::too_many_arguments)]
    fn recover_windows_startup<S>(
        conn: &mut Connection,
        coverage: &Arc<Coverage>,
        sub: &mut Subscription<S>,
        guarded_cache: bool,
        initial_policy: &WindowsInitialIndexPolicy,
        progress: Option<&ScanProgressReporter>,
        stop: Option<StopSignal<'_>>,
    ) -> Result<(bool, Vec<PathBuf>, bool)> {
        let stopped = || stop.is_some_and(|signal| signal.is_stopped());

        // 1. Check for interrupted initial/multi-volume build (`watch_win_initial_build_v1`).
        //    Repair ONLY failed/incomplete volumes while preserving completed ones via USN replay.
        if let Some(building) = backend::load_building_state(conn)? {
            if building.scope == coverage.scope {
                let saved = backend::Journal::load_checkpoints(conn, &coverage.scope)?;
                let (_stats, unreadable, overflow, checkpoints, cancelled) =
                    execute_windows_initial_build(
                        conn,
                        coverage,
                        false,
                        progress,
                        stop,
                        initial_policy,
                        sub.journal.as_ref(),
                        Some(&sub.sink.lost),
                        Some(building),
                        &saved,
                    )?;
                if cancelled || stopped() {
                    return Ok((false, Vec::new(), false));
                }
                sub.checkpoints = checkpoints;
                return Ok((true, unreadable, overflow));
            }
            backend::clear_building_state(conn)?;
            return Ok((false, Vec::new(), false));
        }

        let has_previous_scan: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM info WHERE key='scan')",
            [],
            |r| r.get(0),
        )?;
        if !has_previous_scan {
            return Ok((false, Vec::new(), false));
        }
        let saved = backend::Journal::load_checkpoints(conn, &coverage.scope)?;
        if saved.is_empty() {
            return Ok((false, Vec::new(), false));
        }
        let Some(journal) = sub.journal.as_ref() else {
            return Ok((false, Vec::new(), false));
        };

        let mut live_info = Vec::with_capacity(journal.volumes.len());
        for vol in journal.volumes.values() {
            live_info.push((vol.identity.clone(), vol.query_live_bounds()));
        }
        let plan = backend::plan_volume_recoveries(&live_info, &saved);
        let has_replayable = plan
            .iter()
            .any(|action| matches!(action, backend::VolumeRecoveryPlan::Replay { .. }));
        if !has_replayable {
            return Ok((false, Vec::new(), false));
        }

        let running = AtomicBool::new(false);
        let replay_stop = stop.map_or(&running, StopSignal::flag);
        let mut replay_results: BTreeMap<u8, backend::VolumeReplayOutcome> = BTreeMap::new();
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for action in &plan {
                if let backend::VolumeRecoveryPlan::Replay { drive, saved_usn } = *action
                    && let Some(vol) = journal.volumes.get(&drive)
                {
                    let cov = coverage.clone();
                    handles.push((
                        drive,
                        scope.spawn(move || vol.replay_into_targets(saved_usn, &cov, replay_stop)),
                    ));
                }
            }
            for (drive, handle) in handles {
                let outcome = handle
                    .join()
                    .unwrap_or(backend::VolumeReplayOutcome::Failed(
                        "replay_thread_panicked",
                    ));
                replay_results.insert(drive, outcome);
            }
        });
        if stopped() {
            return Ok((false, Vec::new(), false));
        }

        let mut final_checkpoints: BTreeMap<u8, backend::VolumeCheckpoint> = BTreeMap::new();
        let mut reconcile_volumes: Vec<(u8, Vec<PathBuf>, String)> = Vec::new();
        let mut replayed_volumes = 0usize;
        let mut replayed_targets = 0usize;
        let mut replayed_visited = 0u64;
        let mut telemetries: Vec<VolumeInitialScanTelemetry> = Vec::new();

        for action in plan {
            if stopped() {
                return Ok((false, Vec::new(), false));
            }
            match action {
                backend::VolumeRecoveryPlan::Replay { drive, saved_usn } => {
                    let Some(vol) = journal.volumes.get(&drive) else {
                        continue;
                    };
                    let vol_start = Instant::now();
                    match replay_results.remove(&drive) {
                        Some(backend::VolumeReplayOutcome::Replayed {
                            targets,
                            end_usn,
                            replayed_records,
                        }) => {
                            let target_count = targets.len();
                            let mut visited = 0u64;
                            let mut had_access_errors = false;
                            if !targets.is_empty() {
                                let outcome = apply_changes_tracked(conn, coverage, targets)
                                    .context("commit historical filesystem changes")?;
                                report_unreadable(&outcome.stats);
                                had_access_errors = outcome.stats.entries_unreadable != 0;
                                visited = outcome.stats.entries_visited;
                            }
                            let access_ok = backend::verify_access_for_roots(conn, &vol.roots)?;
                            if access_ok
                                && !had_access_errors
                                && vol.unchanged(coverage)
                                && !sub.sink.is_lost()
                            {
                                final_checkpoints.insert(
                                    drive,
                                    backend::VolumeCheckpoint {
                                        identity: vol.identity.clone(),
                                        next_usn: end_usn,
                                    },
                                );
                                replayed_volumes += 1;
                                replayed_targets += target_count;
                                replayed_visited += visited;
                                telemetries.push(VolumeInitialScanTelemetry {
                                    drive: format!("{}:", drive as char),
                                    requested_engine: if initial_policy.mft_enabled {
                                        "mft".to_string()
                                    } else {
                                        "standard".to_string()
                                    },
                                    effective_engine: "usn_replay".to_string(),
                                    phase: "done".to_string(),
                                    elapsed_ms: u64::try_from(vol_start.elapsed().as_millis())
                                        .unwrap_or(u64::MAX),
                                    indexed: visited,
                                    baseline_usn: Some(saved_usn),
                                    committed_usn: Some(end_usn),
                                    replayed_changes: replayed_records,
                                    ..VolumeInitialScanTelemetry::default()
                                });
                            } else {
                                reconcile_volumes.push((
                                    drive,
                                    vol.roots.clone(),
                                    "usn_replay_access_or_identity_changed".to_string(),
                                ));
                            }
                        }
                        Some(backend::VolumeReplayOutcome::Stopped) => {
                            return Ok((false, Vec::new(), false));
                        }
                        Some(backend::VolumeReplayOutcome::Failed(reason)) => {
                            reconcile_volumes.push((
                                drive,
                                vol.roots.clone(),
                                format!("usn_replay_{reason}"),
                            ));
                        }
                        None => {
                            reconcile_volumes.push((
                                drive,
                                vol.roots.clone(),
                                "usn_replay_missing_result".to_string(),
                            ));
                        }
                    }
                }
                backend::VolumeRecoveryPlan::Reconcile { drive, reason, .. } => {
                    let Some(vol) = journal.volumes.get(&drive) else {
                        continue;
                    };
                    reconcile_volumes.push((drive, vol.roots.clone(), reason.to_string()));
                }
            }
        }

        if replayed_volumes == 0 || sub.sink.is_lost() {
            return Ok((false, Vec::new(), false));
        }

        // At least one volume replayed cleanly from USN. Rebuild ONLY the
        // failed/uncheckpointed volumes and untracked roots without rescanning
        // healthy volumes.
        let mut reconciled_volumes = 0usize;
        let mut reconciled_visited = 0u64;
        let mut startup_unreadable = Vec::new();
        let mut startup_overflow = false;
        let untracked_roots = journal.untracked_roots.clone();
        let stop_ctrl = match stop {
            Some(StopSignal::Control(ctrl)) => Some(ctrl),
            _ => None,
        };

        for (drive, vol_roots, reason) in reconcile_volumes {
            if stopped() {
                return Ok((false, Vec::new(), false));
            }
            let vol = sub.journal.as_ref().and_then(|j| j.volumes.get(&drive));
            let res = build_single_windows_volume(
                conn,
                coverage,
                drive,
                &vol_roots,
                vol,
                initial_policy,
                Some(reason),
                progress,
                stop,
                Some(&sub.sink.lost),
            )?;
            if res.cancelled {
                return Ok((false, Vec::new(), false));
            }
            reconciled_volumes += 1;
            reconciled_visited += res.stats.entries_visited;
            startup_overflow |= res.unreadable_overflow;
            startup_unreadable.extend(res.unreadable_paths);
            if let Some(cp) = res.checkpoint {
                final_checkpoints.insert(drive, cp);
            }
            telemetries.push(res.telemetry);
        }

        if !untracked_roots.is_empty() {
            if stopped() {
                return Ok((false, Vec::new(), false));
            }
            let outcome = reconcile_roots_tracked_with_stop(
                conn,
                coverage,
                &untracked_roots,
                progress,
                stop_ctrl,
            )
            .context("reconcile untracked Windows watch roots")?;
            report_unreadable(&outcome.stats);
            reconciled_visited += outcome.stats.entries_visited;
            startup_overflow |= outcome.unreadable_overflow;
            startup_unreadable.extend(outcome.unreadable_paths);
        }

        sub.save_checkpoints(conn, final_checkpoints)?;
        initial_policy.emit_telemetry(telemetries);
        let total_visited = replayed_visited + reconciled_visited;
        if guarded_cache {
            if reconciled_volumes == 0 && untracked_roots.is_empty() {
                eprintln!(
                    "lumen watch: recovered {replayed_targets} history targets across {replayed_volumes} volume(s), visited {replayed_visited} entries"
                );
            } else {
                eprintln!(
                    "lumen watch: recovered {replayed_volumes} volume(s) via USN ({replayed_visited} entries); reconciled {reconciled_volumes} volume(s) + {} untracked root(s) ({reconciled_visited} entries)",
                    untracked_roots.len()
                );
            }
        }
        if let Some(progress) = progress {
            progress.phase(ScanPhase::Done, total_visited, None);
        }
        Ok((true, startup_unreadable, startup_overflow))
    }

    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn maintain<S>(
        conn: &mut Connection,
        coverage: Arc<Coverage>,
        policy: MaintenancePolicy,
        progress: Option<&ScanProgressReporter>,
        start: impl Fn(&Arc<Sink>, Option<(&backend::Journal, u64)>) -> Result<S>,
        emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        let initial_policy = crate::WindowsInitialIndexPolicy::default();
        maintain_with_stop(
            conn,
            coverage,
            policy,
            &initial_policy,
            progress,
            None,
            start,
            emit,
        )
    }

    pub(super) const MAX_PRE_READY_RETRIES: usize = 2;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) enum PreReadyLossAction {
        RetryNow { next_retries: usize },
        PublishReadyAndScheduleRecovery,
    }

    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub(super) fn next_pre_ready_loss_action(retries_so_far: usize) -> PreReadyLossAction {
        if retries_so_far < MAX_PRE_READY_RETRIES {
            PreReadyLossAction::RetryNow {
                next_retries: retries_so_far + 1,
            }
        } else {
            PreReadyLossAction::PublishReadyAndScheduleRecovery
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn maintain_with_stop<S>(
        conn: &mut Connection,
        mut coverage: Arc<Coverage>,
        policy: MaintenancePolicy,
        initial_policy: &crate::WindowsInitialIndexPolicy,
        progress: Option<&ScanProgressReporter>,
        stop: Option<StopSignal<'_>>,
        start: impl Fn(&Arc<Sink>, Option<(&backend::Journal, u64)>) -> Result<S>,
        mut emit: impl FnMut(WatchEvent) -> Result<()>,
    ) -> Result<()> {
        const STOP_POLL_INTERVAL: Duration = Duration::from_millis(250);
        let stopped = || stop.is_some_and(|signal| signal.is_stopped());
        if stopped() {
            return Ok(());
        }
        let MaintenancePolicy {
            periodic,
            recovery_cooldown,
            persistent,
            guarded_cache,
            #[cfg(test)]
            min_update_interval,
            #[cfg(test)]
            burst_quiet,
            #[cfg(test)]
            burst_max_hold,
            #[cfg(test)]
            periodic_clock,
        } = policy;
        #[cfg(test)]
        let periodic_at =
            |instant: Instant| periodic_clock.as_ref().map_or(instant, |c| c.at(instant));
        #[cfg(not(test))]
        let periodic_at = |instant: Instant| instant;
        #[cfg(not(test))]
        let min_update_interval = MIN_UPDATE_INTERVAL;
        let (mut sub, attempt_resume) =
            Subscription::start(conn, &coverage, persistent, true, &start)?;
        if let Some(signal) = stop {
            signal.attach(&sub.sink.sender);
        }
        let mut resumed = false;
        let mut unreadable_targets: BTreeMap<PathBuf, bool> = BTreeMap::new();
        let mut unreadable_backoff_step: u32 = 0;
        let mut next_unreadable_retry: Option<Instant> = None;
        let mut startup_unreadable_overflow = false;
        #[cfg(target_os = "macos")]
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
                let outcome = apply_changes_tracked(conn, &coverage, targets)
                    .context("commit historical filesystem changes")?;
                report_unreadable(&outcome.stats);
                had_access_errors = outcome.stats.entries_unreadable != 0;
                visited = outcome.stats.entries_visited;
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
        // Start from a verified journal when possible. If any Windows stream
        // loses notifications before Ready, re-arm up to MAX_PRE_READY_RETRIES
        // times; if churn persists, publish Ready and let recovery_cooldown
        // reconcile cleanly without livelocking startup.
        #[cfg(windows)]
        let mut attempt_resume = attempt_resume;
        #[cfg(windows)]
        let mut pre_ready_retries = 0usize;
        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut startup_loss_deferred = false;
        #[cfg_attr(not(windows), allow(clippy::never_loop))]
        loop {
            if stopped() {
                return Ok(());
            }
            let mut gaps = Vec::new();
            #[cfg(windows)]
            if attempt_resume {
                (resumed, gaps, startup_unreadable_overflow) = recover_windows_startup(
                    conn,
                    &coverage,
                    &mut sub,
                    guarded_cache,
                    initial_policy,
                    progress,
                    stop,
                )?;
            }
            if stopped() {
                #[cfg(windows)]
                if sub.sink.is_lost() {
                    backend::mark_startup_loss(conn, &coverage.scope)?;
                }
                return Ok(());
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
                    // Only FSEvents history mode needs a new live subscription.
                    // Windows armed a live stream before checking the journal.
                    #[cfg(target_os = "macos")]
                    if attempt_resume {
                        coverage = Arc::new(coverage.refreshed()?);
                        restrict_scope(conn, &coverage).context("apply refreshed watch scope")?;
                        (sub, _) = Subscription::start(conn, &coverage, persistent, false, &start)?;
                        if let Some(signal) = stop {
                            signal.attach(&sub.sink.sender);
                        }
                    }
                    if coverage.scope.documents {
                        backend::verify_access(conn, None)?;
                    }
                }
                if stopped() {
                    return Ok(());
                }
                (gaps, startup_unreadable_overflow) =
                    reconcile_startup(conn, &coverage, &mut sub, initial_policy, progress, stop)?;
            } else {
                crate::name_fast::install_han_ending(conn);
            }
            #[cfg(windows)]
            if !stopped() || sub.sink.is_lost() {
                match sub.drain_before_ready(conn)? {
                    Some((backlog_gaps, overflow)) => {
                        gaps.extend(backlog_gaps);
                        startup_unreadable_overflow |= overflow;
                    }
                    None => {
                        // Loss can also arrive after the scan committed. Mark that
                        // snapshot incomplete before a failed re-arm or stop could
                        // expose it as Cached on restart.
                        backend::mark_startup_loss(conn, &coverage.scope)?;
                        if stopped() {
                            return Ok(());
                        }
                        match next_pre_ready_loss_action(pre_ready_retries) {
                            PreReadyLossAction::RetryNow { next_retries } => {
                                pre_ready_retries = next_retries;
                                coverage = Arc::new(coverage.refreshed()?);
                                restrict_scope(conn, &coverage)
                                    .context("refresh Windows watch after startup loss")?;
                                (sub, attempt_resume) =
                                    Subscription::start(conn, &coverage, persistent, true, &start)?;
                                if let Some(signal) = stop {
                                    signal.attach(&sub.sink.sender);
                                }
                                resumed = false;
                                continue;
                            }
                            PreReadyLossAction::PublishReadyAndScheduleRecovery => {
                                for event in sub.receiver.try_iter().take(QUEUE_CAPACITY) {
                                    if matches!(event, Event::Stop) {
                                        break;
                                    }
                                }
                                sub.sink.lost.store(false, Ordering::Release);
                                startup_loss_deferred = true;
                            }
                        }
                    }
                }
            }
            if stopped() {
                return Ok(());
            }
            if !startup_unreadable_overflow && !gaps.is_empty() {
                let (_, overflow) = merge_unreadable_paths(&mut unreadable_targets, gaps);
                if overflow {
                    unreadable_targets.clear();
                    startup_unreadable_overflow = true;
                } else {
                    next_unreadable_retry = Some(
                        Instant::now()
                            + backoff_duration(
                                recovery_cooldown,
                                unreadable_backoff_step,
                                unreadable_backoff_cap(periodic),
                            ),
                    );
                }
            }
            break;
        }
        if stopped() {
            return Ok(());
        }
        emit(WatchEvent::Ready).context("emit watch ready event")?;

        let mut last_reconciled = Instant::now();
        let mut next_periodic = periodic_at(last_reconciled) + periodic;
        let mut last_emitted = Instant::now();
        // Restarts cannot defer the repair of a silently missed event forever.
        // The age bound is separate from the normal in-session periodic check.
        let mut pending_recovery = startup_loss_deferred
            || startup_unreadable_overflow
            || (persistent
                && resumed
                && crate::index::reconciliation_overdue(conn, MAX_PERSISTED_RECONCILIATION_AGE)?);
        let mut recovery_backoff_step: u32 = 0;
        let mut next_full_recovery = pending_recovery.then(|| last_reconciled + recovery_cooldown);
        let mut pending_update = false;
        #[cfg(test)]
        let mut coalescer = BurstCoalescer::with_bounds(burst_quiet, burst_max_hold);
        #[cfg(not(test))]
        let mut coalescer = BurstCoalescer::new();
        let mut batch = Vec::new();
        #[cfg(target_os = "macos")]
        let mut pending_cursor = sub.cursor;
        #[cfg(target_os = "macos")]
        let mut verified_cursor = sub.cursor;
        #[cfg(target_os = "macos")]
        let mut last_cursor_saved = periodic_at(last_reconciled);
        #[cfg(target_os = "macos")]
        let mut unsaved_real_change = false;
        loop {
            if stopped() {
                #[cfg(target_os = "macos")]
                flush_shutdown_cursor(
                    conn,
                    &mut sub,
                    None,
                    verified_cursor,
                    false,
                    &coalescer,
                    pending_recovery,
                    &unreadable_targets,
                )?;
                return Ok(());
            }
            let now = Instant::now();
            let mut wait = next_periodic.saturating_duration_since(periodic_at(now));
            if pending_recovery && let Some(deadline) = next_full_recovery {
                wait = wait.min(deadline.saturating_duration_since(now));
            }
            if !unreadable_targets.is_empty()
                && let Some(deadline) = next_unreadable_retry
            {
                wait = wait.min(deadline.saturating_duration_since(now));
            }
            if pending_update {
                wait = wait.min(
                    min_update_interval.saturating_sub(now.saturating_duration_since(last_emitted)),
                );
            }
            if let Some(deadline) = coalescer.next_deadline() {
                wait = wait.min(deadline.saturating_duration_since(now));
            }
            #[cfg(target_os = "macos")]
            if sub.journal.is_some()
                && verified_cursor > sub.cursor
                && !coalescer.has_pending()
                && !pending_recovery
                && unreadable_targets.is_empty()
            {
                let cursor_elapsed = periodic_at(now).saturating_duration_since(last_cursor_saved);
                wait = wait.min(NOOP_CURSOR_SAVE_INTERVAL.saturating_sub(cursor_elapsed));
            }
            if stop.is_some_and(|signal| signal.needs_poll()) {
                wait = wait.min(STOP_POLL_INTERVAL);
            }
            let first = match sub.receiver.recv_timeout(wait) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    if stopped() {
                        #[cfg(target_os = "macos")]
                        flush_shutdown_cursor(
                            conn,
                            &mut sub,
                            None,
                            verified_cursor,
                            false,
                            &coalescer,
                            pending_recovery,
                            &unreadable_targets,
                        )?;
                        return Ok(());
                    }
                    anyhow::bail!("filesystem notification queue closed")
                }
            };
            if stopped() {
                #[cfg(target_os = "macos")]
                flush_shutdown_cursor(
                    conn,
                    &mut sub,
                    first,
                    verified_cursor,
                    false,
                    &coalescer,
                    pending_recovery,
                    &unreadable_targets,
                )?;
                return Ok(());
            }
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
                    #[cfg(target_os = "macos")]
                    Event::Checkpoint { id, .. } => pending_cursor = pending_cursor.max(id),
                    Event::Lost => {}
                    Event::Stop => {
                        if stopped() {
                            #[cfg(target_os = "macos")]
                            {
                                let no_unapplied = targets.is_empty() && batch.is_empty();
                                if no_unapplied {
                                    verified_cursor = verified_cursor.max(pending_cursor);
                                }
                                flush_shutdown_cursor(
                                    conn,
                                    &mut sub,
                                    None,
                                    verified_cursor,
                                    !no_unapplied,
                                    &coalescer,
                                    pending_recovery,
                                    &unreadable_targets,
                                )?;
                            }
                            return Ok(());
                        }
                    }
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
                next_full_recovery.get_or_insert_with(|| {
                    now.max(last_reconciled)
                        + backoff_duration(recovery_cooldown, recovery_backoff_step, periodic)
                });
            } else if !pending_recovery
                && recovery_backoff_step > 0
                && last_reconciled.elapsed() >= recovery_cooldown.saturating_mul(2)
            {
                recovery_backoff_step = 0;
            }
            let pnow = periodic_at(now);
            let mut periodic_due = pnow >= next_periodic;
            if periodic_due
                && !rearm
                && !pending_recovery
                && periodic >= PERIODIC_BATTERY_DEFER_THRESHOLD
                && (platform::on_battery_power() || platform::low_power_mode())
                && pnow.saturating_duration_since(last_reconciled) < PERIODIC_BATTERY_MAX_AGE
            {
                next_periodic = pnow + PERIODIC_BATTERY_DEFER_STEP;
                periodic_due = false;
            }
            let recovery_due =
                pending_recovery && next_full_recovery.is_none_or(|deadline| now >= deadline);
            let full = rearm || periodic_due || recovery_due;
            if full {
                let was_recovery_only = recovery_due && !rearm && !periodic_due;
                coalescer.clear();
                if persistent {
                    backend::invalidate(conn)?;
                }
                // Subscribe with a fresh queue before scanning. No cursor from
                // the stream that lost events can advance the new checkpoint.
                coverage = Arc::new(coverage.refreshed()?);
                restrict_scope(conn, &coverage).context("apply refreshed watch scope")?;
                (sub, _) = Subscription::start(conn, &coverage, persistent, false, &start)?;
                if let Some(signal) = stop {
                    signal.attach(&sub.sink.sender);
                }
                let (reconcile_unreadable, overflow) =
                    reconcile_startup(conn, &coverage, &mut sub, initial_policy, None, stop)?;
                #[cfg(target_os = "macos")]
                {
                    pending_cursor = sub.cursor;
                    verified_cursor = sub.cursor;
                    last_cursor_saved = periodic_at(Instant::now());
                    unsaved_real_change = false;
                }
                last_reconciled = Instant::now();
                next_periodic = periodic_at(last_reconciled) + periodic;
                pending_recovery = overflow;
                if was_recovery_only || overflow {
                    recovery_backoff_step = recovery_backoff_step.saturating_add(1);
                } else {
                    recovery_backoff_step = 0;
                }
                next_full_recovery = pending_recovery.then(|| {
                    last_reconciled
                        + backoff_duration(recovery_cooldown, recovery_backoff_step, periodic)
                });
                if overflow || reconcile_unreadable.is_empty() {
                    unreadable_targets.clear();
                    unreadable_backoff_step = 0;
                    next_unreadable_retry = None;
                } else {
                    let mut next_set = BTreeMap::new();
                    let (_, merge_overflow) =
                        merge_unreadable_paths(&mut next_set, reconcile_unreadable);
                    if merge_overflow {
                        unreadable_targets.clear();
                        pending_recovery = true;
                        next_full_recovery = Some(
                            last_reconciled
                                + backoff_duration(
                                    recovery_cooldown,
                                    recovery_backoff_step,
                                    periodic,
                                ),
                        );
                    } else {
                        if next_set != unreadable_targets {
                            unreadable_targets = next_set;
                            unreadable_backoff_step = 0;
                        }
                        let cap = unreadable_backoff_cap(periodic);
                        next_unreadable_retry = Some(
                            last_reconciled
                                + backoff_duration(recovery_cooldown, unreadable_backoff_step, cap),
                        );
                    }
                }
                pending_update = true;
            } else {
                let retry_due = !unreadable_targets.is_empty()
                    && next_unreadable_retry.is_some_and(|deadline| now >= deadline);
                if !unreadable_targets.is_empty() && !retry_due {
                    // Skip live churn inside already backed-off unreadable subtrees
                    // (e.g. macOS TCC-protected app containers) until the retry deadline.
                    targets.retain(|path, _| !is_covered_by_unreadable(path, &unreadable_targets));
                }
                if !targets.is_empty() {
                    let outcome = apply_changes_tracked(conn, &coverage, targets)
                        .context("commit filesystem changes to watch index")?;
                    pending_update |= outcome.changed;
                    #[cfg(target_os = "macos")]
                    {
                        unsaved_real_change |= outcome.changed;
                    }
                    if outcome.unreadable_overflow {
                        report_unreadable(&outcome.stats);
                        unreadable_targets.clear();
                        next_unreadable_retry = None;
                        pending_recovery = true;
                        next_full_recovery.get_or_insert_with(|| {
                            now.max(last_reconciled)
                                + backoff_duration(
                                    recovery_cooldown,
                                    recovery_backoff_step,
                                    periodic,
                                )
                        });
                    } else if !outcome.unreadable_paths.is_empty() {
                        let (added_new, merge_overflow) = merge_unreadable_paths(
                            &mut unreadable_targets,
                            outcome.unreadable_paths,
                        );
                        if merge_overflow {
                            report_unreadable(&outcome.stats);
                            unreadable_targets.clear();
                            next_unreadable_retry = None;
                            pending_recovery = true;
                            next_full_recovery.get_or_insert_with(|| {
                                now.max(last_reconciled)
                                    + backoff_duration(
                                        recovery_cooldown,
                                        recovery_backoff_step,
                                        periodic,
                                    )
                            });
                        } else if added_new || next_unreadable_retry.is_none() {
                            report_unreadable(&outcome.stats);
                            if added_new {
                                unreadable_backoff_step = 0;
                            }
                            let cap = unreadable_backoff_cap(periodic);
                            next_unreadable_retry = Some(
                                now + backoff_duration(
                                    recovery_cooldown,
                                    unreadable_backoff_step,
                                    cap,
                                ),
                            );
                        }
                    }
                }
                if retry_due {
                    let retry_batch = unreadable_targets.clone();
                    let outcome = apply_changes_tracked(conn, &coverage, retry_batch)
                        .context("recheck unreadable watch entries")?;
                    pending_update |= outcome.changed;
                    #[cfg(target_os = "macos")]
                    {
                        unsaved_real_change |= outcome.changed;
                    }
                    if outcome.unreadable_overflow {
                        report_unreadable(&outcome.stats);
                        unreadable_targets.clear();
                        next_unreadable_retry = None;
                        pending_recovery = true;
                        next_full_recovery.get_or_insert_with(|| {
                            now.max(last_reconciled)
                                + backoff_duration(
                                    recovery_cooldown,
                                    recovery_backoff_step,
                                    periodic,
                                )
                        });
                    } else if outcome.unreadable_paths.is_empty() {
                        unreadable_targets.clear();
                        unreadable_backoff_step = 0;
                        next_unreadable_retry = None;
                    } else {
                        let mut still_unreadable = BTreeMap::new();
                        let (_, merge_overflow) =
                            merge_unreadable_paths(&mut still_unreadable, outcome.unreadable_paths);
                        if merge_overflow {
                            report_unreadable(&outcome.stats);
                            unreadable_targets.clear();
                            next_unreadable_retry = None;
                            pending_recovery = true;
                            next_full_recovery.get_or_insert_with(|| {
                                now.max(last_reconciled)
                                    + backoff_duration(
                                        recovery_cooldown,
                                        recovery_backoff_step,
                                        periodic,
                                    )
                            });
                        } else {
                            if still_unreadable != unreadable_targets {
                                report_unreadable(&outcome.stats);
                                unreadable_targets = still_unreadable;
                            }
                            unreadable_backoff_step = unreadable_backoff_step.saturating_add(1);
                            let cap = unreadable_backoff_cap(periodic);
                            next_unreadable_retry = Some(
                                Instant::now()
                                    + backoff_duration(
                                        recovery_cooldown,
                                        unreadable_backoff_step,
                                        cap,
                                    ),
                            );
                        }
                    }
                }
                #[cfg(target_os = "macos")]
                if sub.journal.is_some()
                    && !coalescer.has_pending()
                    && pending_cursor > sub.cursor
                    && !pending_recovery
                    && unreadable_targets.is_empty()
                    && !sub.sink.lost.load(Ordering::Acquire)
                {
                    verified_cursor = pending_cursor;
                    let cursor_now = periodic_at(Instant::now());
                    if unsaved_real_change
                        || cursor_now.saturating_duration_since(last_cursor_saved)
                            >= NOOP_CURSOR_SAVE_INTERVAL
                    {
                        sub.save(conn, verified_cursor)?;
                        last_cursor_saved = cursor_now;
                        unsaved_real_change = false;
                    }
                } else if pending_recovery
                    || !unreadable_targets.is_empty()
                    || sub.sink.lost.load(Ordering::Acquire)
                {
                    verified_cursor = sub.cursor;
                }
            }
            if pending_update && last_emitted.elapsed() >= min_update_interval {
                emit(WatchEvent::Updated).context("emit watch update event")?;
                last_emitted = Instant::now();
                pending_update = false;
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[allow(clippy::too_many_arguments)]
    fn flush_shutdown_cursor<S>(
        conn: &Connection,
        sub: &mut Subscription<S>,
        first: Option<Event>,
        mut verified_cursor: u64,
        has_unapplied_batch: bool,
        coalescer: &BurstCoalescer,
        pending_recovery: bool,
        unreadable_targets: &BTreeMap<PathBuf, bool>,
    ) -> Result<()> {
        if !has_unapplied_batch {
            for event in first.into_iter().chain(sub.receiver.try_iter()) {
                match event {
                    Event::Checkpoint { id, .. } => verified_cursor = verified_cursor.max(id),
                    Event::Stop => {}
                    Event::Change(_) | Event::Lost => break,
                }
            }
        }
        if verified_cursor > sub.cursor
            && !coalescer.has_pending()
            && !pending_recovery
            && unreadable_targets.is_empty()
            && !sub.sink.lost.load(Ordering::Acquire)
        {
            sub.save(conn, verified_cursor)?;
        }
        Ok(())
    }

    fn conn_db_path(conn: &Connection) -> PathBuf {
        conn.path()
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .unwrap_or_default()
    }

    fn add_target(targets: &mut BTreeMap<PathBuf, bool>, change: Change) {
        merge_target(targets, change.path, change.subtree);
    }

    pub(super) fn reconcile_startup<S>(
        conn: &mut Connection,
        coverage: &Coverage,
        sub: &mut Subscription<S>,
        initial_policy: &crate::WindowsInitialIndexPolicy,
        progress: Option<&ScanProgressReporter>,
        stop: Option<StopSignal<'_>>,
    ) -> Result<(Vec<PathBuf>, bool)> {
        #[cfg(target_os = "macos")]
        {
            let _ = (initial_policy, stop);
            // A seed is captured before subscribing and scanning. Events that
            // arrive during the walk remain queued and are replayable after a crash.
            let (stats, unreadable_paths, unreadable_overflow) =
                reconcile_tracked(conn, coverage, false, progress)
                    .context("reconcile configured watch roots")?;
            report_unreadable(&stats);
            if !sub.sink.lost.load(Ordering::Acquire)
                && stats.entries_unreadable == 0
                && sub
                    .journal
                    .as_ref()
                    .is_some_and(|journal| journal.unchanged(coverage, &sub.sink.roots))
            {
                sub.save(conn, sub.cursor)?;
            } else {
                sub.journal = None;
            }
            Ok((unreadable_paths, unreadable_overflow))
        }
        #[cfg(windows)]
        {
            let saved = BTreeMap::new();
            let (_stats, unreadable_paths, unreadable_overflow, checkpoints, cancelled) =
                execute_windows_initial_build(
                    conn,
                    coverage,
                    false,
                    progress,
                    stop,
                    initial_policy,
                    sub.journal.as_ref(),
                    Some(&sub.sink.lost),
                    None,
                    &saved,
                )?;
            if !cancelled {
                sub.checkpoints = checkpoints;
                if sub.checkpoints.is_empty() {
                    sub.journal = None;
                }
            }
            Ok((unreadable_paths, unreadable_overflow))
        }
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
            return fsevents::Stream::start(journal.paths(), sink, Some((journal.device, cursor)))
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
        _replay: Option<(&backend::Journal, u64)>,
    ) -> Result<StreamHandle> {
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
    pub(super) fn rebase_path(path: &Path, root: &Path) -> PathBuf {
        let mut rebased = root.to_path_buf();
        for comp in path.components().skip(root.components().count()) {
            rebased.push(comp.as_os_str());
        }
        rebased
    }

    pub(super) struct Change {
        #[cfg_attr(windows, allow(dead_code))]
        pub(super) id: u64,
        pub(super) path: PathBuf,
        pub(super) subtree: bool,
        pub(super) rearm: bool,
        #[cfg_attr(windows, allow(dead_code))]
        pub(super) uncertain: bool,
    }

    pub(super) enum Event {
        Change(Change),
        #[cfg(target_os = "macos")]
        Checkpoint {
            id: u64,
            history_done: bool,
        },
        Lost,
        Stop,
    }

    pub(super) struct Sink {
        sender: SyncSender<Event>,
        lost: AtomicBool,
        coverage: Arc<Coverage>,
        pub(super) roots: Vec<PathBuf>,
        #[cfg_attr(windows, allow(dead_code))]
        pub(super) db_path: PathBuf,
        #[cfg_attr(windows, allow(dead_code))]
        checkpointing: bool,
    }

    impl Sink {
        pub(super) fn new(
            coverage: &Arc<Coverage>,
            roots: Vec<PathBuf>,
            db_path: PathBuf,
            checkpointing: bool,
        ) -> (Arc<Self>, Receiver<Event>) {
            let (sender, receiver) = mpsc::sync_channel(QUEUE_CAPACITY);
            (
                Arc::new(Self {
                    sender,
                    lost: AtomicBool::new(false),
                    coverage: coverage.clone(),
                    roots,
                    db_path,
                    checkpointing,
                }),
                receiver,
            )
        }

        #[cfg(target_os = "macos")]
        pub(super) fn filter_exclusions(&self, exclusions: Vec<PathBuf>) -> Vec<PathBuf> {
            let scope = &self.coverage.scope;
            exclusions
                .into_iter()
                .filter(|ex| {
                    !scope
                        .allow
                        .iter()
                        .chain(scope.content_roots.iter().flatten())
                        .any(|anchor| anchor.starts_with(ex))
                })
                .collect()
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

        #[cfg(target_os = "macos")]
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
        fn windows_loss_during_initial_build_repairs_catalog_before_ready() {
            use std::sync::Mutex;
            let base =
                std::env::temp_dir().join(format!("lumen-startup-loss-{}", std::process::id()));
            let root = base.join("files");
            fs::create_dir_all(&root).unwrap();
            let db = base.join("watch.sqlite");
            let scope = Scope {
                roots: vec![root.clone()],
                ..Scope::default()
            };
            let coverage = Arc::new(Coverage::new(db.clone(), &scope).unwrap());
            let (mut conn, lease) = open_write(&db, true).unwrap();
            restrict_scope(&mut conn, &coverage).unwrap();
            let stop = WatchStop::new();
            let sink_slot = Arc::new(Mutex::new(None::<Arc<Sink>>));
            let slot = sink_slot.clone();
            // TEMP can use an 8.3 alias or different case. Mutate via that
            // path, but assert the exact spelling of the indexed root.
            let name = "lost-during-handoff.txt";
            let on_commit = root.join(name);
            let missing = coverage.scope.roots[0].join(name);
            let initial = WindowsInitialIndexPolicy {
                on_telemetry: Some(Arc::new(move |_| {
                    if !on_commit.exists() {
                        // The volume baseline just committed. Drop one notification
                        // exactly here without requiring a filesystem timing race.
                        fs::write(&on_commit, "changed").unwrap();
                        slot.lock().unwrap().as_ref().unwrap().lost();
                    }
                })),
                ..Default::default()
            };
            let policy = MaintenancePolicy {
                periodic: Duration::from_secs(3600),
                recovery_cooldown: Duration::from_secs(30),
                persistent: true,
                guarded_cache: false,
                min_update_interval: MIN_UPDATE_INTERVAL,
                burst_quiet: BURST_QUIET,
                burst_max_hold: BURST_MAX_HOLD,
                periodic_clock: None,
            };
            let mut ready = 0;
            let arms = std::cell::Cell::new(0);
            maintain_with_stop(
                &mut conn,
                coverage,
                policy,
                &initial,
                None,
                Some(StopSignal::Control(&stop)),
                |sink, _| {
                    assert!(
                        !crate::index_is_complete(&db),
                        "lost startup must not be cached"
                    );
                    arms.set(arms.get() + 1);
                    if arms.get() == 1 {
                        // A known gap before publication keeps the initial build
                        // marker. A later gap after commit is injected above.
                        sink.lost();
                    }
                    *sink_slot.lock().unwrap() = Some(sink.clone());
                    Ok(())
                },
                |event| {
                    assert_eq!(event, WatchEvent::Ready);
                    ready += 1;
                    assert_eq!(arms.get(), 3);
                    assert!(crate::index_is_complete(&db));
                    let reader = crate::open_read(&db)?;
                    assert_eq!(
                        reader.query_row(
                            "SELECT count(*) FROM item WHERE path=?",
                            [missing.to_str().unwrap()],
                            |r| r.get::<_, i64>(0)
                        )?,
                        1
                    );
                    stop.stop();
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(ready, 1);
            drop(conn);
            drop(lease);
            fs::remove_dir_all(base).unwrap();
        }

        #[cfg(windows)]
        #[test]
        fn windows_persistent_startup_loss_caps_pre_ready_retries_and_recovers_after_cooldown() {
            let base =
                std::env::temp_dir().join(format!("lumen-startup-loss-cap-{}", std::process::id()));
            let _ = fs::remove_dir_all(&base);
            let root = base.join("files");
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("initial.txt"), "seed").unwrap();
            let db = base.join("watch.sqlite");
            let scope = Scope {
                roots: vec![root.clone()],
                ..Scope::default()
            };
            let coverage = Arc::new(Coverage::new(db.clone(), &scope).unwrap());
            let (mut conn, lease) = open_write(&db, true).unwrap();
            restrict_scope(&mut conn, &coverage).unwrap();
            let stop = WatchStop::new();
            let recovered_file = coverage.scope.roots[0].join("after-churn.txt");
            let policy = MaintenancePolicy {
                periodic: Duration::from_secs(3600),
                recovery_cooldown: Duration::from_millis(40),
                persistent: true,
                guarded_cache: false,
                min_update_interval: Duration::from_millis(10),
                burst_quiet: BURST_QUIET,
                burst_max_hold: BURST_MAX_HOLD,
                periodic_clock: None,
            };
            let arms = std::cell::Cell::new(0usize);
            let mut saw_ready = false;
            let mut recovered = false;
            maintain_with_stop(
                &mut conn,
                coverage,
                policy,
                &WindowsInitialIndexPolicy::default(),
                None,
                Some(StopSignal::Control(&stop)),
                |sink, _| {
                    let arm = arms.get() + 1;
                    arms.set(arm);
                    if arm <= MAX_PRE_READY_RETRIES + 1 {
                        // Inject persistent Event::Lost across initial start + 2 retries.
                        sink.lost();
                    }
                    Ok(())
                },
                |event| {
                    match event {
                        WatchEvent::Ready => {
                            saw_ready = true;
                            assert_eq!(arms.get(), MAX_PRE_READY_RETRIES + 1);
                            assert!(
                                !crate::index_is_complete(&db),
                                "deferred startup loss must keep snapshot unverified until recovery"
                            );
                            fs::write(root.join("after-churn.txt"), "recovered")?;
                        }
                        WatchEvent::Updated => {
                            let reader = crate::open_read(&db)?;
                            let count: i64 = reader.query_row(
                                "SELECT count(*) FROM item WHERE path=?",
                                [recovered_file.to_str().unwrap()],
                                |r| r.get(0),
                            )?;
                            if count == 1 && crate::index_is_complete(&db) {
                                recovered = true;
                                stop.stop();
                            }
                        }
                        WatchEvent::Cached => unreachable!(),
                    }
                    Ok(())
                },
            )
            .unwrap();
            assert!(saw_ready, "must emit Ready instead of livelocking startup");
            assert!(recovered, "must recover via recovery_cooldown after Ready");
            assert_eq!(arms.get(), MAX_PRE_READY_RETRIES + 2);
            drop(conn);
            drop(lease);
            let _ = fs::remove_dir_all(base);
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
            let (sink, receiver) = Sink::new(&coverage, vec![root], PathBuf::new(), true);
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

        #[test]
        fn watch_with_stop_releases_lock_promptly_on_stop() {
            let tmp = std::env::temp_dir().join(format!(
                "lumen-watch-stop-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            let _ = fs::remove_dir_all(&tmp);
            let root = tmp.join("root");
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("alpha.txt"), "hello world").unwrap();
            let db = absolute(&tmp.join("index.sqlite")).unwrap();
            let scope = Scope {
                roots: vec![root],
                ..Scope::default()
            };
            let stop = Arc::new(AtomicBool::new(false));
            let stop_bg = Arc::clone(&stop);
            let db_bg = db.clone();
            let (tx, rx) = mpsc::channel();
            let join = std::thread::spawn(move || {
                watch_with_stop(&db_bg, &scope, None, false, Some(stop_bg), move |event| {
                    let _ = tx.send(event);
                    Ok(())
                })
            });

            let mut ready = false;
            while let Ok(event) = rx.recv_timeout(Duration::from_secs(10)) {
                if event == WatchEvent::Ready {
                    ready = true;
                    break;
                }
            }
            assert!(ready, "watch_with_stop did not emit WatchEvent::Ready");

            // While the watcher is running, the exclusive watch lock must be held.
            assert!(
                open_write(&db, true).is_err(),
                "expected <db>-watch-lock to be held while watcher is running"
            );

            let stopped_at = Instant::now();
            stop.store(true, Ordering::Release);
            let res = join.join().expect("watcher thread did not panic");
            assert!(res.is_ok(), "watch_with_stop exited with error: {res:?}");
            assert!(
                stopped_at.elapsed() < Duration::from_secs(3),
                "watch_with_stop took too long to stop: {:?}",
                stopped_at.elapsed()
            );

            // Immediately after join, <db>-watch-lock must be released.
            let (_conn, _lease) = open_write(&db, true).expect(
                "open_write(&db, true) must succeed immediately after watch_with_stop join",
            );

            let _ = fs::remove_dir_all(&tmp);
        }

        #[test]
        fn watch_with_control_wakes_immediately_on_stop() {
            let tmp = std::env::temp_dir().join(format!(
                "lumen-watch-ctrl-stop-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            let _ = fs::remove_dir_all(&tmp);
            let root = tmp.join("root");
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("alpha.txt"), "hello").unwrap();
            let db = absolute(&tmp.join("index.sqlite")).unwrap();
            let scope = Scope {
                roots: vec![root],
                ..Scope::default()
            };
            let stop = Arc::new(WatchStop::new());
            let stop_bg = Arc::clone(&stop);
            let db_bg = db.clone();
            let (tx, rx) = mpsc::channel();
            let join = std::thread::spawn(move || {
                watch_with_control(&db_bg, &scope, None, false, Some(stop_bg), move |event| {
                    let _ = tx.send(event);
                    Ok(())
                })
            });

            let mut ready = false;
            while let Ok(event) = rx.recv_timeout(Duration::from_secs(10)) {
                if event == WatchEvent::Ready {
                    ready = true;
                    break;
                }
            }
            assert!(ready, "watch_with_control did not emit WatchEvent::Ready");
            assert!(
                open_write(&db, true).is_err(),
                "expected <db>-watch-lock to be held while watcher is running"
            );

            let stopped_at = Instant::now();
            stop.stop();
            let res = join.join().expect("watcher thread did not panic");
            assert!(res.is_ok(), "watch_with_control exited with error: {res:?}");
            // Teardown includes Stream::drop + SQLite close + OS thread scheduling
            // (loaded Windows CI runners can stall >2s here); zero-polling wake delivery
            // itself is asserted deterministically in watch_stop_delivers_event_without_polling.
            // Keep this bound well below recovery_cooldown (30s) and periodic (6h).
            assert!(
                stopped_at.elapsed() < Duration::from_secs(5),
                "WatchStop took too long to wake watcher: {:?}",
                stopped_at.elapsed()
            );
            let (_conn, _lease) = open_write(&db, true)
                .expect("watch lock must be released immediately after WatchStop");
            let _ = fs::remove_dir_all(&tmp);
        }

        #[test]
        fn watch_stop_delivers_event_without_polling() {
            let flag = AtomicBool::new(false);
            assert!(StopSignal::Flag(&flag).needs_poll());

            let stop = WatchStop::new();
            let signal = StopSignal::Control(&stop);
            assert!(!signal.needs_poll());

            let (tx, rx) = mpsc::sync_channel(1);
            signal.attach(&tx);
            assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));

            stop.stop();
            assert!(stop.is_stopped());
            assert!(matches!(rx.try_recv(), Ok(Event::Stop)));

            signal.detach();
            stop.stop();
            assert!(matches!(rx.try_recv(), Err(mpsc::TryRecvError::Empty)));

            // Calling stop() before attach() must still deliver Event::Stop immediately on attach.
            let pre_stopped = WatchStop::new();
            pre_stopped.stop();
            let (tx2, rx2) = mpsc::sync_channel(1);
            StopSignal::Control(&pre_stopped).attach(&tx2);
            assert!(matches!(rx2.try_recv(), Ok(Event::Stop)));
        }

        #[test]
        fn backoff_duration_doubles_and_caps_cleanly() {
            let base = Duration::from_secs(30);
            let cap = Duration::from_secs(30 * 60);
            assert_eq!(backoff_duration(base, 0, cap), Duration::from_secs(30));
            assert_eq!(backoff_duration(base, 1, cap), Duration::from_secs(60));
            assert_eq!(backoff_duration(base, 2, cap), Duration::from_secs(120));
            assert_eq!(backoff_duration(base, 6, cap), cap);
            assert_eq!(backoff_duration(base, 30, cap), cap);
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
            collections::{BTreeMap, HashMap},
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
                min_update_interval: MIN_UPDATE_INTERVAL,
                burst_quiet: BURST_QUIET,
                burst_max_hold: BURST_MAX_HOLD,
                periodic_clock: None,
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
                    recovery_cooldown: Duration::from_millis(350),
                    persistent: false,
                    guarded_cache: false,
                    min_update_interval: Duration::from_millis(25),
                    burst_quiet: BURST_QUIET,
                    burst_max_hold: BURST_MAX_HOLD,
                    periodic_clock: None,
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
            // Keep periodic reconciliation well below PERIODIC_BATTERY_DEFER_THRESHOLD (3600s)
            // while eliminating the wall-clock race before Updated #1 when !report_loss.
            let periodic = Duration::from_secs(if report_loss { 2 } else { 300 });
            let periodic_clock = Arc::new(TestClock::default());
            let policy = MaintenancePolicy {
                periodic,
                recovery_cooldown: Duration::from_millis(40),
                persistent: false,
                guarded_cache: false,
                min_update_interval: Duration::from_millis(25),
                burst_quiet: BURST_QUIET,
                burst_max_hold: BURST_MAX_HOLD,
                periodic_clock: (!report_loss).then(|| Arc::clone(&periodic_clock)),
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
                                } else {
                                    periodic_clock.advance(periodic);
                                }
                            } else {
                                assert_eq!(names("missed")?.len(), 1);
                                if report_loss {
                                    assert!(
                                        started.elapsed() < periodic,
                                        "lost-event notice did not accelerate reconciliation"
                                    );
                                } else {
                                    assert!(
                                        started.elapsed() < periodic,
                                        "periodic reconciliation did not run promptly once due"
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

            let burst_quiet = Duration::from_millis(300);
            let result = maintain(
                &mut conn,
                coverage,
                MaintenancePolicy {
                    periodic: Duration::from_secs(60),
                    recovery_cooldown: Duration::from_secs(30),
                    persistent: true,
                    guarded_cache: false,
                    min_update_interval: Duration::from_millis(25),
                    burst_quiet,
                    burst_max_hold: Duration::from_secs(2),
                    periodic_clock: None,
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
                                    ready_at.elapsed() < burst_quiet,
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
                                        >= burst_quiet.saturating_sub(Duration::from_millis(50)),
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

            let burst_quiet = Duration::from_millis(300);
            let result = maintain(
                &mut conn,
                coverage,
                MaintenancePolicy {
                    periodic: Duration::from_secs(60),
                    recovery_cooldown: Duration::from_secs(30),
                    persistent: false,
                    guarded_cache: false,
                    min_update_interval: Duration::from_millis(25),
                    burst_quiet,
                    burst_max_hold: Duration::from_secs(2),
                    periodic_clock: None,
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
                                ready_at.elapsed() < burst_quiet,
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

        #[test]
        fn burst_coalescer_collapses_2000_file_storm_to_parent_subtree() {
            let mut coalescer = BurstCoalescer::new();
            let t0 = Instant::now();
            let parent = Path::new("/tmp/storm_2000");

            let mut batch: Vec<Change> = (0..2000)
                .map(|i| make_change(parent.join(format!("file_{i:04}.txt")), i == 42))
                .collect();
            let mut targets = BTreeMap::new();
            coalescer.ingest_batch(&mut batch, t0, &mut targets);

            assert!(targets.is_empty());
            assert!(coalescer.has_pending());
            let burst = coalescer
                .parents
                .get(parent)
                .and_then(|s| s.burst.as_ref())
                .expect("active burst window for storm parent");
            assert!(burst.collapsed);
            assert_eq!(burst.pending.len(), 1);
            assert_eq!(burst.pending.get(parent), Some(&true));

            // Subsequent changes under the collapsed parent must stay O(1) without growing pending.
            let t1 = t0 + Duration::from_secs(1);
            let mut extra: Vec<Change> = (0..500)
                .map(|i| make_change(parent.join(format!("extra_{i:04}.txt")), false))
                .collect();
            coalescer.ingest_batch(&mut extra, t1, &mut targets);
            assert!(targets.is_empty());
            let burst = coalescer
                .parents
                .get(parent)
                .and_then(|s| s.burst.as_ref())
                .expect("collapsed burst window remains active");
            assert!(burst.collapsed);
            assert_eq!(burst.pending.len(), 1);
            assert_eq!(burst.pending.get(parent), Some(&true));

            // Flushing emits `(parent, true)` so the entire directory is reconciled safely.
            coalescer.flush_due(t1 + BURST_QUIET, &mut targets);
            assert_eq!(targets.len(), 1);
            assert_eq!(targets.get(parent), Some(&true));
            assert!(!coalescer.has_pending());

            // After flush, the parent recovers cleanly to uncollapsed tracking.
            targets.clear();
            let mut after = vec![make_change(parent.join("after.txt"), false)];
            coalescer.ingest_batch(
                &mut after,
                t1 + BURST_QUIET + Duration::from_secs(2),
                &mut targets,
            );
            assert_eq!(targets.get(&parent.join("after.txt")), Some(&false));
            assert!(!coalescer.has_pending());
        }

        #[test]
        fn burst_coalescer_model_check_1000_schedules() {
            struct Rng(u64);
            impl Rng {
                fn next(&mut self) -> u64 {
                    self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
                    let mut z = self.0;
                    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                    z ^ (z >> 31)
                }

                fn range(&mut self, bound: usize) -> usize {
                    (self.next() as usize) % bound
                }
            }

            let assert_bounds = |coalescer: &BurstCoalescer| {
                assert!(coalescer.parents.len() <= MAX_BURST_PARENTS);
                for (parent, state) in &coalescer.parents {
                    if let Some(burst) = &state.burst {
                        assert!(burst.pending.len() <= MAX_BURST_PENDING_PER_PARENT);
                        if burst.collapsed {
                            assert_eq!(burst.pending.len(), 1);
                            assert_eq!(burst.pending.get(parent), Some(&true));
                        }
                    }
                }
            };

            let resolve_and_check_liveness =
                |unresolved: &mut Vec<(PathBuf, bool, Instant)>,
                 targets: &BTreeMap<PathBuf, bool>,
                 now: Instant| {
                    let has_subtree = targets.values().any(|&sub| sub);
                    unresolved.retain(|(path, subtree, arrived_at)| {
                        let covered = targets.get(path).is_some_and(|&t_sub| !subtree || t_sub)
                            || (has_subtree
                                && path
                                    .ancestors()
                                    .skip(1)
                                    .any(|anc| targets.get(anc) == Some(&true)));
                        if covered {
                            let held = now.saturating_duration_since(*arrived_at);
                            assert!(
                                held <= BURST_MAX_HOLD,
                                "liveness violated: held {held:?} > {BURST_MAX_HOLD:?} for {}",
                                path.display()
                            );
                        }
                        !covered
                    });
                };

            let parent_dirs: Vec<PathBuf> = (0..300)
                .map(|p| PathBuf::from(format!("/m/p_{p}")))
                .collect();
            let f_paths: Vec<Vec<PathBuf>> = (0..290)
                .map(|p| {
                    let max_f = if p < 4 { 66 } else { 1 };
                    (0..max_f)
                        .map(|f| parent_dirs[p].join(format!("f_{f}")))
                        .collect()
                })
                .collect();
            let s_paths: Vec<Vec<PathBuf>> = (0..8)
                .map(|hot| {
                    (0..1500)
                        .map(|f| parent_dirs[hot].join(format!("s_{f}")))
                        .collect()
                })
                .collect();
            let h_paths: Vec<Vec<PathBuf>> = (0..3)
                .map(|hot| {
                    (0..200)
                        .map(|f| parent_dirs[hot].join(format!("h_{f}")))
                        .collect()
                })
                .collect();
            let workers = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 6));
            let mut total_collapses = 0usize;
            let mut total_evictions = 0usize;
            let mut total_subtree_events = 0usize;

            let results: Vec<(usize, usize, usize)> = std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(workers);
                for worker_id in 0..workers {
                    let parent_dirs = &parent_dirs;
                    let f_paths = &f_paths;
                    let s_paths = &s_paths;
                    let h_paths = &h_paths;
                    handles.push(scope.spawn(move || {
                        let mut r_cache: HashMap<(usize, usize), PathBuf> =
                            HashMap::with_capacity(8192);
                        let mut local_collapses = 0usize;
                        let mut local_evictions = 0usize;
                        let mut local_subtree_events = 0usize;
                        let mut coalescer = BurstCoalescer::new();
                        let mut unresolved: Vec<(PathBuf, bool, Instant)> = Vec::new();
                        let mut step_targets = BTreeMap::new();
                        let mut batch = Vec::new();

                        for sched in (worker_id as u64..1000_u64).step_by(workers) {
                            let mut rng =
                                Rng(0x5EED_CAFE_BABE_0001
                                    ^ sched.wrapping_mul(0x9e37_79b9_7f4a_7c15));
                            coalescer.clear();
                            coalescer.seq = 0;
                            let mut now = Instant::now();
                            unresolved.clear();

                            let steps = match sched % 4 {
                                0 => 16,
                                1 => 10,
                                2 => 18,
                                _ => 24,
                            };

                            for step in 0..steps {
                                let delta_ms = match sched % 4 {
                                    2 => 500 + rng.range(1500) as u64,
                                    _ => 50 + rng.range(2200) as u64,
                                };
                                let target_now = now + Duration::from_millis(delta_ms);
                                while let Some(deadline) = coalescer.next_deadline() {
                                    if deadline > target_now {
                                        break;
                                    }
                                    now = deadline;
                                    step_targets.clear();
                                    coalescer.flush_due(now, &mut step_targets);
                                    assert_bounds(&coalescer);
                                    if !step_targets.is_empty() {
                                        resolve_and_check_liveness(
                                            &mut unresolved,
                                            &step_targets,
                                            now,
                                        );
                                    }
                                }
                                now = target_now;
                                step_targets.clear();
                                coalescer.flush_due(now, &mut step_targets);
                                assert_bounds(&coalescer);
                                if !step_targets.is_empty() {
                                    resolve_and_check_liveness(&mut unresolved, &step_targets, now);
                                }

                                batch.clear();
                                match sched % 4 {
                                    // Profile 0: exceed MAX_BURST_PARENTS (256) with mixed bursting and normal parents.
                                    0 if step == 0 => {
                                        let n_parents = 265 + rng.range(25);
                                        for f_parent in f_paths.iter().take(n_parents) {
                                            for path in f_parent {
                                                let subtree = rng.range(8) == 0;
                                                batch.push(make_change(path.clone(), subtree));
                                            }
                                        }
                                    }
                                    // Profile 1: exceed MAX_BURST_PENDING_PER_PARENT (1024) in a hot parent.
                                    1 if step == 0 => {
                                        let hot = rng.range(8);
                                        let n_files = 1100 + rng.range(400);
                                        for path in s_paths[hot].iter().take(n_files) {
                                            let subtree = rng.range(16) == 0;
                                            batch.push(make_change(path.clone(), subtree));
                                        }
                                    }
                                    // Profile 2: sustained storm on 1-3 parents testing BURST_MAX_HOLD liveness.
                                    2 => {
                                        let hot = rng.range(3);
                                        let count = if step == 0 { 70 } else { 5 + rng.range(30) };
                                        for _ in 0..count {
                                            let f = rng.range(200);
                                            let subtree = rng.range(5) == 0;
                                            batch.push(make_change(
                                                h_paths[hot][f].clone(),
                                                subtree,
                                            ));
                                        }
                                    }
                                    // Profile 3: arbitrary mixed traffic across parents, file counts, and subtrees.
                                    _ => {
                                        let count = 1 + rng.range(110);
                                        for _ in 0..count {
                                            let p = if rng.range(4) == 0 {
                                                rng.range(4)
                                            } else {
                                                rng.range(parent_dirs.len())
                                            };
                                            let f = rng.range(1400);
                                            let subtree = rng.range(6) == 0;
                                            let path = r_cache
                                                .entry((p, f))
                                                .or_insert_with(|| {
                                                    parent_dirs[p].join(format!("r_{f}"))
                                                })
                                                .clone();
                                            batch.push(make_change(path, subtree));
                                        }
                                    }
                                }

                                for change in &batch {
                                    if change.subtree {
                                        local_subtree_events += 1;
                                    }
                                    unresolved.push((change.path.clone(), change.subtree, now));
                                }

                                let prev_parents = coalescer.parents.len();
                                let new_parents_hit = prev_parents == MAX_BURST_PARENTS;
                                step_targets.clear();
                                coalescer.ingest_batch(&mut batch, now, &mut step_targets);
                                assert_bounds(&coalescer);
                                if new_parents_hit && !step_targets.is_empty() {
                                    local_evictions += 1;
                                }
                                local_collapses += coalescer
                                    .parents
                                    .values()
                                    .filter(|s| s.burst.as_ref().is_some_and(|b| b.collapsed))
                                    .count();

                                if !step_targets.is_empty() {
                                    resolve_and_check_liveness(&mut unresolved, &step_targets, now);
                                }
                            }

                            // Drain remaining pending burst windows at their exact deadlines.
                            let mut guard = 0usize;
                            while let Some(deadline) = coalescer.next_deadline() {
                                guard += 1;
                                assert!(guard <= MAX_BURST_PARENTS + 4);
                                now = deadline.max(now);
                                step_targets.clear();
                                coalescer.flush_due(now, &mut step_targets);
                                assert_bounds(&coalescer);
                                if !step_targets.is_empty() {
                                    resolve_and_check_liveness(&mut unresolved, &step_targets, now);
                                }
                            }
                            assert!(!coalescer.has_pending());
                            assert!(
                                unresolved.is_empty(),
                                "schedule {sched} lost {} events",
                                unresolved.len()
                            );
                        }
                        (local_collapses, local_evictions, local_subtree_events)
                    }));
                }
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });

            for (c, e, s) in results {
                total_collapses += c;
                total_evictions += e;
                total_subtree_events += s;
            }

            assert!(total_collapses > 0);
            assert!(total_evictions > 0);
            assert!(total_subtree_events > 0);
        }

        #[test]
        fn cross_parent_global_burst_coalesces_and_gates_checkpoint_until_flush() {
            let mut coalescer = BurstCoalescer::new();
            let t0 = Instant::now();
            // 60 distinct parents x 10 files each = 600 events (> GLOBAL_BURST_THRESHOLD=512),
            // while NO single parent hits per-parent BURST_THRESHOLD=64.
            let mut batch: Vec<Change> = (0..60)
                .flat_map(|dir_i| {
                    (0..10).map(move |file_i| {
                        make_change(
                            PathBuf::from(format!("/repo/pkg_{dir_i:02}/f_{file_i}.rs")),
                            false,
                        )
                    })
                })
                .collect();
            let mut targets = BTreeMap::new();
            coalescer.ingest_batch(&mut batch, t0, &mut targets);

            assert!(
                targets.is_empty(),
                "cross-parent global burst must hold uncommitted paths instead of emitting immediately"
            );
            assert!(coalescer.global_burst.is_some());
            // INV-51..52: `has_pending()` MUST be true so FSEvents checkpoint cannot advance early.
            assert!(coalescer.has_pending());
            let deadline = coalescer
                .next_deadline()
                .expect("global burst must expose quiet/max_hold deadline");
            assert_eq!(deadline, t0 + BURST_QUIET);

            // Sustained cross-parent writes cannot hold paths beyond BURST_MAX_HOLD.
            for step in 1..=5 {
                let now = t0 + Duration::from_secs(step * 2);
                let mut follow = vec![make_change(
                    PathBuf::from(format!("/repo/pkg_00/extra_{step}.rs")),
                    false,
                )];
                coalescer.ingest_batch(&mut follow, now, &mut targets);
                coalescer.flush_due(now, &mut targets);
            }
            assert!(
                !coalescer.has_pending(),
                "global burst must flush at BURST_MAX_HOLD (10s)"
            );
            assert_eq!(targets.len(), 605);
        }

        #[test]
        fn reconcile_startup_withholds_checkpoint_when_entries_unreadable() {
            use std::os::unix::fs::PermissionsExt;
            if unsafe { libc::geteuid() } == 0 {
                return;
            }
            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            let private = root.join("private");
            fs::create_dir_all(&private).unwrap();
            fs::write(private.join("secret.txt"), "unreadable startup entry").unwrap();
            fs::set_permissions(&private, fs::Permissions::from_mode(0o0)).unwrap();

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

            let (mut sub, attempt_resume) =
                Subscription::start(&mut conn, &coverage, true, false, &|_, _| Ok(())).unwrap();
            assert!(!attempt_resume);
            assert!(sub.journal.is_some());
            assert!(sub.cursor > 0);

            let default_policy = crate::WindowsInitialIndexPolicy::default();
            reconcile_startup(&mut conn, &coverage, &mut sub, &default_policy, None, None).unwrap();
            assert!(
                sub.journal.is_none(),
                "reconcile_startup must drop journal when entries_unreadable != 0"
            );
            assert!(
                resume::Journal::open(&coverage, &configured_watches(&coverage))
                    .unwrap()
                    .load(&conn, &coverage.scope)
                    .unwrap()
                    .is_none(),
                "reconcile_startup must withhold checkpoint when entries_unreadable != 0"
            );

            // Once permissions are restored and all entries are readable, checkpoint is persisted.
            fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();
            let (mut sub_clean, _) =
                Subscription::start(&mut conn, &coverage, true, false, &|_, _| Ok(())).unwrap();
            assert!(sub_clean.journal.is_some());
            reconcile_startup(
                &mut conn,
                &coverage,
                &mut sub_clean,
                &default_policy,
                None,
                None,
            )
            .unwrap();
            assert!(sub_clean.journal.is_some());
            assert!(
                resume::Journal::open(&coverage, &configured_watches(&coverage))
                    .unwrap()
                    .load(&conn, &coverage.scope)
                    .unwrap()
                    .is_some(),
                "reconcile_startup should save checkpoint once entries_unreadable == 0"
            );
        }

        #[test]
        fn persistent_unreadable_entries_do_not_trigger_full_reconcile_and_recover_targeted() {
            use std::os::unix::fs::PermissionsExt;
            if unsafe { libc::geteuid() } == 0 {
                return;
            }
            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            let private = root.join("private");
            let sibling = root.join("sibling");
            fs::create_dir_all(&private).unwrap();
            fs::create_dir_all(&sibling).unwrap();
            fs::write(private.join("secret.txt"), "protected").unwrap();
            fs::write(sibling.join("ok.txt"), "readable").unwrap();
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
            let full_starts = std::cell::Cell::new(0usize);
            let mut phase = 0usize;
            let result = maintain(
                &mut conn,
                coverage,
                MaintenancePolicy {
                    periodic: Duration::from_secs(30),
                    recovery_cooldown: Duration::from_millis(80),
                    persistent: false,
                    guarded_cache: false,
                    min_update_interval: Duration::from_millis(20),
                    burst_quiet: BURST_QUIET,
                    burst_max_hold: BURST_MAX_HOLD,
                    periodic_clock: None,
                },
                None,
                |s, _| {
                    full_starts.set(full_starts.get() + 1);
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
                            let reader = crate::open_read(&db)?;
                            if phase == 0 {
                                phase = 1;
                                assert!(
                                    crate::search(&reader, "secret", crate::Mode::Name, 20, None)?
                                        .is_empty()
                                );
                                // Flood noisy events under the blocked subtree and let >3x cooldown elapse.
                                for i in 0..10 {
                                    sink.borrow().as_ref().unwrap().change(
                                        &private.join(format!("noisy_{i}.dat")),
                                        0,
                                        false,
                                        false,
                                        false,
                                    );
                                }
                                std::thread::sleep(Duration::from_millis(280));
                                fs::write(sibling.join("ping.txt"), "still live")?;
                                sink.borrow().as_ref().unwrap().change(
                                    &sibling.join("ping.txt"),
                                    0,
                                    false,
                                    false,
                                    false,
                                );
                            } else if phase == 1 {
                                phase = 2;
                                // Still zero full reconciles after initial startup despite persistent unreadable dir.
                                assert_eq!(
                                    full_starts.get(),
                                    1,
                                    "persistent unreadable directory triggered full reconcile storm"
                                );
                                assert_eq!(
                                    crate::search(&reader, "ping", crate::Mode::Name, 20, None)?
                                        .len(),
                                    1
                                );
                                // Restoring permissions recovers secret.txt via targeted retry (still 1 full start).
                                fs::set_permissions(&private, fs::Permissions::from_mode(0o700))?;
                            } else {
                                let hits =
                                    crate::search(&reader, "secret", crate::Mode::Name, 20, None)?;
                                if hits.len() == 1 {
                                    assert_eq!(
                                        full_starts.get(),
                                        1,
                                        "targeted unreadable retry should not trigger full reconcile"
                                    );
                                    anyhow::bail!("recovered_targeted");
                                }
                            }
                        }
                        WatchEvent::Cached => unreachable!(),
                    }
                    Ok(())
                },
            );
            assert_eq!(
                result.unwrap_err().root_cause().to_string(),
                "recovered_targeted"
            );
        }

        #[test]
        fn persistent_startup_event_lost_reaches_ready_and_schedules_recovery() {
            assert_eq!(
                next_pre_ready_loss_action(0),
                PreReadyLossAction::RetryNow { next_retries: 1 }
            );
            assert_eq!(
                next_pre_ready_loss_action(1),
                PreReadyLossAction::RetryNow { next_retries: 2 }
            );
            assert_eq!(
                next_pre_ready_loss_action(MAX_PRE_READY_RETRIES),
                PreReadyLossAction::PublishReadyAndScheduleRecovery
            );

            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("initial.txt"), "seed").unwrap();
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
            let stop = crate::WatchStop::new();
            let starts = std::cell::Cell::new(0usize);
            let mut saw_ready = false;
            let mut saw_recovery = false;

            maintain_with_stop(
                &mut conn,
                coverage,
                MaintenancePolicy {
                    periodic: Duration::from_secs(3600),
                    recovery_cooldown: Duration::from_millis(35),
                    persistent: false,
                    guarded_cache: false,
                    min_update_interval: Duration::from_millis(10),
                    burst_quiet: BURST_QUIET,
                    burst_max_hold: BURST_MAX_HOLD,
                    periodic_clock: None,
                },
                &crate::WindowsInitialIndexPolicy::default(),
                None,
                Some(StopSignal::Control(&stop)),
                |sink, _| {
                    let attempt = starts.get() + 1;
                    starts.set(attempt);
                    if attempt == 1 {
                        // Drop notifications during startup before Ready.
                        fs::write(root.join("missed_at_start.txt"), "churn").unwrap();
                        sink.lost();
                    }
                    Ok(())
                },
                |event| {
                    match event {
                        WatchEvent::Ready => {
                            saw_ready = true;
                            // Mutate without emitting a change event so only scheduled
                            // recovery_cooldown reconciliation can discover this file.
                            fs::write(root.join("recovered_by_cooldown.txt"), "ok")?;
                        }
                        WatchEvent::Updated => {
                            let reader = crate::open_read(&db)?;
                            if crate::search(
                                &reader,
                                "recovered_by_cooldown",
                                crate::Mode::Name,
                                10,
                                None,
                            )?
                            .len()
                                == 1
                            {
                                saw_recovery = true;
                                stop.stop();
                            }
                        }
                        WatchEvent::Cached => unreachable!(),
                    }
                    Ok(())
                },
            )
            .unwrap();

            assert!(
                saw_ready,
                "persistent startup loss must reach WatchEvent::Ready"
            );
            assert!(
                saw_recovery,
                "post-Ready recovery_cooldown must reconcile missed startup changes"
            );
            assert!(starts.get() >= 2, "expected recovery subscription re-arm");
        }

        #[test]
        fn noop_cursor_updates_throttle_until_interval_and_flush_on_change_or_shutdown() {
            let dir = TestDirectory::new();
            let root = dir.0.join("root");
            fs::create_dir_all(&root).unwrap();
            let seed = root.join("seed.txt");
            fs::write(&seed, "unchanged").unwrap();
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
            resume::install_invalidation(&conn).unwrap();

            let load_saved_cursor = || -> Option<u64> {
                let reader = crate::open_read(&db).unwrap();
                resume::Journal::open(&coverage, &configured_watches(&coverage))
                    .unwrap()
                    .load(&reader, &coverage.scope)
                    .unwrap()
            };

            let clock = Arc::new(TestClock::default());
            let stop = crate::WatchStop::new();
            let sink_slot = Arc::new(std::sync::Mutex::new(None::<Arc<Sink>>));
            let sink_slot_start = Arc::clone(&sink_slot);
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let (updated_tx, updated_rx) = std::sync::mpsc::channel();

            let real_file = root.join("real_change.txt");

            std::thread::scope(|scope_threads| {
                let stop_ref = &stop;
                let sink_ref = &sink_slot;
                let coverage_ref = &coverage;
                let load_ref = &load_saved_cursor;
                let seed_ref = &seed;
                let real_ref = &real_file;
                let dir_ref = &dir.0;
                let clock_bg = Arc::clone(&clock);
                let driver_handle = scope_threads.spawn(move || {
                    struct StopGuard<'a>(&'a crate::WatchStop);
                    impl Drop for StopGuard<'_> {
                        fn drop(&mut self) {
                            self.0.stop();
                        }
                    }
                    let _stop_guard = StopGuard(stop_ref);

                    ready_rx
                        .recv_timeout(Duration::from_secs(5))
                        .expect("expected WatchEvent::Ready");
                    let sink = sink_ref.lock().unwrap().clone().unwrap();
                    let c0 = load_ref().expect("initial cursor must be saved at Ready");
                    // Advance the volume FSEvents watermark by >= 5 so `Journal::load`'s
                    // `id <= current_id()` sanity bound accepts `c0 + 1 ..= c0 + 5`.
                    let journal_probe =
                        resume::Journal::open(coverage_ref, &configured_watches(coverage_ref))
                            .unwrap();
                    let bump_deadline = Instant::now() + Duration::from_secs(3);
                    let mut seq = 0usize;
                    while journal_probe.current_id().unwrap() < c0 + 5
                        && Instant::now() < bump_deadline
                    {
                        for _ in 0..8 {
                            seq += 1;
                            let p = dir_ref.join(format!("bump_{seq}.tmp"));
                            fs::write(&p, "x").unwrap();
                            let _ = fs::remove_file(&p);
                        }
                        if journal_probe.current_id().unwrap() < c0 + 5 {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    let head = journal_probe.current_id().unwrap();
                    assert!(
                        head >= c0 + 5,
                        "expected FSEvents ID headroom ({head} vs {c0})"
                    );

                    // 1. Consecutive no-op cursor advances before NOOP_CURSOR_SAVE_INTERVAL (19s < 20s)
                    // must NOT write to SQLite.
                    clock_bg.advance(Duration::from_secs(10));
                    sink.change(seed_ref, c0 + 1, false, false, false);
                    sink.checkpoint(c0 + 1, false);
                    std::thread::sleep(Duration::from_millis(40));
                    assert_eq!(
                        load_ref(),
                        Some(c0),
                        "no-op cursor at 10s must be throttled"
                    );

                    clock_bg.advance(Duration::from_secs(9));
                    sink.change(seed_ref, c0 + 2, false, false, false);
                    sink.checkpoint(c0 + 2, false);
                    std::thread::sleep(Duration::from_millis(40));
                    assert_eq!(
                        load_ref(),
                        Some(c0),
                        "consecutive no-op cursor at 19s (< 20s) must still be throttled"
                    );

                    // 2. Once NOOP_CURSOR_SAVE_INTERVAL (20s) elapses, no-op cursor persists.
                    clock_bg.advance(Duration::from_secs(1));
                    sink.change(seed_ref, c0 + 3, false, false, false);
                    sink.checkpoint(c0 + 3, false);
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while load_ref() != Some(c0 + 3) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    assert_eq!(
                        load_ref(),
                        Some(c0 + 3),
                        "no-op cursor must persist once 20s interval elapses"
                    );

                    // 3. Immediate real change (`outcome.changed == true`) flushes cursor immediately
                    // even when 0s has elapsed since the previous save.
                    fs::write(real_ref, "new indexed file").unwrap();
                    sink.change(real_ref, c0 + 4, false, false, false);
                    sink.checkpoint(c0 + 4, false);
                    updated_rx
                        .recv_timeout(Duration::from_secs(2))
                        .expect("expected WatchEvent::Updated for real change");
                    assert_eq!(
                        load_ref(),
                        Some(c0 + 4),
                        "real index mutation must flush cursor immediately without 20s throttle"
                    );

                    // 4. Subsequent no-op cursor is throttled in memory, then flushed immediately on
                    // clean watch shutdown (`stop.stop()`).
                    sink.change(seed_ref, c0 + 5, false, false, false);
                    sink.checkpoint(c0 + 5, false);
                    std::thread::sleep(Duration::from_millis(40));
                    assert_eq!(
                        load_ref(),
                        Some(c0 + 4),
                        "post-change no-op cursor must be throttled before shutdown"
                    );
                    stop_ref.stop();
                    c0 + 5
                });

                maintain_with_stop(
                    &mut conn,
                    Arc::clone(&coverage),
                    MaintenancePolicy {
                        periodic: Duration::from_secs(3600),
                        recovery_cooldown: Duration::from_secs(30),
                        persistent: true,
                        guarded_cache: false,
                        min_update_interval: Duration::from_millis(10),
                        burst_quiet: BURST_QUIET,
                        burst_max_hold: BURST_MAX_HOLD,
                        periodic_clock: Some(clock),
                    },
                    &crate::WindowsInitialIndexPolicy::default(),
                    None,
                    Some(StopSignal::Control(&stop)),
                    |s, _| {
                        *sink_slot_start.lock().unwrap() = Some(Arc::clone(s));
                        Ok(())
                    },
                    |event| {
                        match event {
                            WatchEvent::Ready => {
                                let _ = ready_tx.send(());
                            }
                            WatchEvent::Updated => {
                                let _ = updated_tx.send(());
                            }
                            WatchEvent::Cached => {}
                        }
                        Ok(())
                    },
                )
                .unwrap();

                let expected_final = driver_handle.join().unwrap();
                assert_eq!(
                    load_saved_cursor(),
                    Some(expected_final),
                    "clean watch shutdown must flush throttled pending cursor"
                );
            });
        }

        #[test]
        fn multi_root_live_fsevents_and_replay_exclude_caches_and_siblings() {
            let dir = TestDirectory::new();
            let root_a = dir.0.join("apps");
            let root_b = dir.0.join("user_home");
            let docs_a = root_a.join("docs");
            let docs_b = root_b.join("docs");
            let sibling_c = dir.0.join("unwatched_var");
            let caches_b = root_b.join("Library/Caches");
            let db_dir = root_b.join("Library/Application Support/Lumen");
            for d in [&docs_a, &docs_b, &sibling_c, &caches_b, &db_dir] {
                fs::create_dir_all(d).unwrap();
            }
            let db = db_dir.join("index.sqlite");
            let scope = Scope {
                roots: vec![root_a.clone(), root_b.clone()],
                ..Scope::default()
            };
            let coverage = Arc::new(Coverage::new(db.clone(), &scope).unwrap());
            let roots = configured_watches(&coverage);
            let journal = resume::Journal::open(&coverage, &roots)
                .expect("multi-root Data-volume scope must open Journal");
            assert_eq!(journal.paths().len(), 2);

            // Part 1: Direct kernel FSEvents stream verification on multi-root `RelativeToDevice`.
            // Even when userspace `Coverage::allows` would allow `/private/tmp/.../Library/Caches/*`,
            // `FSEventStreamSetExclusionPaths` must suppress file events inside `caches_b` and `db_dir`,
            // and multi-root scoping must suppress `sibling_c`.
            let fence = journal.current_id().unwrap();
            let (raw_sink, raw_rx) = Sink::new(&coverage, roots.clone(), db.clone(), true);
            let stream = super::super::fsevents::Stream::start(
                journal.paths(),
                &raw_sink,
                Some((journal.device, fence)),
            )
            .expect("multi-root device-relative FSEvents stream must start");

            let mut saw_history_done = false;
            let hist_deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < hist_deadline {
                if let Ok(Event::Checkpoint {
                    history_done: true, ..
                }) = raw_rx.recv_timeout(Duration::from_millis(100))
                {
                    saw_history_done = true;
                    break;
                }
            }
            assert!(
                saw_history_done,
                "multi-root device-relative stream must emit aggregated history_done"
            );

            // Causally flush asynchronous `fseventsd` ingestion of the setup `create_dir_all`
            // calls before measuring kernel exclusion behavior: `FSEventStreamSetExclusionPaths`
            // filters descendants beneath excluded directories, whereas the initial `mkdir` event
            // on `Library/Caches` itself can arrive after `fence` if `fseventsd` lags behind VFS.
            let flush_a = docs_a.join("setup_flush_a.txt");
            let flush_b = docs_b.join("setup_flush_b.txt");
            fs::write(&flush_a, "flush").unwrap();
            fs::write(&flush_b, "flush").unwrap();
            let mut flushed_a = false;
            let mut flushed_b = false;
            let flush_deadline = Instant::now() + Duration::from_secs(5);
            while (!flushed_a || !flushed_b) && Instant::now() < flush_deadline {
                if let Ok(Event::Change(change)) = raw_rx.recv_timeout(Duration::from_millis(100)) {
                    if change.path == flush_a {
                        flushed_a = true;
                    }
                    if change.path == flush_b {
                        flushed_b = true;
                    }
                }
            }
            assert!(
                flushed_a && flushed_b,
                "expected causal setup flush markers on both roots (flushed_a={flushed_a}, flushed_b={flushed_b})"
            );
            while raw_rx.try_recv().is_ok() {}

            let cache_noise = caches_b.join("safari_cache_noise.txt");
            let cache_nested = caches_b.join("nested_cache/deep_noise.txt");
            let db_noise = db_dir.join("wal_churn.tmp");
            let sibling_noise = sibling_c.join("unwatched_noise.txt");
            let live_a = docs_a.join("kernel_alpha.txt");
            let live_b = docs_b.join("kernel_beta.txt");
            fs::write(&sibling_noise, "ignore").unwrap();
            fs::create_dir_all(cache_nested.parent().unwrap()).unwrap();
            fs::write(&cache_noise, "ignore").unwrap();
            fs::write(&cache_nested, "ignore").unwrap();
            fs::write(&db_noise, "ignore").unwrap();
            fs::write(&live_a, "a").unwrap();
            fs::write(&live_b, "b").unwrap();

            let mut got_a = false;
            let mut got_b = false;
            let mut observed_paths = Vec::new();
            let live_deadline = Instant::now() + Duration::from_secs(5);
            while (!got_a || !got_b) && Instant::now() < live_deadline {
                if let Ok(Event::Change(change)) = raw_rx.recv_timeout(Duration::from_millis(100)) {
                    if change.path == live_a {
                        got_a = true;
                    }
                    if change.path == live_b {
                        got_b = true;
                    }
                    observed_paths.push(change.path);
                }
            }
            drop(stream);
            assert!(
                got_a && got_b,
                "expected live kernel FSEvents for both roots (got_a={got_a}, got_b={got_b}, observed={observed_paths:?})"
            );
            for p in &observed_paths {
                assert!(
                    !p.starts_with(&sibling_c),
                    "unwatched sibling leaked into multi-root stream: {p:?}"
                );
                assert!(
                    !p.starts_with(&caches_b),
                    "kernel FSEventStreamSetExclusionPaths failed to suppress Library/Caches event: {p:?}"
                );
                assert!(
                    !p.starts_with(&db_dir),
                    "kernel FSEventStreamSetExclusionPaths failed to suppress DB dir event: {p:?}"
                );
            }
            let _ = fs::remove_file(&flush_a);
            let _ = fs::remove_file(&flush_b);
            let _ = fs::remove_file(&cache_noise);
            let _ = fs::remove_dir_all(caches_b.join("nested_cache"));
            let _ = fs::remove_file(&db_noise);

            // Part 2: End-to-end `watch_with_control` multi-root live indexing + offline journal replay.
            let stop1 = Arc::new(crate::WatchStop::new());
            let (ev_tx1, ev_rx1) = std::sync::mpsc::channel();
            let db_bg1 = db.clone();
            let scope_bg1 = scope.clone();
            let stop1_bg = Arc::clone(&stop1);
            let h1 = std::thread::spawn(move || {
                crate::watch_with_control(
                    &db_bg1,
                    &scope_bg1,
                    None,
                    false,
                    Some(stop1_bg),
                    move |ev| {
                        let _ = ev_tx1.send(ev);
                        Ok(())
                    },
                )
            });

            assert_eq!(
                ev_rx1.recv_timeout(Duration::from_secs(5)).unwrap(),
                WatchEvent::Ready
            );

            fs::write(docs_a.join("live_alpha.txt"), "a").unwrap();
            fs::write(docs_b.join("live_beta.txt"), "b").unwrap();

            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let reader = crate::open_read(&db).unwrap();
                let has_a = !crate::search(&reader, "live_alpha", crate::Mode::Name, 10, None)
                    .unwrap()
                    .is_empty();
                let has_b = !crate::search(&reader, "live_beta", crate::Mode::Name, 10, None)
                    .unwrap()
                    .is_empty();
                if has_a && has_b {
                    assert!(
                        crate::search(&reader, "unwatched_noise", crate::Mode::Name, 10, None)
                            .unwrap()
                            .is_empty()
                    );
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for multi-root live FSEvents updates (has_a={has_a}, has_b={has_b})"
                );
                let _ = ev_rx1.recv_timeout(Duration::from_millis(100));
            }

            stop1.stop();
            h1.join().unwrap().unwrap();

            // Mutate both roots while offline and verify multi-root journal replay.
            fs::write(docs_a.join("offline_alpha.txt"), "oa").unwrap();
            fs::write(docs_b.join("offline_beta.txt"), "ob").unwrap();

            let stop2 = Arc::new(crate::WatchStop::new());
            let (ev_tx2, ev_rx2) = std::sync::mpsc::channel();
            let db_bg2 = db.clone();
            let stop2_bg = Arc::clone(&stop2);
            let h2 = std::thread::spawn(move || {
                crate::watch_with_control(
                    &db_bg2,
                    &Scope::default(),
                    None,
                    true,
                    Some(stop2_bg),
                    move |ev| {
                        let _ = ev_tx2.send(ev);
                        Ok(())
                    },
                )
            });

            let mut saw_ready2 = false;
            for _ in 0..4 {
                if ev_rx2.recv_timeout(Duration::from_secs(5)).unwrap() == WatchEvent::Ready {
                    saw_ready2 = true;
                    break;
                }
            }
            assert!(saw_ready2, "restarted multi-root watcher must emit Ready");
            let reader2 = crate::open_read(&db).unwrap();
            assert_eq!(
                crate::search(&reader2, "offline_alpha", crate::Mode::Name, 10, None)
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(
                crate::search(&reader2, "offline_beta", crate::Mode::Name, 10, None)
                    .unwrap()
                    .len(),
                1
            );
            stop2.stop();
            h2.join().unwrap().unwrap();
        }
    }
}

#[cfg(any(target_os = "macos", windows))]
pub use engine::{watch_with_control, watch_with_policy, watch_with_stop};
