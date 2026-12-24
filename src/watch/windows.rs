use crate::{Result, Scope};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub(super) const FILE_ACTION_ADDED: u32 = 1;
pub(super) const FILE_ACTION_REMOVED: u32 = 2;
pub(super) const FILE_ACTION_MODIFIED: u32 = 3;
pub(super) const FILE_ACTION_RENAMED_OLD_NAME: u32 = 4;
pub(super) const FILE_ACTION_RENAMED_NEW_NAME: u32 = 5;

const USN_REASON_FILE_CREATE: u32 = 0x0000_0100;
const USN_REASON_FILE_DELETE: u32 = 0x0000_0200;
const USN_REASON_RENAME_OLD_NAME: u32 = 0x0000_1000;
const USN_REASON_RENAME_NEW_NAME: u32 = 0x0000_2000;
const USN_REASON_HARD_LINK_CHANGE: u32 = 0x0001_0000;
const USN_REASON_REPARSE_POINT_CHANGE: u32 = 0x0010_0000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;

pub(super) fn notify_action_subtree(action: u32) -> bool {
    match action {
        FILE_ACTION_ADDED
        | FILE_ACTION_REMOVED
        | FILE_ACTION_RENAMED_OLD_NAME
        | FILE_ACTION_RENAMED_NEW_NAME => true,
        FILE_ACTION_MODIFIED => false,
        _ => true,
    }
}

pub(super) fn parse_notify_buffer(
    buf: &[u8],
    mut on_entry: impl FnMut(u32, &[u16]),
) -> std::result::Result<(), ()> {
    if buf.is_empty() {
        return Ok(());
    }
    let mut name_buf = Vec::new();
    let mut offset = 0usize;
    loop {
        if offset.checked_add(12).is_none_or(|end| end > buf.len()) {
            return Err(());
        }
        let next_offset =
            u32::from_le_bytes(buf[offset..offset + 4].try_into().map_err(|_| ())?) as usize;
        let action = u32::from_le_bytes(buf[offset + 4..offset + 8].try_into().map_err(|_| ())?);
        let name_bytes =
            u32::from_le_bytes(buf[offset + 8..offset + 12].try_into().map_err(|_| ())?) as usize;
        if !name_bytes.is_multiple_of(2) {
            return Err(());
        }
        let name_start = offset + 12;
        let Some(name_end) = name_start.checked_add(name_bytes) else {
            return Err(());
        };
        if name_end > buf.len() {
            return Err(());
        }
        name_buf.clear();
        name_buf.reserve(name_bytes / 2);
        let (chunks, _) = buf[name_start..name_end].as_chunks::<2>();
        for chunk in chunks {
            name_buf.push(u16::from_le_bytes(*chunk));
        }
        on_entry(action, &name_buf);
        if next_offset == 0 {
            break;
        }
        if next_offset < 12 {
            return Err(());
        }
        let Some(next) = offset.checked_add(next_offset) else {
            return Err(());
        };
        if next > buf.len() {
            return Err(());
        }
        offset = next;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum UsnFileId {
    V2(u64),
    V3([u8; 16]),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ParsedUsnRecord {
    pub(crate) file_id: UsnFileId,
    pub(crate) parent_id: UsnFileId,
    pub(crate) usn: i64,
    pub(crate) reason: u32,
    pub(crate) file_attributes: u32,
    pub(crate) name_utf16: Vec<u16>,
}

impl ParsedUsnRecord {
    pub(super) fn is_removal_or_old_name(&self) -> bool {
        (self.reason
            & (USN_REASON_FILE_DELETE | USN_REASON_RENAME_OLD_NAME | USN_REASON_HARD_LINK_CHANGE))
            != 0
    }

    pub(super) fn is_subtree(&self) -> bool {
        (self.file_attributes & FILE_ATTRIBUTE_DIRECTORY) != 0
            || (self.reason
                & (USN_REASON_FILE_CREATE
                    | USN_REASON_FILE_DELETE
                    | USN_REASON_RENAME_OLD_NAME
                    | USN_REASON_RENAME_NEW_NAME
                    | USN_REASON_HARD_LINK_CHANGE
                    | USN_REASON_REPARSE_POINT_CHANGE))
                != 0
    }
}

pub(super) fn parse_usn_buffer(
    buf: &[u8],
    mut on_record: impl FnMut(ParsedUsnRecord),
) -> Option<i64> {
    if buf.len() < 8 {
        return None;
    }
    let next_usn = i64::from_le_bytes(buf[0..8].try_into().ok()?);
    let mut offset = 8usize;
    while offset + 8 <= buf.len() {
        let record_len = u32::from_le_bytes(buf[offset..offset + 4].try_into().ok()?) as usize;
        let major = u16::from_le_bytes(buf[offset + 4..offset + 6].try_into().ok()?);
        if record_len < 8 {
            return None;
        }
        let end = offset.checked_add(record_len)?;
        if end > buf.len() {
            return None;
        }
        let rec = &buf[offset..end];
        match major {
            2 if rec.len() >= 60 => {
                let file_id = UsnFileId::V2(u64::from_le_bytes(rec[8..16].try_into().ok()?));
                let parent_id = UsnFileId::V2(u64::from_le_bytes(rec[16..24].try_into().ok()?));
                let usn = i64::from_le_bytes(rec[24..32].try_into().ok()?);
                let reason = u32::from_le_bytes(rec[40..44].try_into().ok()?);
                let file_attributes = u32::from_le_bytes(rec[52..56].try_into().ok()?);
                let name_len = u16::from_le_bytes(rec[56..58].try_into().ok()?) as usize;
                let name_off = u16::from_le_bytes(rec[58..60].try_into().ok()?) as usize;
                let name_utf16 = decode_usn_name(rec, 60, name_off, name_len)?;
                on_record(ParsedUsnRecord {
                    file_id,
                    parent_id,
                    usn,
                    reason,
                    file_attributes,
                    name_utf16,
                });
            }
            3 if rec.len() >= 76 => {
                let file_id = UsnFileId::V3(rec[8..24].try_into().ok()?);
                let parent_id = UsnFileId::V3(rec[24..40].try_into().ok()?);
                let usn = i64::from_le_bytes(rec[40..48].try_into().ok()?);
                let reason = u32::from_le_bytes(rec[56..60].try_into().ok()?);
                let file_attributes = u32::from_le_bytes(rec[68..72].try_into().ok()?);
                let name_len = u16::from_le_bytes(rec[72..74].try_into().ok()?) as usize;
                let name_off = u16::from_le_bytes(rec[74..76].try_into().ok()?) as usize;
                let name_utf16 = decode_usn_name(rec, 76, name_off, name_len)?;
                on_record(ParsedUsnRecord {
                    file_id,
                    parent_id,
                    usn,
                    reason,
                    file_attributes,
                    name_utf16,
                });
            }
            // Unknown records (e.g. V4 ranges) cannot safely advance this name index.
            _ => return None,
        }
        offset = end;
    }
    (offset == buf.len()).then_some(next_usn)
}

fn decode_usn_name(
    rec: &[u8],
    min_off: usize,
    name_off: usize,
    name_len: usize,
) -> Option<Vec<u16>> {
    if name_len == 0 {
        return Some(Vec::new());
    }
    if !name_len.is_multiple_of(2) || name_off < min_off {
        return None;
    }
    let name_end = name_off.checked_add(name_len)?;
    if name_end > rec.len() {
        return None;
    }
    let mut out = Vec::with_capacity(name_len / 2);
    let (chunks, _) = rec[name_off..name_end].as_chunks::<2>();
    for chunk in chunks {
        out.push(u16::from_le_bytes(*chunk));
    }
    Some(out)
}

pub(super) fn strip_windows_verbatim_prefix(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.to_owned()
    }
}

pub(super) fn to_extended_windows_str(raw: &str) -> String {
    let normalized: String = raw
        .chars()
        .map(|c| if c == '/' { '\\' } else { c })
        .collect();
    if normalized.starts_with(r"\\?\") {
        normalized
    } else if let Some(unc) = normalized.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{unc}")
    } else {
        format!(r"\\?\{normalized}")
    }
}

pub(super) const KEY: &str = "watch_win_usn_v2";
pub(super) const LEGACY_KEY: &str = "watch_win_usn_v1";
use crate::index::INITIAL_BUILD_KEY as BUILDING_KEY;

pub(super) const WIN_ERR_FILE_NOT_FOUND: u32 = 2;
pub(super) const WIN_ERR_PATH_NOT_FOUND: u32 = 3;
pub(super) const WIN_ERR_ACCESS_DENIED: u32 = 5;
pub(super) const WIN_ERR_SHARING_VIOLATION: u32 = 32;
pub(super) const WIN_ERR_INVALID_PARAMETER: u32 = 87;
pub(super) const WIN_ERR_DELETE_PENDING: u32 = 303;

/// Errors from `OpenFileById` that must skip an individual USN record instead of
/// aborting the whole volume replay (e.g., short-lived files or protected OS dirs
/// outside user permissions on `C:\`).
pub(super) fn is_nonfatal_open_file_by_id_error(err: u32) -> bool {
    matches!(
        err,
        WIN_ERR_FILE_NOT_FOUND
            | WIN_ERR_PATH_NOT_FOUND
            | WIN_ERR_ACCESS_DENIED
            | WIN_ERR_SHARING_VIOLATION
            | WIN_ERR_INVALID_PARAMETER
            | WIN_ERR_DELETE_PENDING
    )
}

pub(crate) fn drive_letter_from_str(raw: &str) -> Option<u8> {
    let trimmed = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix(r"\\.\"))
        .unwrap_or(raw);
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some(bytes[0].to_ascii_uppercase())
    } else {
        None
    }
}

pub(crate) fn partition_roots_by_drive(
    roots: &[PathBuf],
) -> (BTreeMap<u8, Vec<PathBuf>>, Vec<PathBuf>) {
    let mut by_drive: BTreeMap<u8, Vec<PathBuf>> = BTreeMap::new();
    let mut untracked = Vec::new();
    for root in roots {
        if let Some(drive) = drive_letter_from_str(&root.to_string_lossy()) {
            by_drive.entry(drive).or_default().push(root.clone());
        } else {
            untracked.push(root.clone());
        }
    }
    (by_drive, untracked)
}

pub(crate) type PdfHelperIdentity = (u64, [u8; 16], u64, u64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VolumeIdentity {
    pub(crate) drive: u8,
    pub(crate) volume_serial: u32,
    pub(crate) journal_id: u64,
    pub(crate) roots: Vec<(PathBuf, u64, [u8; 16])>,
    pub(crate) pdf_helper: Option<PdfHelperIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VolumeCheckpoint {
    pub(crate) identity: VolumeIdentity,
    pub(crate) next_usn: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MultiVolumeCheckpoint {
    pub(crate) scope: Scope,
    pub(crate) volumes: BTreeMap<u8, VolumeCheckpoint>,
}

/// Persistent per-volume build state written before initial enumeration and cleared
/// atomically in the final `scan -> watch_win_usn_v2 -> clear building` commit transaction.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct VolumeBuildRecord {
    pub(crate) drive: u8,
    pub(crate) identity: Option<VolumeIdentity>,
    pub(crate) baseline_usn: Option<u64>,
    pub(crate) engine: String,
    pub(crate) completed: bool,
    pub(crate) committed_usn: Option<u64>,
}

impl VolumeBuildRecord {
    pub(crate) fn owns_checkpoint(&self, checkpoint: &VolumeCheckpoint) -> bool {
        self.completed
            && self.committed_usn == Some(checkpoint.next_usn)
            && self.identity.as_ref() == Some(&checkpoint.identity)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct InitialBuildState {
    pub(crate) scope: Scope,
    pub(crate) volumes: BTreeMap<u8, VolumeBuildRecord>,
    pub(crate) untracked_completed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LiveJournalBounds {
    pub(crate) journal_id: u64,
    pub(crate) first_usn: i64,
    pub(crate) lowest_valid_usn: i64,
    pub(crate) next_usn: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VolumeRecoveryPlan {
    Replay {
        drive: u8,
        saved_usn: u64,
    },
    Reconcile {
        drive: u8,
        fence_usn: Option<u64>,
        reason: &'static str,
    },
}

pub(crate) fn diagnose_cursor_invalidation(
    current: &VolumeIdentity,
    saved: Option<&VolumeCheckpoint>,
    live: Option<LiveJournalBounds>,
) -> &'static str {
    let Some(saved) = saved else {
        return "missing_checkpoint";
    };
    let Some(live) = live else {
        return "journal_unavailable";
    };
    if saved.identity != *current {
        if saved.identity.journal_id != current.journal_id {
            return "journal_id_changed";
        }
        if saved.identity.volume_serial != current.volume_serial {
            return "volume_serial_changed";
        }
        return "volume_identity_changed";
    }
    if saved.next_usn == 0 {
        return "zero_saved_usn";
    }
    if live.journal_id != current.journal_id {
        return "journal_id_changed";
    }
    if live.first_usn < 0 || live.lowest_valid_usn < 0 || live.next_usn <= 0 {
        return "invalid_journal_bounds";
    }
    if saved.next_usn < live.first_usn as u64 {
        return "journal_truncated_first_usn";
    }
    if saved.next_usn < live.lowest_valid_usn as u64 {
        return "journal_truncated_lowest_valid_usn";
    }
    if saved.next_usn > live.next_usn as u64 {
        return "cursor_ahead_of_next_usn";
    }
    "valid"
}

pub(crate) fn validate_volume_cursor(
    current: &VolumeIdentity,
    saved: Option<&VolumeCheckpoint>,
    live: Option<LiveJournalBounds>,
) -> Option<u64> {
    let saved = saved?;
    let live = live?;
    if saved.identity != *current || saved.next_usn == 0 {
        return None;
    }
    let min_valid_usn = live.first_usn.max(live.lowest_valid_usn);
    let valid = live.journal_id == current.journal_id
        && live.first_usn >= 0
        && live.lowest_valid_usn >= 0
        && live.next_usn > 0
        && saved.next_usn >= min_valid_usn as u64
        && saved.next_usn <= live.next_usn as u64;
    valid.then_some(saved.next_usn)
}

pub(crate) fn plan_volume_recoveries(
    live_volumes: &[(VolumeIdentity, Option<LiveJournalBounds>)],
    saved: &BTreeMap<u8, VolumeCheckpoint>,
) -> Vec<VolumeRecoveryPlan> {
    live_volumes
        .iter()
        .map(|(identity, live)| {
            let saved_cp = saved.get(&identity.drive);
            if let Some(saved_usn) = validate_volume_cursor(identity, saved_cp, *live) {
                VolumeRecoveryPlan::Replay {
                    drive: identity.drive,
                    saved_usn,
                }
            } else {
                let reason = diagnose_cursor_invalidation(identity, saved_cp, *live);
                let fence_usn = live
                    .filter(|info| info.journal_id == identity.journal_id && info.next_usn > 0)
                    .map(|info| info.next_usn as u64);
                VolumeRecoveryPlan::Reconcile {
                    drive: identity.drive,
                    fence_usn,
                    reason,
                }
            }
        })
        .collect()
}

/// Hardened USN range replay state machine over `[saved_usn, live.next_usn)`.
/// Never reports success on short reads (<8 bytes), premature EOF before `target_end_usn`,
/// stalled cursors (`next_usn <= start_usn`), corrupt buffers, target overflow, or timeout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UsnReplayLoopOutcome {
    Replayed { end_usn: u64, replayed_records: u64 },
    Failed(&'static str),
    Stopped,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn replay_usn_range_with<FRead, FProcess>(
    saved_usn: u64,
    live: LiveJournalBounds,
    expected_journal_id: u64,
    max_targets: usize,
    deadline: std::time::Instant,
    stop: &std::sync::atomic::AtomicBool,
    mut read_chunk: FRead,
    mut process_record: FProcess,
) -> UsnReplayLoopOutcome
where
    FRead: FnMut(i64) -> Option<Vec<u8>>,
    FProcess: FnMut(ParsedUsnRecord) -> std::result::Result<usize, ()>,
{
    use std::sync::atomic::Ordering;

    if live.journal_id != expected_journal_id {
        return UsnReplayLoopOutcome::Failed("journal_id_mismatch");
    }
    if live.first_usn < 0 || live.lowest_valid_usn < 0 || live.next_usn <= 0 {
        return UsnReplayLoopOutcome::Failed("invalid_journal_bounds");
    }
    if saved_usn < live.first_usn as u64 {
        return UsnReplayLoopOutcome::Failed("journal_truncated_first_usn");
    }
    if saved_usn < live.lowest_valid_usn as u64 {
        return UsnReplayLoopOutcome::Failed("journal_truncated_lowest_valid_usn");
    }
    if saved_usn > live.next_usn as u64 {
        return UsnReplayLoopOutcome::Failed("cursor_ahead_of_next_usn");
    }

    let target_end_usn = live.next_usn;
    let mut start_usn = saved_usn as i64;
    if start_usn == target_end_usn {
        return UsnReplayLoopOutcome::Replayed {
            end_usn: saved_usn,
            replayed_records: 0,
        };
    }

    let mut replayed_records = 0u64;
    while start_usn < target_end_usn {
        if stop.load(Ordering::Acquire) {
            return UsnReplayLoopOutcome::Stopped;
        }
        if std::time::Instant::now() >= deadline {
            return UsnReplayLoopOutcome::Failed("replay_timeout");
        }
        let Some(chunk) = read_chunk(start_usn) else {
            return UsnReplayLoopOutcome::Failed("read_usn_failed");
        };
        if chunk.len() < 8 {
            return UsnReplayLoopOutcome::Failed("short_usn_read");
        }
        if chunk.len() == 8 {
            let next = i64::from_le_bytes(chunk[0..8].try_into().expect("8-byte USN cursor"));
            if next <= start_usn || next < target_end_usn {
                return UsnReplayLoopOutcome::Failed("usn_no_progress");
            }
            break;
        }
        let mut records = Vec::new();
        let Some(next_usn) = parse_usn_buffer(&chunk, |rec| records.push(rec)) else {
            return UsnReplayLoopOutcome::Failed("corrupt_usn_buffer");
        };
        if next_usn <= start_usn {
            return UsnReplayLoopOutcome::Failed("usn_cursor_stalled");
        }
        for rec in records {
            if !(start_usn..next_usn).contains(&rec.usn) {
                return UsnReplayLoopOutcome::Failed("corrupt_usn_buffer");
            }
            if rec.usn >= target_end_usn {
                continue;
            }
            if stop.load(Ordering::Acquire) {
                return UsnReplayLoopOutcome::Stopped;
            }
            replayed_records = replayed_records.saturating_add(1);
            let Ok(target_count) = process_record(rec) else {
                return UsnReplayLoopOutcome::Failed("process_usn_record_failed");
            };
            if target_count >= max_targets {
                return UsnReplayLoopOutcome::Failed("replay_queue_overflow");
            }
        }
        // A read can include journal entries newer than the captured NextUsn.
        start_usn = next_usn.min(target_end_usn);
    }

    if stop.load(Ordering::Acquire) {
        return UsnReplayLoopOutcome::Stopped;
    }
    if std::time::Instant::now() >= deadline {
        return UsnReplayLoopOutcome::Failed("replay_timeout");
    }
    UsnReplayLoopOutcome::Replayed {
        end_usn: target_end_usn as u64,
        replayed_records,
    }
}

pub(crate) fn load_building_state(conn: &Connection) -> Result<Option<InitialBuildState>> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM info WHERE key=?1", [BUILDING_KEY], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(raw.and_then(|s| serde_json::from_str::<InitialBuildState>(&s).ok()))
}

pub(crate) fn save_building_state(conn: &Connection, state: &InitialBuildState) -> Result<()> {
    let payload = serde_json::to_string(state)?;
    conn.execute(
        "INSERT INTO info(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![BUILDING_KEY, payload],
    )?;
    Ok(())
}

pub(crate) fn mark_startup_loss(conn: &Connection, scope: &Scope) -> Result<()> {
    if load_building_state(conn)?.is_some() {
        return Ok(());
    }
    // Retain only the exact cursors published for this snapshot. Recovery
    // validates their volume identity and journal bounds before replay.
    // The live subscription can still hold its uncommitted startup fence.
    let checkpoints = load_saved_checkpoints(conn, scope)?;
    let (drives, untracked) = partition_roots_by_drive(&scope.roots);
    let volumes = drives
        .keys()
        .map(|&drive| {
            let cp = checkpoints.get(&drive);
            (
                drive,
                VolumeBuildRecord {
                    drive,
                    identity: cp.map(|c| c.identity.clone()),
                    baseline_usn: None,
                    engine: "startup_recovery".into(),
                    completed: cp.is_some(),
                    committed_usn: cp.map(|c| c.next_usn),
                },
            )
        })
        .collect();
    save_building_state(
        conn,
        &InitialBuildState {
            scope: scope.clone(),
            volumes,
            untracked_completed: untracked.is_empty(),
        },
    )
}

pub(crate) fn clear_building_state(conn: &Connection) -> Result<()> {
    conn.execute("DELETE FROM info WHERE key=?1", [BUILDING_KEY])?;
    Ok(())
}

/// Loads persisted per-volume checkpoints from `watch_win_usn_v2`, falling back to
/// legacy single-volume `watch_win_usn_v1` so upgrades from v0.11.0 do not force a
/// full rescan.
pub(crate) fn load_saved_checkpoints(
    conn: &Connection,
    scope: &Scope,
) -> Result<BTreeMap<u8, VolumeCheckpoint>> {
    let raw_v2: Option<String> = conn
        .query_row("SELECT value FROM info WHERE key=?1", [KEY], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some(raw) = raw_v2 {
        if let Some(saved) = serde_json::from_str::<MultiVolumeCheckpoint>(&raw).ok()
            && &saved.scope == scope
        {
            return Ok(saved.volumes);
        }
        return Ok(BTreeMap::new());
    }
    let raw_v1: Option<String> = conn
        .query_row("SELECT value FROM info WHERE key=?1", [LEGACY_KEY], |row| {
            row.get(0)
        })
        .optional()?;
    if let Some((identity, saved_scope, usn)) = raw_v1
        .as_deref()
        .and_then(|raw| serde_json::from_str::<(VolumeIdentity, Scope, u64)>(raw).ok())
        && &saved_scope == scope
        && usn > 0
    {
        let mut volumes = BTreeMap::new();
        volumes.insert(
            identity.drive,
            VolumeCheckpoint {
                identity,
                next_usn: usn,
            },
        );
        return Ok(volumes);
    }
    Ok(BTreeMap::new())
}

pub(crate) fn save_volume_checkpoints(
    conn: &Connection,
    scope: &Scope,
    volumes: &BTreeMap<u8, VolumeCheckpoint>,
) -> Result<()> {
    if volumes.is_empty() {
        return invalidate_checkpoints(conn);
    }
    let payload = serde_json::to_string(&MultiVolumeCheckpoint {
        scope: scope.clone(),
        volumes: volumes.clone(),
    })?;
    conn.execute(
        "INSERT INTO info(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
        params![KEY, payload],
    )?;
    conn.execute("DELETE FROM info WHERE key=?1", [LEGACY_KEY])?;
    Ok(())
}

pub(crate) fn invalidate_checkpoints(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM info WHERE key IN (?1, ?2)",
        params![KEY, LEGACY_KEY],
    )?;
    Ok(())
}

pub(crate) fn install_checkpoint_invalidation(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS watch_win_usn_insert AFTER INSERT ON info
         WHEN NEW.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key='watch_win_usn_v1';
         END;
         CREATE TRIGGER IF NOT EXISTS watch_win_usn_update AFTER UPDATE ON info
         WHEN OLD.key IN('scan','scope') OR NEW.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key='watch_win_usn_v1';
         END;
         CREATE TRIGGER IF NOT EXISTS watch_win_usn_delete AFTER DELETE ON info
         WHEN OLD.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key='watch_win_usn_v1';
         END;
         CREATE TRIGGER IF NOT EXISTS watch_win_usn_v2_insert AFTER INSERT ON info
         WHEN NEW.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key IN('watch_win_usn_v1','watch_win_usn_v2');
         END;
         CREATE TRIGGER IF NOT EXISTS watch_win_usn_v2_update AFTER UPDATE ON info
         WHEN OLD.key IN('scan','scope') OR NEW.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key IN('watch_win_usn_v1','watch_win_usn_v2');
         END;
         CREATE TRIGGER IF NOT EXISTS watch_win_usn_v2_delete AFTER DELETE ON info
         WHEN OLD.key IN('scan','scope') BEGIN
           DELETE FROM info WHERE key IN('watch_win_usn_v1','watch_win_usn_v2');
         END;",
    )?;
    Ok(())
}

#[cfg(windows)]
mod native {
    use super::{
        LiveJournalBounds, ParsedUsnRecord, PdfHelperIdentity, UsnFileId, UsnReplayLoopOutcome,
        VolumeCheckpoint, VolumeIdentity, install_checkpoint_invalidation, invalidate_checkpoints,
        is_nonfatal_open_file_by_id_error, load_saved_checkpoints, notify_action_subtree,
        parse_notify_buffer, partition_roots_by_drive, replay_usn_range_with,
        save_volume_checkpoints, strip_windows_verbatim_prefix, to_extended_windows_str,
    };
    use crate::watch::engine::{
        QUEUE_CAPACITY, REPLAY_LIMIT, Sink, merge_target, path_starts_with, rebase_path,
    };
    use crate::{
        Result, Scope,
        index::{Coverage, resident_content_availability},
        platform,
    };
    use anyhow::Context;
    use rusqlite::{Connection, params};
    use std::{
        collections::{BTreeMap, HashMap},
        ffi::{OsString, c_void},
        fs, io,
        mem::{size_of, zeroed},
        os::windows::{ffi::OsStringExt, fs::MetadataExt},
        path::{Path, PathBuf},
        ptr::{null, null_mut},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        thread::{self, JoinHandle},
        time::Instant,
    };

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = std::ptr::without_provenance_mut(usize::MAX);

    const FILE_LIST_DIRECTORY: u32 = 0x0000_0001;
    const FILE_READ_ATTRIBUTES: u32 = 0x0000_0080;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const FILE_SHARE_DELETE: u32 = 0x0000_0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OPEN_NO_RECALL: u32 = 0x0010_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;

    const FILE_NOTIFY_CHANGE_FILE_NAME: u32 = 0x0000_0001;
    const FILE_NOTIFY_CHANGE_DIR_NAME: u32 = 0x0000_0002;
    const FILE_NOTIFY_CHANGE_ATTRIBUTES: u32 = 0x0000_0004;
    const FILE_NOTIFY_CHANGE_SIZE: u32 = 0x0000_0008;
    const FILE_NOTIFY_CHANGE_LAST_WRITE: u32 = 0x0000_0010;
    const FILE_NOTIFY_CHANGE_SECURITY: u32 = 0x0000_0100;

    const WAIT_OBJECT_0: u32 = 0x0000_0000;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const DRIVE_FIXED: u32 = 3;
    const VOLUME_NAME_DOS: u32 = 0;

    const FILE_ATTRIBUTE_TAG_INFO_CLASS: i32 = 9;
    const FILE_ID_INFO_CLASS: i32 = 18;
    const FILE_ID_TYPE_64: u32 = 0;
    const FILE_ID_TYPE_128: u32 = 2;

    const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
    const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;
    const FSCTL_READ_UNPRIVILEGED_USN_JOURNAL: u32 = 0x0009_03AB;

    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_PATH_NOT_FOUND: u32 = 3;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_INVALID_HANDLE: u32 = 6;
    const ERROR_NOT_SUPPORTED: u32 = 50;
    const ERROR_NETWORK_ACCESS_DENIED: u32 = 65;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_INVALID_NAME: u32 = 123;
    const ERROR_DIRECTORY: u32 = 267;
    const ERROR_DELETE_PENDING: u32 = 303;
    const ERROR_OPERATION_ABORTED: u32 = 995;
    const ERROR_IO_PENDING: u32 = 997;
    const ERROR_NOTIFY_ENUM_DIR: u32 = 1022;
    const ERROR_INVALID_FUNCTION: u32 = 1;

    const WATCH_BUFFER_BYTES: usize = 64 * 1024;
    const USN_BUFFER_BYTES: usize = 64 * 1024;
    const MAX_ID_CACHE_ENTRIES: usize = 16_384;

    #[repr(C)]
    #[allow(dead_code)] // Fields beyond `h_event` are required by the Win32 OVERLAPPED ABI layout.
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: Handle,
    }

    #[repr(C)]
    struct FileIdInfo {
        volume_serial_number: u64,
        file_id: [u8; 16],
    }

    #[repr(C)]
    struct FileAttributeTagInfo {
        file_attributes: u32,
        reparse_tag: u32,
    }

    #[repr(C)]
    #[allow(dead_code)] // Unused fields belong to the Win32 USN_JOURNAL_DATA_V0 ABI struct.
    struct UsnJournalDataV0 {
        usn_journal_id: u64,
        first_usn: i64,
        next_usn: i64,
        lowest_valid_usn: i64,
        max_usn: i64,
        maximum_size: u64,
        allocation_delta: u64,
    }

    #[repr(C)]
    #[allow(dead_code)] // Passed by pointer to DeviceIoControl.
    struct ReadUsnJournalDataV0 {
        start_usn: i64,
        reason_mask: u32,
        return_only_on_close: u32,
        timeout: u64,
        bytes_to_wait_for: u64,
        usn_journal_id: u64,
    }

    #[repr(C)]
    #[allow(dead_code)] // Union variants are selected via `FileIdDescriptor.kind` in OpenFileById.
    union FileIdUnion {
        file_id: i64,
        extended: [u8; 16],
    }

    #[repr(C)]
    #[allow(dead_code)] // Passed by pointer to OpenFileById.
    struct FileIdDescriptor {
        dw_size: u32,
        kind: u32,
        id: FileIdUnion,
    }

    use crate::platform::windows::{CloseHandle, CreateFileW, DeviceIoControl};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateEventW(
            lp_event_attributes: *const c_void,
            b_manual_reset: i32,
            b_initial_state: i32,
            lp_name: *const u16,
        ) -> Handle;
        fn SetEvent(h_event: Handle) -> i32;
        fn ResetEvent(h_event: Handle) -> i32;
        fn WaitForMultipleObjects(
            n_count: u32,
            lp_handles: *const Handle,
            b_wait_all: i32,
            dw_milliseconds: u32,
        ) -> u32;
        fn CancelIoEx(h_file: Handle, lp_overlapped: *mut Overlapped) -> i32;
        fn GetOverlappedResult(
            h_file: Handle,
            lp_overlapped: *mut Overlapped,
            lp_number_of_bytes_transferred: *mut u32,
            b_wait: i32,
        ) -> i32;
        fn ReadDirectoryChangesW(
            h_directory: Handle,
            lp_buffer: *mut c_void,
            n_buffer_length: u32,
            b_watch_subtree: i32,
            dw_notify_filter: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut Overlapped,
            lp_completion_routine: *const c_void,
        ) -> i32;
        fn OpenFileById(
            h_volume_hint: Handle,
            lp_file_id: *const FileIdDescriptor,
            dw_desired_access: u32,
            dw_share_mode: u32,
            lp_security_attributes: *const c_void,
            dw_flags_and_attributes: u32,
        ) -> Handle;
        fn GetFinalPathNameByHandleW(
            h_file: Handle,
            lpsz_file_path: *mut u16,
            cch_file_path: u32,
            dw_flags: u32,
        ) -> u32;
        fn GetFileInformationByHandleEx(
            h_file: Handle,
            file_information_class: i32,
            lp_file_information: *mut c_void,
            dw_buffer_size: u32,
        ) -> i32;
        fn GetDriveTypeW(lp_root_path_name: *const u16) -> u32;
        fn GetVolumeInformationW(
            lp_root_path_name: *const u16,
            lp_volume_name_buffer: *mut u16,
            n_volume_name_size: u32,
            lp_volume_serial_number: *mut u32,
            lp_maximum_component_length: *mut u32,
            lp_file_system_flags: *mut u32,
            lp_file_system_name_buffer: *mut u16,
            n_file_system_name_size: u32,
        ) -> i32;
        fn GetLastError() -> u32;
    }

    struct OwnedHandle(Handle);

    // SAFETY: Win32 kernel HANDLEs (events, directories, volume handles) may be
    // moved or shared across threads; `Drop` runs once after worker join.
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        fn wrap(raw: Handle) -> std::result::Result<Self, io::Error> {
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self(raw))
            }
        }

        fn raw(&self) -> Handle {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn wide_null(raw: &str) -> Vec<u16> {
        let mut wide: Vec<u16> = raw.encode_utf16().collect();
        wide.push(0);
        wide
    }

    fn extended_wide_null(path: &Path) -> Vec<u16> {
        let extended = to_extended_windows_str(&path.to_string_lossy());
        wide_null(&extended)
    }

    pub(in crate::watch) struct Stream {
        stop: Arc<AtomicBool>,
        stop_event: Arc<OwnedHandle>,
        threads: Vec<JoinHandle<()>>,
    }

    impl Stream {
        pub(in crate::watch) fn start(roots: &[PathBuf], sink: &Arc<Sink>) -> Result<Self> {
            let stop = Arc::new(AtomicBool::new(false));
            let stop_event = Arc::new(
                OwnedHandle::wrap(unsafe { CreateEventW(null(), 1, 0, null()) })
                    .context("create Windows watcher stop event")?,
            );
            let mut prepared = Vec::with_capacity(roots.len());
            for root in roots {
                let wide = extended_wide_null(root);
                let dir = OwnedHandle::wrap(unsafe {
                    CreateFileW(
                        wide.as_ptr(),
                        FILE_LIST_DIRECTORY,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        null(),
                        OPEN_EXISTING,
                        FILE_FLAG_BACKUP_SEMANTICS
                            | FILE_FLAG_OVERLAPPED
                            | FILE_FLAG_OPEN_NO_RECALL,
                        null_mut(),
                    )
                })
                .with_context(|| format!("open Windows watch directory {}", root.display()))?;
                let io_event = OwnedHandle::wrap(unsafe { CreateEventW(null(), 1, 0, null()) })
                    .context("create overlapped watch event")?;
                prepared.push((root.clone(), dir, io_event));
            }
            let seq = Arc::new(AtomicU64::new(1));
            let mut threads = Vec::with_capacity(prepared.len());
            let mut ready_receivers = Vec::with_capacity(prepared.len());
            for (root, dir, io_event) in prepared {
                let sink = sink.clone();
                let stop = stop.clone();
                let stop_event = stop_event.clone();
                let seq = seq.clone();
                let (ready_tx, ready_rx) =
                    std::sync::mpsc::sync_channel::<std::result::Result<(), u32>>(1);
                let root_for_err = root.clone();
                let handle = thread::Builder::new()
                    .name("lumen-win-watch".into())
                    .spawn(move || {
                        watch_root(
                            root,
                            dir,
                            io_event,
                            stop_event,
                            stop,
                            sink,
                            seq,
                            Some(ready_tx),
                        )
                    })
                    .context("spawn Windows directory watcher thread")?;
                threads.push(handle);
                ready_receivers.push((root_for_err, ready_rx));
            }
            let stream = Self {
                stop,
                stop_event,
                threads,
            };
            // Readiness barrier: wait until every root has queued its first
            // ReadDirectoryChangesW overlapped request in the kernel before
            // returning so baseline USN capture never misses post-subscribe mutations.
            for (root, rx) in ready_receivers {
                match rx.recv_timeout(std::time::Duration::from_secs(5)) {
                    Ok(Ok(())) => {}
                    Ok(Err(err)) => {
                        drop(stream);
                        anyhow::bail!(
                            "arm ReadDirectoryChangesW for {} failed (win32 error {err})",
                            root.display()
                        );
                    }
                    Err(err) => {
                        drop(stream);
                        anyhow::bail!(
                            "timed out waiting for ReadDirectoryChangesW readiness barrier on {}: {err}",
                            root.display()
                        );
                    }
                }
            }
            Ok(stream)
        }
    }

    impl Drop for Stream {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            unsafe {
                let _ = SetEvent(self.stop_event.raw());
            }
            for handle in self.threads.drain(..) {
                let _ = handle.join();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn watch_root(
        root: PathBuf,
        dir: OwnedHandle,
        io_event: OwnedHandle,
        stop_event: Arc<OwnedHandle>,
        stop: Arc<AtomicBool>,
        sink: Arc<Sink>,
        seq: Arc<AtomicU64>,
        mut ready_tx: Option<std::sync::mpsc::SyncSender<std::result::Result<(), u32>>>,
    ) {
        let filter = FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_SIZE
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SECURITY;
        let mut aligned = vec![0_u32; WATCH_BUFFER_BYTES / 4];
        let handles = [io_event.raw(), stop_event.raw()];

        while !stop.load(Ordering::Acquire) {
            unsafe {
                ResetEvent(io_event.raw());
            }
            let mut overlapped: Overlapped = unsafe { zeroed() };
            overlapped.h_event = io_event.raw();
            let queued = unsafe {
                ReadDirectoryChangesW(
                    dir.raw(),
                    aligned.as_mut_ptr().cast::<c_void>(),
                    (aligned.len() * 4) as u32,
                    1,
                    filter,
                    null_mut(),
                    &raw mut overlapped,
                    null(),
                )
            };
            if queued == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    if let Some(tx) = ready_tx.take() {
                        let _ = tx.send(Err(err));
                    }
                    handle_watch_error(err, &root, &sink, &seq);
                    if is_fatal_root_error(err) {
                        break;
                    }
                    continue;
                }
            }
            if let Some(tx) = ready_tx.take() {
                let _ = tx.send(Ok(()));
            }

            let wait = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
            if wait == WAIT_OBJECT_0 {
                let mut bytes_returned = 0_u32;
                let ok = unsafe {
                    GetOverlappedResult(dir.raw(), &raw mut overlapped, &mut bytes_returned, 1)
                };
                if ok == 0 {
                    let err = unsafe { GetLastError() };
                    if err == ERROR_OPERATION_ABORTED {
                        break;
                    }
                    handle_watch_error(err, &root, &sink, &seq);
                    if is_fatal_root_error(err) {
                        break;
                    }
                    continue;
                }
                if bytes_returned == 0 {
                    sink.lost();
                    continue;
                }
                let raw_bytes = unsafe {
                    std::slice::from_raw_parts(
                        aligned.as_ptr().cast::<u8>(),
                        bytes_returned as usize,
                    )
                };
                if parse_notify_buffer(raw_bytes, |action, name_utf16| {
                    let path = if name_utf16.is_empty() {
                        root.clone()
                    } else {
                        root.join(OsString::from_wide(name_utf16))
                    };
                    let id = seq.fetch_add(1, Ordering::Relaxed);
                    let subtree = notify_action_subtree(action);
                    sink.native_change(&path, id, subtree, false, false);
                })
                .is_err()
                {
                    sink.lost();
                }
            } else {
                // Cancel in-flight overlapped I/O and wait for kernel completion
                // before `overlapped` and `aligned` leave this stack frame.
                let mut discarded = 0_u32;
                unsafe {
                    CancelIoEx(dir.raw(), &raw mut overlapped);
                    let _ = GetOverlappedResult(dir.raw(), &raw mut overlapped, &mut discarded, 1);
                }
                if wait != WAIT_OBJECT_0 + 1 {
                    sink.lost();
                }
                break;
            }
        }
    }

    fn is_fatal_root_error(err: u32) -> bool {
        matches!(
            err,
            ERROR_ACCESS_DENIED
                | ERROR_DELETE_PENDING
                | ERROR_INVALID_HANDLE
                | ERROR_FILE_NOT_FOUND
                | ERROR_PATH_NOT_FOUND
                | ERROR_OPERATION_ABORTED
        )
    }

    fn handle_watch_error(err: u32, root: &Path, sink: &Sink, seq: &AtomicU64) {
        if matches!(err, ERROR_NOTIFY_ENUM_DIR | ERROR_INSUFFICIENT_BUFFER) {
            sink.lost();
        } else if matches!(
            err,
            ERROR_ACCESS_DENIED
                | ERROR_DELETE_PENDING
                | ERROR_INVALID_HANDLE
                | ERROR_FILE_NOT_FOUND
                | ERROR_PATH_NOT_FOUND
        ) {
            let id = seq.fetch_add(1, Ordering::Relaxed);
            sink.native_change(root, id, true, true, true);
        } else if err != ERROR_OPERATION_ABORTED {
            sink.lost();
        }
    }

    fn is_cloud_filter_tag(tag: u32) -> bool {
        (tag & 0xFFFF_0FFF) == 0x9000_001A || tag == 0x8000_0021
    }

    fn is_disallowed_reparse_handle(handle: Handle) -> bool {
        let mut info: FileAttributeTagInfo = unsafe { zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FILE_ATTRIBUTE_TAG_INFO_CLASS,
                (&raw mut info).cast::<c_void>(),
                size_of::<FileAttributeTagInfo>() as u32,
            )
        };
        if ok == 0 {
            return true;
        }
        platform::is_windows_reparse_point(info.file_attributes)
            && !is_cloud_filter_tag(info.reparse_tag)
    }

    fn query_file_id_by_handle(handle: Handle) -> Option<(u64, [u8; 16])> {
        let mut info: FileIdInfo = unsafe { zeroed() };
        let ok = unsafe {
            GetFileInformationByHandleEx(
                handle,
                FILE_ID_INFO_CLASS,
                (&raw mut info).cast::<c_void>(),
                size_of::<FileIdInfo>() as u32,
            )
        };
        (ok != 0).then_some((info.volume_serial_number, info.file_id))
    }

    fn open_metadata_handle(path: &Path) -> io::Result<OwnedHandle> {
        let wide = extended_wide_null(path);
        OwnedHandle::wrap(unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS
                    | FILE_FLAG_OPEN_REPARSE_POINT
                    | FILE_FLAG_OPEN_NO_RECALL,
                null_mut(),
            )
        })
    }

    /// Opens a volume handle that supports `FSCTL_QUERY_USN_JOURNAL` and
    /// `FSCTL_READ_UNPRIVILEGED_USN_JOURNAL` for standard non-admin users.
    ///
    /// On Windows 10/11, opening the mounted root directory (`C:\`) with
    /// `FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_NO_RECALL` succeeds without
    /// elevation, whereas `\\.\C:` opens the raw device object and rejects
    /// `FSCTL_QUERY_USN_JOURNAL` with `ERROR_INVALID_FUNCTION` for non-admin users.
    fn open_volume_handle(drive: u8) -> Option<(OwnedHandle, UsnJournalDataV0)> {
        let root_dir = format!(r"{}:\", drive as char);
        let root_wide = wide_null(&root_dir);
        for access in [FILE_READ_ATTRIBUTES | SYNCHRONIZE, FILE_READ_ATTRIBUTES, 0] {
            if let Ok(handle) = OwnedHandle::wrap(unsafe {
                CreateFileW(
                    root_wide.as_ptr(),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_NO_RECALL,
                    null_mut(),
                )
            }) && let Some(data) = query_usn_journal(handle.raw())
            {
                return Some((handle, data));
            }
        }
        let volume = format!(r"\\.\{}:", drive as char);
        let wide = wide_null(&volume);
        for access in [FILE_READ_ATTRIBUTES | SYNCHRONIZE, 0] {
            if let Ok(handle) = OwnedHandle::wrap(unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    null(),
                    OPEN_EXISTING,
                    0,
                    null_mut(),
                )
            }) && let Some(data) = query_usn_journal(handle.raw())
            {
                return Some((handle, data));
            }
        }
        None
    }

    fn query_usn_journal(volume: Handle) -> Option<UsnJournalDataV0> {
        let mut data: UsnJournalDataV0 = unsafe { zeroed() };
        let mut bytes = 0_u32;
        let ok = unsafe {
            DeviceIoControl(
                volume,
                FSCTL_QUERY_USN_JOURNAL,
                null(),
                0,
                (&raw mut data).cast::<c_void>(),
                size_of::<UsnJournalDataV0>() as u32,
                &mut bytes,
                null_mut(),
            )
        };
        (ok != 0).then_some(data)
    }

    fn verify_ntfs_fixed_drive(drive: u8) -> Option<u32> {
        let root = format!(r"{}:\", drive as char);
        let wide = wide_null(&root);
        if unsafe { GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED {
            return None;
        }
        let mut serial = 0_u32;
        let mut fs_name = [0_u16; 32];
        let ok = unsafe {
            GetVolumeInformationW(
                wide.as_ptr(),
                null_mut(),
                0,
                &mut serial,
                null_mut(),
                null_mut(),
                fs_name.as_mut_ptr(),
                fs_name.len() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        let end = fs_name
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(fs_name.len());
        let name = String::from_utf16_lossy(&fs_name[..end]);
        name.eq_ignore_ascii_case("NTFS").then_some(serial)
    }

    #[cfg(test)]
    pub(super) fn supports_usn_volume(drive: u8) -> bool {
        verify_ntfs_fixed_drive(drive).is_some() && open_volume_handle(drive).is_some()
    }

    fn pdf_helper_identity(coverage: &Coverage) -> Option<Option<PdfHelperIdentity>> {
        match &coverage.scope.pdf_helper {
            Some(path) => {
                let meta = fs::metadata(path).ok()?;
                let handle = open_metadata_handle(path).ok()?;
                if is_disallowed_reparse_handle(handle.raw()) {
                    return None;
                }
                let (vol, fid) = query_file_id_by_handle(handle.raw())?;
                Some(Some((vol, fid, meta.file_size(), meta.last_write_time())))
            }
            None => Some(None),
        }
    }

    #[derive(Clone)]
    pub(crate) struct VolumeJournal {
        pub(crate) identity: VolumeIdentity,
        pub(crate) roots: Vec<PathBuf>,
    }

    impl VolumeJournal {
        fn open_drive(
            drive: u8,
            drive_roots: &[PathBuf],
            pdf_helper: Option<PdfHelperIdentity>,
        ) -> (Option<Self>, Vec<PathBuf>) {
            let Some(volume_serial) = verify_ntfs_fixed_drive(drive) else {
                return (None, drive_roots.to_vec());
            };
            let Some((volume, usn_data)) = open_volume_handle(drive) else {
                return (None, drive_roots.to_vec());
            };
            let expected_vol = query_file_id_by_handle(volume.raw()).map(|(v, _)| v);
            let mut root_ids = Vec::with_capacity(drive_roots.len());
            let mut valid_roots = Vec::with_capacity(drive_roots.len());
            let mut untracked = Vec::new();
            let mut observed_vol = expected_vol;
            for root in drive_roots {
                let valid = (|| -> Option<(u64, [u8; 16])> {
                    let meta = fs::symlink_metadata(root).ok()?;
                    if !meta.is_dir()
                        || meta.file_type().is_symlink()
                        || platform::availability(root, &meta) == "placeholder"
                    {
                        return None;
                    }
                    let handle = open_metadata_handle(root).ok()?;
                    if is_disallowed_reparse_handle(handle.raw()) {
                        return None;
                    }
                    let (vol, fid) = query_file_id_by_handle(handle.raw())?;
                    if observed_vol.is_some_and(|expected| expected != vol) {
                        return None;
                    }
                    observed_vol.get_or_insert(vol);
                    Some((vol, fid))
                })();
                if let Some((vol, fid)) = valid {
                    root_ids.push((root.clone(), vol, fid));
                    valid_roots.push(root.clone());
                } else {
                    untracked.push(root.clone());
                }
            }
            if valid_roots.is_empty() {
                return (None, untracked);
            }
            let journal = Self {
                identity: VolumeIdentity {
                    drive,
                    volume_serial,
                    journal_id: usn_data.usn_journal_id,
                    roots: root_ids,
                    pdf_helper,
                },
                roots: valid_roots,
            };
            (Some(journal), untracked)
        }

        pub(crate) fn query_live_bounds(&self) -> Option<LiveJournalBounds> {
            let (_, info) = open_volume_handle(self.identity.drive)?;
            Some(LiveJournalBounds {
                journal_id: info.usn_journal_id,
                first_usn: info.first_usn,
                lowest_valid_usn: info.lowest_valid_usn,
                next_usn: info.next_usn,
            })
        }

        pub(crate) fn current_checkpoint(&self) -> Option<VolumeCheckpoint> {
            let info = self.query_live_bounds()?;
            (info.journal_id == self.identity.journal_id && info.next_usn > 0).then(|| {
                VolumeCheckpoint {
                    identity: self.identity.clone(),
                    next_usn: info.next_usn as u64,
                }
            })
        }

        pub(crate) fn unchanged(&self, coverage: &Coverage) -> bool {
            let Some(pdf_helper) = pdf_helper_identity(coverage) else {
                return false;
            };
            let (current, untracked) =
                Self::open_drive(self.identity.drive, &self.roots, pdf_helper);
            untracked.is_empty() && current.is_some_and(|journal| journal.identity == self.identity)
        }

        pub(crate) fn replay_into_targets(
            &self,
            saved_usn: u64,
            coverage: &Coverage,
            stop: &AtomicBool,
        ) -> VolumeReplayOutcome {
            let Some((volume, info)) = open_volume_handle(self.identity.drive) else {
                return VolumeReplayOutcome::Failed("open_volume_failed");
            };
            let Some(hint_root) = self.roots.first() else {
                return VolumeReplayOutcome::Failed("missing_volume_root");
            };
            let Ok(hint_handle) = open_metadata_handle(hint_root) else {
                return VolumeReplayOutcome::Failed("open_hint_root_failed");
            };
            let live = LiveJournalBounds {
                journal_id: info.usn_journal_id,
                first_usn: info.first_usn,
                lowest_valid_usn: info.lowest_valid_usn,
                next_usn: info.next_usn,
            };
            let deadline = Instant::now() + REPLAY_LIMIT;
            let mut buf = vec![0_u64; USN_BUFFER_BYTES / 8];
            let mut file_cache: HashMap<UsnFileId, CachedUsnPath> = HashMap::new();
            let mut parent_cache: HashMap<UsnFileId, CachedUsnPath> = HashMap::new();
            let mut targets = BTreeMap::new();

            let loop_outcome = replay_usn_range_with(
                saved_usn,
                live,
                self.identity.journal_id,
                QUEUE_CAPACITY,
                deadline,
                stop,
                |start_usn| {
                    let input = ReadUsnJournalDataV0 {
                        start_usn,
                        reason_mask: 0xFFFF_FFFF,
                        return_only_on_close: 0,
                        timeout: 0,
                        bytes_to_wait_for: 0,
                        usn_journal_id: self.identity.journal_id,
                    };
                    let bytes = read_usn_chunk(volume.raw(), &input, &mut buf)? as usize;
                    if bytes > std::mem::size_of_val(buf.as_slice()) {
                        return None;
                    }
                    let slice =
                        unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), bytes) };
                    Some(slice.to_vec())
                },
                |rec| {
                    if !process_usn_record(
                        hint_handle.raw(),
                        &self.roots,
                        coverage,
                        &rec,
                        &mut file_cache,
                        &mut parent_cache,
                        &mut targets,
                    ) {
                        return Err(());
                    }
                    Ok(targets.len())
                },
            );

            match loop_outcome {
                UsnReplayLoopOutcome::Replayed {
                    end_usn,
                    replayed_records,
                } => {
                    // Re-validate journal identity & bounds after replay to ensure the
                    // journal was not reset or truncated mid-replay.
                    let Some(after) = query_usn_journal(volume.raw()) else {
                        return VolumeReplayOutcome::Failed("post_replay_query_failed");
                    };
                    let min_valid = after.first_usn.max(after.lowest_valid_usn);
                    if after.usn_journal_id != self.identity.journal_id
                        || after.first_usn < 0
                        || after.lowest_valid_usn < 0
                        || after.next_usn <= 0
                        || saved_usn < min_valid as u64
                        || end_usn > after.next_usn as u64
                    {
                        return VolumeReplayOutcome::Failed("post_replay_bounds_invalid");
                    }
                    VolumeReplayOutcome::Replayed {
                        targets,
                        end_usn,
                        replayed_records,
                    }
                }
                UsnReplayLoopOutcome::Failed(reason) => VolumeReplayOutcome::Failed(reason),
                UsnReplayLoopOutcome::Stopped => VolumeReplayOutcome::Stopped,
            }
        }
    }

    pub(crate) enum VolumeReplayOutcome {
        Replayed {
            targets: BTreeMap<PathBuf, bool>,
            end_usn: u64,
            replayed_records: u64,
        },
        Failed(&'static str),
        Stopped,
    }

    pub(crate) struct Journal {
        pub(crate) volumes: BTreeMap<u8, VolumeJournal>,
        pub(crate) untracked_roots: Vec<PathBuf>,
    }

    impl Journal {
        pub(crate) fn open(coverage: &Coverage, roots: &[PathBuf]) -> Option<Self> {
            if roots.is_empty() {
                return None;
            }
            let pdf_helper = pdf_helper_identity(coverage)?;
            let (by_drive, mut untracked_roots) = partition_roots_by_drive(roots);
            let mut volumes = BTreeMap::new();
            for (drive, drive_roots) in by_drive {
                let (vol, failed_roots) =
                    VolumeJournal::open_drive(drive, &drive_roots, pdf_helper);
                if let Some(vol) = vol {
                    volumes.insert(drive, vol);
                }
                untracked_roots.extend(failed_roots);
            }
            (!volumes.is_empty()).then_some(Self {
                volumes,
                untracked_roots,
            })
        }

        pub(crate) fn current_checkpoints(&self) -> BTreeMap<u8, VolumeCheckpoint> {
            let mut checkpoints = BTreeMap::new();
            for (&drive, vol) in &self.volumes {
                if let Some(cp) = vol.current_checkpoint() {
                    checkpoints.insert(drive, cp);
                }
            }
            checkpoints
        }

        pub(crate) fn load_checkpoints(
            conn: &Connection,
            scope: &Scope,
        ) -> Result<BTreeMap<u8, VolumeCheckpoint>> {
            load_saved_checkpoints(conn, scope)
        }

        pub(crate) fn save_checkpoints(
            conn: &Connection,
            scope: &Scope,
            checkpoints: &BTreeMap<u8, VolumeCheckpoint>,
        ) -> Result<()> {
            save_volume_checkpoints(conn, scope, checkpoints)
        }
    }

    #[derive(Clone)]
    enum CachedUsnPath {
        Missing,
        Outside,
        Ancestor(PathBuf),
        Inside(PathBuf),
    }

    fn classify_usn_path(path: PathBuf, vol_roots: &[PathBuf]) -> CachedUsnPath {
        if vol_roots.iter().any(|root| path_starts_with(&path, root)) {
            CachedUsnPath::Inside(path)
        } else if vol_roots.iter().any(|root| path_starts_with(root, &path)) {
            CachedUsnPath::Ancestor(path)
        } else {
            CachedUsnPath::Outside
        }
    }

    fn record_inside_target(
        vol_roots: &[PathBuf],
        coverage: &Coverage,
        path: &Path,
        subtree: bool,
        targets: &mut BTreeMap<PathBuf, bool>,
    ) {
        if !vol_roots.iter().any(|root| path_starts_with(path, root)) {
            return;
        }
        let matched_scan_root = coverage
            .scope
            .roots
            .iter()
            .find(|root| path_starts_with(path, root));
        let Some(root) = matched_scan_root else {
            return;
        };
        let effective = if path.starts_with(root) {
            path.to_path_buf()
        } else {
            rebase_path(path, root)
        };
        if coverage.allows(&effective) {
            merge_target(targets, effective, subtree);
        }
    }

    fn read_usn_chunk(
        volume: Handle,
        input: &ReadUsnJournalDataV0,
        buf: &mut [u64],
    ) -> Option<u32> {
        let mut bytes = 0_u32;
        for ioctl in [FSCTL_READ_UNPRIVILEGED_USN_JOURNAL, FSCTL_READ_USN_JOURNAL] {
            let ok = unsafe {
                DeviceIoControl(
                    volume,
                    ioctl,
                    (input as *const ReadUsnJournalDataV0).cast::<c_void>(),
                    size_of::<ReadUsnJournalDataV0>() as u32,
                    buf.as_mut_ptr().cast::<c_void>(),
                    std::mem::size_of_val(buf) as u32,
                    &mut bytes,
                    null_mut(),
                )
            };
            if ok != 0 {
                return Some(bytes);
            }
            let err = unsafe { GetLastError() };
            if ioctl == FSCTL_READ_UNPRIVILEGED_USN_JOURNAL
                && matches!(
                    err,
                    ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED | ERROR_ACCESS_DENIED
                )
            {
                continue;
            }
            return None;
        }
        None
    }

    fn emit_from_parent(
        hint: Handle,
        vol_roots: &[PathBuf],
        coverage: &Coverage,
        rec: &ParsedUsnRecord,
        parent_cache: &mut HashMap<UsnFileId, CachedUsnPath>,
        targets: &mut BTreeMap<PathBuf, bool>,
    ) -> bool {
        match resolve_id_cached(hint, rec.parent_id, vol_roots, parent_cache) {
            Ok(CachedUsnPath::Inside(parent)) => {
                if rec.name_utf16.is_empty() {
                    record_inside_target(vol_roots, coverage, &parent, true, targets);
                } else {
                    let target = parent.join(OsString::from_wide(&rec.name_utf16));
                    record_inside_target(vol_roots, coverage, &target, rec.is_subtree(), targets);
                }
                true
            }
            Ok(CachedUsnPath::Ancestor(parent)) => {
                if rec.name_utf16.is_empty() {
                    // Unprivileged USN records omit filenames; a sibling deletion in a
                    // parent directory (e.g. %TEMP% or C:\Users) must not force a scan
                    // of our watched subtree. If a watched root itself was deleted or
                    // swapped, `vol.unchanged(coverage)` catches the identity change.
                    true
                } else {
                    let target = parent.join(OsString::from_wide(&rec.name_utf16));
                    if vol_roots.iter().any(|root| path_starts_with(&target, root)) {
                        record_inside_target(
                            vol_roots,
                            coverage,
                            &target,
                            rec.is_subtree(),
                            targets,
                        );
                        true
                    } else {
                        !(rec.is_subtree()
                            && vol_roots.iter().any(|root| path_starts_with(root, &target)))
                    }
                }
            }
            Ok(CachedUsnPath::Outside | CachedUsnPath::Missing) => true,
            Err(()) => false,
        }
    }

    fn process_usn_record(
        hint: Handle,
        vol_roots: &[PathBuf],
        coverage: &Coverage,
        rec: &ParsedUsnRecord,
        file_cache: &mut HashMap<UsnFileId, CachedUsnPath>,
        parent_cache: &mut HashMap<UsnFileId, CachedUsnPath>,
        targets: &mut BTreeMap<PathBuf, bool>,
    ) -> bool {
        if rec.is_removal_or_old_name() {
            return emit_from_parent(hint, vol_roots, coverage, rec, parent_cache, targets);
        }
        match resolve_id_cached(hint, rec.file_id, vol_roots, file_cache) {
            Ok(CachedUsnPath::Inside(path)) => {
                record_inside_target(vol_roots, coverage, &path, rec.is_subtree(), targets);
                true
            }
            Ok(CachedUsnPath::Ancestor(_)) => !rec.is_subtree(),
            Ok(CachedUsnPath::Outside) => true,
            Ok(CachedUsnPath::Missing) => {
                emit_from_parent(hint, vol_roots, coverage, rec, parent_cache, targets)
            }
            Err(()) => false,
        }
    }

    fn resolve_id_cached(
        hint: Handle,
        id: UsnFileId,
        vol_roots: &[PathBuf],
        cache: &mut HashMap<UsnFileId, CachedUsnPath>,
    ) -> std::result::Result<CachedUsnPath, ()> {
        if let Some(cached) = cache.get(&id) {
            return Ok(cached.clone());
        }
        let resolved = match resolve_id_via_handle(hint, id)? {
            Some(path) => classify_usn_path(path, vol_roots),
            None => CachedUsnPath::Missing,
        };
        if cache.len() >= MAX_ID_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(id, resolved.clone());
        Ok(resolved)
    }

    fn resolve_id_via_handle(
        hint: Handle,
        id: UsnFileId,
    ) -> std::result::Result<Option<PathBuf>, ()> {
        let desc = match id {
            UsnFileId::V2(raw) => FileIdDescriptor {
                dw_size: size_of::<FileIdDescriptor>() as u32,
                kind: FILE_ID_TYPE_64,
                id: FileIdUnion {
                    file_id: raw as i64,
                },
            },
            UsnFileId::V3(raw) => FileIdDescriptor {
                dw_size: size_of::<FileIdDescriptor>() as u32,
                kind: FILE_ID_TYPE_128,
                id: FileIdUnion { extended: raw },
            },
        };
        let raw_handle = unsafe {
            OpenFileById(
                hint,
                &raw const desc,
                FILE_READ_ATTRIBUTES,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                FILE_FLAG_BACKUP_SEMANTICS
                    | FILE_FLAG_OPEN_REPARSE_POINT
                    | FILE_FLAG_OPEN_NO_RECALL,
            )
        };
        if raw_handle.is_null() || raw_handle == INVALID_HANDLE_VALUE {
            let err = unsafe { GetLastError() };
            return if is_nonfatal_open_file_by_id_error(err) {
                Ok(None)
            } else {
                Err(())
            };
        }
        let handle = OwnedHandle(raw_handle);
        match final_path(handle.raw()) {
            Ok(path) => Ok(Some(path)),
            Err(err) => {
                if err
                    .raw_os_error()
                    .is_some_and(|code| is_nonfatal_open_file_by_id_error(code as u32))
                {
                    Ok(None)
                } else {
                    Err(())
                }
            }
        }
    }

    fn final_path(handle: Handle) -> io::Result<PathBuf> {
        let mut buf = vec![0_u16; 512];
        loop {
            let len = unsafe {
                GetFinalPathNameByHandleW(
                    handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    VOLUME_NAME_DOS,
                )
            };
            if len == 0 {
                return Err(io::Error::last_os_error());
            }
            let len = len as usize;
            if len < buf.len() {
                let raw = String::from_utf16_lossy(&buf[..len]);
                return Ok(PathBuf::from(strip_windows_verbatim_prefix(&raw)));
            }
            buf.resize(len + 1, 0);
        }
    }

    pub(in crate::watch) fn invalidate(conn: &Connection) -> Result<()> {
        invalidate_checkpoints(conn)
    }

    pub(in crate::watch) fn install_invalidation(conn: &Connection) -> Result<()> {
        install_checkpoint_invalidation(conn)
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum AccessCheck {
        Accessible,
        PermissionDenied,
        Transient,
        Changed,
    }

    fn classify_io_error(error: &io::Error) -> AccessCheck {
        if matches!(
            error.raw_os_error().map(|c| c as u32),
            Some(ERROR_ACCESS_DENIED | ERROR_NETWORK_ACCESS_DENIED)
        ) || error.kind() == io::ErrorKind::PermissionDenied
        {
            AccessCheck::PermissionDenied
        } else if matches!(
            error.raw_os_error().map(|c| c as u32),
            Some(
                ERROR_FILE_NOT_FOUND
                    | ERROR_PATH_NOT_FOUND
                    | ERROR_DIRECTORY
                    | ERROR_INVALID_NAME
                    | ERROR_DELETE_PENDING
            )
        ) || error.kind() == io::ErrorKind::NotFound
        {
            AccessCheck::Changed
        } else {
            // Treat sharing violations, locks, busy/not-ready, and File Provider
            // hiccups as transient so they never wipe indexed subtrees to unverified.
            AccessCheck::Transient
        }
    }

    fn check_directory(path: &Path, allow_one_level_symlink: bool) -> AccessCheck {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) => return classify_io_error(&error),
        };
        if meta.file_type().is_symlink() {
            if allow_one_level_symlink
                && crate::index::resolve_one_level_symlink(path)
                    .is_some_and(|resolved| resolved.metadata.is_dir())
            {
                return match fs::read_dir(path) {
                    Ok(mut entries) => match entries.next() {
                        Some(Err(err)) => classify_io_error(&err),
                        _ => AccessCheck::Accessible,
                    },
                    Err(err) => classify_io_error(&err),
                };
            }
            return AccessCheck::Changed;
        }
        if !meta.is_dir() || platform::availability(path, &meta) == "placeholder" {
            return AccessCheck::Changed;
        }
        if let Ok(handle) = open_metadata_handle(path)
            && is_disallowed_reparse_handle(handle.raw())
        {
            return AccessCheck::Changed;
        }
        match fs::read_dir(path) {
            Ok(mut entries) => match entries.next() {
                Some(Err(err)) => classify_io_error(&err),
                _ => AccessCheck::Accessible,
            },
            Err(err) => classify_io_error(&err),
        }
    }

    fn check_resident_document(path: &Path) -> AccessCheck {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => return classify_io_error(&error),
        };
        if !metadata.is_file()
            || !resident_content_availability(platform::availability(path, &metadata), true)
        {
            return AccessCheck::Changed;
        }
        match crate::index::check_document_access(path, &metadata) {
            Ok(true) => AccessCheck::Accessible,
            Ok(false) => AccessCheck::Changed,
            Err(error) => classify_io_error(&error),
        }
    }

    fn verify_access_scoped(
        conn: &mut Connection,
        roots: Option<&[PathBuf]>,
        invalidate_all_on_block: bool,
    ) -> Result<bool> {
        let mut blocked = Vec::new();
        let mut opened_previously_blocked = false;
        let mut needs_reconcile = false;
        for path in roots.into_iter().flatten() {
            match check_directory(path, false) {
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
            let mut candidates: Vec<(String, bool, bool)> = Vec::new();
            if let Some(vol_roots) = roots {
                let mut dir_stmt = conn.prepare_cached(
                    "SELECT path, availability='unverified' FROM item
                     WHERE kind='directory' AND availability<>'placeholder'
                       AND (path=?1 OR (path>=?2 AND path<?3))",
                )?;
                let mut doc_stmt = conn.prepare_cached(
                    "SELECT item.path, item.availability='unverified' FROM document JOIN item USING(id)
                     WHERE item.path=?1 OR (item.path>=?2 AND item.path<?3)",
                )?;
                for root in vol_roots {
                    let Some(root_str) = root.to_str() else {
                        continue;
                    };
                    for (lo, hi) in crate::child_prefix_bounds(root_str) {
                        let mut rows = dir_stmt.query(params![root_str, &lo, &hi])?;
                        while let Some(row) = rows.next()? {
                            candidates.push((row.get(0)?, true, row.get(1)?));
                        }
                        let mut doc_rows = doc_stmt.query(params![root_str, &lo, &hi])?;
                        while let Some(row) = doc_rows.next()? {
                            candidates.push((row.get(0)?, false, row.get(1)?));
                        }
                    }
                }
            } else {
                let mut statement = conn.prepare(
                    "SELECT item.path, 0, item.availability='unverified' FROM document JOIN item USING(id)
                     WHERE item.availability<>'unverified'",
                )?;
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    candidates.push((row.get(0)?, row.get(1)?, row.get(2)?));
                }
            }
            for (name, directory, previously_blocked) in candidates {
                let path = Path::new(&name);
                let status = if directory {
                    check_directory(path, true)
                } else {
                    check_resident_document(path)
                };
                match status {
                    AccessCheck::Accessible => {
                        opened_previously_blocked |= previously_blocked;
                    }
                    AccessCheck::PermissionDenied => {
                        if !previously_blocked {
                            blocked.push(name);
                        }
                    }
                    AccessCheck::Transient => {}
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
        let mut covered: Option<PathBuf> = None;
        let tx = conn.transaction()?;
        for path in &blocked {
            if covered
                .as_deref()
                .is_some_and(|parent| path_starts_with(Path::new(path), parent))
            {
                continue;
            }
            tx.execute(
                "UPDATE item SET availability='unverified' WHERE availability <> 'unverified' AND path=?1",
                [path],
            )?;
            for (start, end) in crate::child_prefix_bounds(path) {
                tx.execute(
                    "UPDATE item SET availability='unverified'
                     WHERE availability <> 'unverified' AND path>=?1 AND path<?2",
                    params![start, end],
                )?;
            }
            covered = Some(PathBuf::from(path));
        }
        if invalidate_all_on_block {
            invalidate(&tx)?;
        }
        tx.commit()?;
        Ok(false)
    }

    pub(in crate::watch) fn verify_access(
        conn: &mut Connection,
        roots: Option<&[PathBuf]>,
    ) -> Result<bool> {
        verify_access_scoped(conn, roots, true)
    }

    /// Per-volume access check used during isolated USN replay: verifies only
    /// indexed directories and documents under `vol_roots` and does not wipe
    /// checkpoints for other healthy volumes when a path is blocked.
    pub(crate) fn verify_access_for_roots(
        conn: &mut Connection,
        vol_roots: &[PathBuf],
    ) -> Result<bool> {
        verify_access_scoped(conn, Some(vol_roots), false)
    }
}

#[cfg(windows)]
pub(super) use native::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn push_notify_record(buf: &mut Vec<u8>, next_offset: u32, action: u32, name: &str) {
        let wide: Vec<u16> = name.encode_utf16().collect();
        let name_bytes = (wide.len() * 2) as u32;
        buf.extend_from_slice(&next_offset.to_le_bytes());
        buf.extend_from_slice(&action.to_le_bytes());
        buf.extend_from_slice(&name_bytes.to_le_bytes());
        for unit in wide {
            buf.extend_from_slice(&unit.to_le_bytes());
        }
    }

    #[test]
    fn parse_notify_buffer_handles_single_chained_and_utf16_entries() {
        let mut buf = Vec::new();
        let first_name = "hello.txt";
        let first_len = 12 + first_name.encode_utf16().count() * 2;
        let first_stride = (first_len + 3) & !3;
        push_notify_record(&mut buf, first_stride as u32, FILE_ACTION_ADDED, first_name);
        buf.resize(first_stride, 0);

        let second_name = r"dir\中文🚀.md";
        let second_len = 12 + second_name.encode_utf16().count() * 2;
        let second_stride = (second_len + 3) & !3;
        push_notify_record(
            &mut buf,
            second_stride as u32,
            FILE_ACTION_MODIFIED,
            second_name,
        );
        buf.resize(first_stride + second_stride, 0);

        push_notify_record(&mut buf, 0, FILE_ACTION_RENAMED_NEW_NAME, "renamed.bin");

        let mut parsed = Vec::new();
        parse_notify_buffer(&buf, |action, name| {
            parsed.push((
                action,
                notify_action_subtree(action),
                String::from_utf16_lossy(name),
            ));
        })
        .unwrap();

        assert_eq!(
            parsed,
            vec![
                (FILE_ACTION_ADDED, true, "hello.txt".to_owned()),
                (FILE_ACTION_MODIFIED, false, r"dir\中文🚀.md".to_owned()),
                (FILE_ACTION_RENAMED_NEW_NAME, true, "renamed.bin".to_owned()),
            ]
        );
        assert!(notify_action_subtree(FILE_ACTION_REMOVED));
        assert!(notify_action_subtree(FILE_ACTION_RENAMED_OLD_NAME));
    }

    #[test]
    fn parse_notify_buffer_rejects_truncated_and_malformed_records() {
        assert!(parse_notify_buffer(&[], |_, _| {}).is_ok());
        // Too short for header
        assert!(parse_notify_buffer(&[0_u8; 8], |_, _| {}).is_err());
        // Odd FileNameLength
        let mut bad_odd = Vec::new();
        bad_odd.extend_from_slice(&0_u32.to_le_bytes());
        bad_odd.extend_from_slice(&FILE_ACTION_ADDED.to_le_bytes());
        bad_odd.extend_from_slice(&3_u32.to_le_bytes());
        bad_odd.extend_from_slice(&[0_u8; 4]);
        assert!(parse_notify_buffer(&bad_odd, |_, _| {}).is_err());
        // Self-loop NextEntryOffset < 12
        let mut bad_loop = Vec::new();
        push_notify_record(&mut bad_loop, 4, FILE_ACTION_ADDED, "a");
        assert!(parse_notify_buffer(&bad_loop, |_, _| {}).is_err());
        // NextEntryOffset out of bounds
        let mut bad_oob = Vec::new();
        push_notify_record(&mut bad_oob, 128, FILE_ACTION_ADDED, "a");
        assert!(parse_notify_buffer(&bad_oob, |_, _| {}).is_err());
    }

    #[test]
    fn parse_usn_buffer_handles_v2_and_v3_records() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&9001_i64.to_le_bytes());

        // V2 record with UTF-16 filename
        let name_v2: Vec<u16> = "notes.md".encode_utf16().collect();
        let name_v2_bytes = name_v2.len() * 2;
        let v2_len = (60 + name_v2_bytes + 7) & !7;
        let v2_start = buf.len();
        buf.resize(v2_start + v2_len, 0);
        buf[v2_start..v2_start + 4].copy_from_slice(&(v2_len as u32).to_le_bytes());
        buf[v2_start + 4..v2_start + 6].copy_from_slice(&2_u16.to_le_bytes());
        buf[v2_start + 8..v2_start + 16].copy_from_slice(&0x1122_3344_5566_7788_u64.to_le_bytes());
        buf[v2_start + 16..v2_start + 24].copy_from_slice(&0x0001_0000_0000_0005_u64.to_le_bytes());
        buf[v2_start + 24..v2_start + 32].copy_from_slice(&4096_i64.to_le_bytes());
        buf[v2_start + 40..v2_start + 44].copy_from_slice(&USN_REASON_FILE_DELETE.to_le_bytes());
        buf[v2_start + 52..v2_start + 56].copy_from_slice(&0x20_u32.to_le_bytes());
        buf[v2_start + 56..v2_start + 58].copy_from_slice(&(name_v2_bytes as u16).to_le_bytes());
        buf[v2_start + 58..v2_start + 60].copy_from_slice(&60_u16.to_le_bytes());
        for (i, u) in name_v2.iter().enumerate() {
            buf[v2_start + 60 + i * 2..v2_start + 62 + i * 2].copy_from_slice(&u.to_le_bytes());
        }

        // V3 record with empty filename (unprivileged USN output)
        let v3_len = 80usize;
        let v3_start = buf.len();
        buf.resize(v3_start + v3_len, 0);
        buf[v3_start..v3_start + 4].copy_from_slice(&(v3_len as u32).to_le_bytes());
        buf[v3_start + 4..v3_start + 6].copy_from_slice(&3_u16.to_le_bytes());
        buf[v3_start + 8..v3_start + 24].copy_from_slice(&[7_u8; 16]);
        buf[v3_start + 24..v3_start + 40].copy_from_slice(&[9_u8; 16]);
        buf[v3_start + 40..v3_start + 48].copy_from_slice(&8192_i64.to_le_bytes());
        buf[v3_start + 56..v3_start + 60].copy_from_slice(&USN_REASON_FILE_CREATE.to_le_bytes());
        buf[v3_start + 68..v3_start + 72].copy_from_slice(&FILE_ATTRIBUTE_DIRECTORY.to_le_bytes());
        buf[v3_start + 72..v3_start + 74].copy_from_slice(&0_u16.to_le_bytes());
        buf[v3_start + 74..v3_start + 76].copy_from_slice(&76_u16.to_le_bytes());

        let mut records = Vec::new();
        let next = parse_usn_buffer(&buf, |r| records.push(r)).unwrap();
        assert_eq!(next, 9001);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].file_id, UsnFileId::V2(0x1122_3344_5566_7788));
        assert!(records[0].is_removal_or_old_name());
        assert_eq!(String::from_utf16_lossy(&records[0].name_utf16), "notes.md");
        assert_eq!(records[1].file_id, UsnFileId::V3([7_u8; 16]));
        assert_eq!(records[1].parent_id, UsnFileId::V3([9_u8; 16]));
        assert!(records[1].is_subtree());
        assert!(records[1].name_utf16.is_empty());
    }

    #[test]
    fn windows_verbatim_and_extended_path_helpers_preserve_dos_and_unc() {
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\C:\Users\Alice\docs"),
            r"C:\Users\Alice\docs"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"\\?\UNC\fileserver\share\dir"),
            r"\\fileserver\share\dir"
        );
        assert_eq!(
            strip_windows_verbatim_prefix(r"D:\plain\path"),
            r"D:\plain\path"
        );
        assert_eq!(
            to_extended_windows_str(r"C:/Users/Alice"),
            r"\\?\C:\Users\Alice"
        );
        assert_eq!(
            to_extended_windows_str(r"\\fileserver\share\dir"),
            r"\\?\UNC\fileserver\share\dir"
        );
    }

    #[test]
    fn partition_roots_by_drive_groups_multiple_drives_and_isolates_unc_or_relative() {
        let roots = vec![
            PathBuf::from(r"C:\Users\Alice\Docs"),
            PathBuf::from(r"c:\Users\Alice\Desktop"),
            PathBuf::from(r"\\?\D:\Projects"),
            PathBuf::from(r"\\nas\shared\archive"),
            PathBuf::from("relative/path"),
        ];
        let (by_drive, untracked) = partition_roots_by_drive(&roots);
        assert_eq!(by_drive.len(), 2);
        assert_eq!(
            by_drive.get(&b'C').unwrap(),
            &vec![
                PathBuf::from(r"C:\Users\Alice\Docs"),
                PathBuf::from(r"c:\Users\Alice\Desktop"),
            ]
        );
        assert_eq!(
            by_drive.get(&b'D').unwrap(),
            &vec![PathBuf::from(r"\\?\D:\Projects")]
        );
        assert_eq!(
            untracked,
            vec![
                PathBuf::from(r"\\nas\shared\archive"),
                PathBuf::from("relative/path"),
            ]
        );
    }

    #[test]
    fn open_file_by_id_error_classification_skips_access_denied_and_sharing_violation() {
        assert!(is_nonfatal_open_file_by_id_error(WIN_ERR_FILE_NOT_FOUND));
        assert!(is_nonfatal_open_file_by_id_error(WIN_ERR_PATH_NOT_FOUND));
        assert!(is_nonfatal_open_file_by_id_error(WIN_ERR_ACCESS_DENIED));
        assert!(is_nonfatal_open_file_by_id_error(WIN_ERR_SHARING_VIOLATION));
        assert!(is_nonfatal_open_file_by_id_error(WIN_ERR_INVALID_PARAMETER));
        assert!(is_nonfatal_open_file_by_id_error(WIN_ERR_DELETE_PENDING));
        // Disk corruption or unexpected hardware errors must still fail the volume replay.
        assert!(!is_nonfatal_open_file_by_id_error(1392));
    }

    #[test]
    fn multi_volume_checkpoint_roundtrip_legacy_v1_migration_and_trigger_invalidation() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute(
            "CREATE TABLE info(key TEXT PRIMARY KEY, value TEXT NOT NULL)",
            [],
        )
        .unwrap();
        install_checkpoint_invalidation(&conn).unwrap();

        let scope = Scope {
            roots: vec![PathBuf::from(r"C:\Work"), PathBuf::from(r"D:\Data")],
            ..Scope::default()
        };
        let id_c = VolumeIdentity {
            drive: b'C',
            volume_serial: 0x1111_2222,
            journal_id: 100,
            roots: vec![(PathBuf::from(r"C:\Work"), 1, [1; 16])],
            pdf_helper: None,
        };
        let id_d = VolumeIdentity {
            drive: b'D',
            volume_serial: 0x3333_4444,
            journal_id: 200,
            roots: vec![(PathBuf::from(r"D:\Data"), 2, [2; 16])],
            pdf_helper: None,
        };

        // 1. Legacy v0.11.0 `watch_win_usn_v1` loads cleanly without forcing a rescan.
        let v1_payload = serde_json::to_string(&(&id_c, &scope, 50_000_u64)).unwrap();
        conn.execute(
            "INSERT INTO info(key,value) VALUES(?1,?2)",
            params![LEGACY_KEY, v1_payload],
        )
        .unwrap();
        let migrated = load_saved_checkpoints(&conn, &scope).unwrap();
        assert_eq!(migrated.len(), 1);
        assert_eq!(migrated.get(&b'C').unwrap().next_usn, 50_000);

        // 2. Saving v2 checkpoints persists both drives and removes legacy v1.
        let mut both = BTreeMap::new();
        both.insert(
            b'C',
            VolumeCheckpoint {
                identity: id_c.clone(),
                next_usn: 51_000,
            },
        );
        both.insert(
            b'D',
            VolumeCheckpoint {
                identity: id_d.clone(),
                next_usn: 82_000,
            },
        );
        save_volume_checkpoints(&conn, &scope, &both).unwrap();
        let loaded = load_saved_checkpoints(&conn, &scope).unwrap();
        assert_eq!(loaded, both);
        let v1_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM info WHERE key=?1)",
                [LEGACY_KEY],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !v1_exists,
            "legacy v1 key should be cleaned up after v2 write"
        );

        // 3. Updating `info.scan` invalidates `watch_win_usn_v2` via trigger.
        conn.execute("INSERT INTO info(key,value) VALUES('scan','1')", [])
            .unwrap();
        assert!(load_saved_checkpoints(&conn, &scope).unwrap().is_empty());

        // 4. Updating `info.scope` also invalidates `watch_win_usn_v2` via trigger.
        save_volume_checkpoints(&conn, &scope, &both).unwrap();
        assert_eq!(load_saved_checkpoints(&conn, &scope).unwrap().len(), 2);
        conn.execute("INSERT INTO info(key,value) VALUES('scope','{}')", [])
            .unwrap();
        assert!(load_saved_checkpoints(&conn, &scope).unwrap().is_empty());
    }

    #[test]
    fn plan_volume_recoveries_isolates_single_volume_wrap_or_journal_id_change() {
        let id_c = VolumeIdentity {
            drive: b'C',
            volume_serial: 0xAAAA,
            journal_id: 1000,
            roots: vec![(PathBuf::from(r"C:\Work"), 1, [1; 16])],
            pdf_helper: None,
        };
        let id_d = VolumeIdentity {
            drive: b'D',
            volume_serial: 0xBBBB,
            journal_id: 2000,
            roots: vec![(PathBuf::from(r"D:\Media"), 2, [2; 16])],
            pdf_helper: None,
        };
        let mut saved = BTreeMap::new();
        saved.insert(
            b'C',
            VolumeCheckpoint {
                identity: id_c.clone(),
                next_usn: 500,
            },
        );
        saved.insert(
            b'D',
            VolumeCheckpoint {
                identity: id_d.clone(),
                next_usn: 800,
            },
        );

        // Both volumes healthy -> both replay from USN.
        let plan_both = plan_volume_recoveries(
            &[
                (
                    id_c.clone(),
                    Some(LiveJournalBounds {
                        journal_id: 1000,
                        first_usn: 100,
                        lowest_valid_usn: 100,
                        next_usn: 600,
                    }),
                ),
                (
                    id_d.clone(),
                    Some(LiveJournalBounds {
                        journal_id: 2000,
                        first_usn: 200,
                        lowest_valid_usn: 200,
                        next_usn: 900,
                    }),
                ),
            ],
            &saved,
        );
        assert_eq!(
            plan_both,
            vec![
                VolumeRecoveryPlan::Replay {
                    drive: b'C',
                    saved_usn: 500,
                },
                VolumeRecoveryPlan::Replay {
                    drive: b'D',
                    saved_usn: 800,
                },
            ]
        );

        // D: journal wrapped (`lowest_valid_usn = 850 > saved 800`) -> C: STILL replays, ONLY D: reconciles.
        let plan_d_wrapped = plan_volume_recoveries(
            &[
                (
                    id_c.clone(),
                    Some(LiveJournalBounds {
                        journal_id: 1000,
                        first_usn: 100,
                        lowest_valid_usn: 100,
                        next_usn: 650,
                    }),
                ),
                (
                    id_d.clone(),
                    Some(LiveJournalBounds {
                        journal_id: 2000,
                        first_usn: 200,
                        lowest_valid_usn: 850,
                        next_usn: 1200,
                    }),
                ),
            ],
            &saved,
        );
        assert_eq!(
            plan_d_wrapped,
            vec![
                VolumeRecoveryPlan::Replay {
                    drive: b'C',
                    saved_usn: 500,
                },
                VolumeRecoveryPlan::Reconcile {
                    drive: b'D',
                    fence_usn: Some(1200),
                    reason: "journal_truncated_lowest_valid_usn",
                },
            ]
        );

        // D: journal_id recreated (`2001 != 2000`) -> C: STILL replays, ONLY D: reconciles.
        let mut id_d_recreated = id_d.clone();
        id_d_recreated.journal_id = 2001;
        let plan_d_recreated = plan_volume_recoveries(
            &[
                (
                    id_c.clone(),
                    Some(LiveJournalBounds {
                        journal_id: 1000,
                        first_usn: 100,
                        lowest_valid_usn: 100,
                        next_usn: 700,
                    }),
                ),
                (
                    id_d_recreated,
                    Some(LiveJournalBounds {
                        journal_id: 2001,
                        first_usn: 0,
                        lowest_valid_usn: 0,
                        next_usn: 128,
                    }),
                ),
            ],
            &saved,
        );
        assert_eq!(
            plan_d_recreated,
            vec![
                VolumeRecoveryPlan::Replay {
                    drive: b'C',
                    saved_usn: 500,
                },
                VolumeRecoveryPlan::Reconcile {
                    drive: b'D',
                    fence_usn: Some(128),
                    reason: "journal_id_changed",
                },
            ]
        );
    }

    #[cfg(windows)]
    fn join_watch_with_nudge(
        handle: std::thread::JoinHandle<crate::Result<()>>,
        nudge_path: &std::path::Path,
    ) -> crate::Result<()> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let _ = std::fs::write(nudge_path, "nudge");
        let mut renudged = false;
        while !handle.is_finished() {
            let now = std::time::Instant::now();
            assert!(
                now < deadline,
                "watcher thread did not exit within 10s after receiver drop"
            );
            if !renudged
                && deadline.saturating_duration_since(now) <= std::time::Duration::from_secs(8)
            {
                let _ = std::fs::write(nudge_path, "nudge2");
                renudged = true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        handle.join().unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn windows_live_watch_detects_create_modify_rename_delete_and_stops_cleanly() {
        use crate::{Scope, WatchEvent};
        use rusqlite::OptionalExtension;
        use std::{
            fs,
            path::PathBuf,
            sync::mpsc,
            time::{Duration, Instant, SystemTime, UNIX_EPOCH},
        };

        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let base = std::env::temp_dir().join(format!(
            "lumen-win-live-watch-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(base.clone());
        let db = base.join("watch.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };

        let (tx, rx) = mpsc::channel();
        let db_bg = db.clone();
        let handle = std::thread::spawn(move || {
            crate::watch_with_launch_progress(&db_bg, &scope, None, false, move |event| {
                tx.send(event)
                    .map_err(|_| anyhow::anyhow!("watch test receiver dropped"))
            })
        });

        let ready = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(ready, WatchEvent::Ready);

        fn wait_until(
            db: &std::path::Path,
            rx: &mpsc::Receiver<WatchEvent>,
            check: impl Fn(&rusqlite::Connection) -> bool,
        ) {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let conn = crate::open_read(db).unwrap();
                if check(&conn) {
                    return;
                }
                let rem = deadline.saturating_duration_since(Instant::now());
                assert!(!rem.is_zero(), "timed out waiting for WatchEvent::Updated");
                let ev = rx.recv_timeout(rem).unwrap();
                assert_eq!(ev, WatchEvent::Updated);
            }
        }

        let alpha = root.join("alpha_watch_item.txt");
        {
            use std::io::Write;
            let mut file = fs::File::create(&alpha).unwrap();
            file.write_all(b"first watch body marker").unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
                .unwrap();
        }
        wait_until(&db, &rx, |conn| {
            crate::search(conn, "alpha_watch_item", crate::Mode::Name, 10, None)
                .unwrap()
                .len()
                == 1
        });

        {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .write(true)
                .truncate(true)
                .open(&alpha)
                .unwrap();
            file.write_all(b"second watch body marker updated").unwrap();
            file.set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_100))
                .unwrap();
        }
        wait_until(&db, &rx, |conn| {
            let mtime: Option<i64> = conn
                .query_row(
                    "SELECT mtime FROM item WHERE display='alpha_watch_item.txt'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .unwrap();
            mtime == Some(1_700_000_100)
        });

        let beta = root.join("beta_watch_item.txt");
        fs::rename(&alpha, &beta).unwrap();
        wait_until(&db, &rx, |conn| {
            crate::search(conn, "alpha_watch_item", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
                && crate::search(conn, "beta_watch_item", crate::Mode::Name, 10, None)
                    .unwrap()
                    .len()
                    == 1
        });

        fs::remove_file(&beta).unwrap();
        wait_until(&db, &rx, |conn| {
            crate::search(conn, "beta_watch_item", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        });

        drop(rx);
        let exit = join_watch_with_nudge(handle, &root.join("stop_nudge.txt"));
        assert!(exit.is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_saved_scope_restart_picks_up_offline_changes() {
        use crate::{Scope, WatchEvent};
        use std::{fs, path::PathBuf, sync::mpsc, time::Duration};

        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let base = std::env::temp_dir().join(format!(
            "lumen-win-offline-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        fs::create_dir_all(&root).unwrap();
        let _cleanup = Cleanup(base.clone());
        let initial = root.join("offline_removed.txt");
        fs::write(&initial, "gone").unwrap();

        let db = base.join("watch.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };

        let (tx, rx) = mpsc::channel();
        let db1 = db.clone();
        let h1 = std::thread::spawn(move || {
            crate::watch_with_launch_progress(&db1, &scope, None, false, move |event| {
                tx.send(event)
                    .map_err(|_| anyhow::anyhow!("watch test receiver dropped"))
            })
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            WatchEvent::Ready
        );
        drop(rx);
        let _ = join_watch_with_nudge(h1, &root.join("nudge1.txt"));

        fs::remove_file(&initial).unwrap();
        fs::write(root.join("offline_added.txt"), "added while stopped").unwrap();

        let (tx2, rx2) = mpsc::channel();
        let db2 = db.clone();
        let h2 = std::thread::spawn(move || {
            crate::watch_with_launch_progress(&db2, &Scope::default(), None, true, move |event| {
                tx2.send(event)
                    .map_err(|_| anyhow::anyhow!("watch test receiver dropped"))
            })
        });
        loop {
            let ev = rx2.recv_timeout(Duration::from_secs(10)).unwrap();
            if ev == WatchEvent::Ready {
                break;
            }
            assert_eq!(ev, WatchEvent::Cached);
        }
        drop(rx2);
        let _ = join_watch_with_nudge(h2, &root.join("nudge2.txt"));

        let reader = crate::open_read(&db).unwrap();
        assert_eq!(
            crate::search(&reader, "offline_added", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        assert!(
            crate::search(&reader, "offline_removed", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_usn_checkpoint_replays_offline_changes_without_full_rescan() {
        use crate::{ScanPhase, ScanProgressReporter, Scope, WatchEvent, WatchStop};
        use std::{
            fs,
            path::PathBuf,
            sync::{
                Arc,
                atomic::{AtomicU64, Ordering},
                mpsc,
            },
            time::Duration,
        };

        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let base = std::env::temp_dir().join(format!(
            "lumen-win-usn-replay-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        for d in 0..10 {
            let sub = root.join(format!("dir_{d:02}"));
            fs::create_dir_all(&sub).unwrap();
            for f in 0..20 {
                fs::write(sub.join(format!("seed_{d:02}_{f:02}.txt")), "seed").unwrap();
            }
        }
        fs::write(root.join("dir_00").join("rename_old.txt"), "r").unwrap();
        fs::write(root.join("dir_00").join("move_me.txt"), "m").unwrap();
        fs::write(root.join("dir_00").join("delete_me.txt"), "x").unwrap();
        let _cleanup = Cleanup(base.clone());
        let db = base.join("watch.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };

        // 1. Initial watch establishes index and persists per-volume USN checkpoint.
        let stop1 = Arc::new(WatchStop::new());
        let (tx1, rx1) = mpsc::channel();
        let db1 = db.clone();
        let stop1_bg = Arc::clone(&stop1);
        let h1 = std::thread::spawn(move || {
            crate::watch_with_control(&db1, &scope, None, false, Some(stop1_bg), move |ev| {
                let _ = tx1.send(ev);
                Ok(())
            })
        });
        assert_eq!(
            rx1.recv_timeout(Duration::from_secs(15)).unwrap(),
            WatchEvent::Ready
        );
        stop1.stop();
        h1.join().unwrap().unwrap();

        let drive = drive_letter_from_str(&root.to_string_lossy()).unwrap();
        let saved_before = {
            let conn = crate::open_read(&db).unwrap();
            let saved_scope = crate::saved_index_scope(&conn).unwrap().unwrap();
            load_saved_checkpoints(&conn, &saved_scope).unwrap()
        };
        let usn_before = saved_before
            .get(&drive)
            .expect("initial Windows watch must persist watch_win_usn_v2 checkpoint")
            .next_usn;
        assert!(usn_before > 0);

        // 2. Mutate offline: add, rename, move, delete.
        fs::write(root.join("dir_01").join("added_offline.txt"), "new").unwrap();
        fs::rename(
            root.join("dir_00").join("rename_old.txt"),
            root.join("dir_00").join("rename_new.txt"),
        )
        .unwrap();
        fs::rename(
            root.join("dir_00").join("move_me.txt"),
            root.join("dir_02").join("move_me.txt"),
        )
        .unwrap();
        fs::remove_file(root.join("dir_00").join("delete_me.txt")).unwrap();

        // 3. Restart watch with progress reporter and verify USN replay avoids full 210+ scan.
        let visited_on_done = Arc::new(AtomicU64::new(u64::MAX));
        let visited_cb = Arc::clone(&visited_on_done);
        let reporter = ScanProgressReporter::start(move |p| {
            if p.phase == ScanPhase::Done {
                visited_cb.store(p.entries, Ordering::Release);
            }
            Ok(())
        })
        .unwrap();

        let stop2 = Arc::new(WatchStop::new());
        let (tx2, rx2) = mpsc::channel();
        let db2 = db.clone();
        let stop2_bg = Arc::clone(&stop2);
        let h2 = std::thread::spawn(move || {
            crate::watch_with_control(
                &db2,
                &Scope::default(),
                Some(&reporter),
                true,
                Some(stop2_bg),
                move |ev| {
                    let _ = tx2.send(ev);
                    Ok(())
                },
            )
        });
        loop {
            let ev = rx2.recv_timeout(Duration::from_secs(15)).unwrap();
            if ev == WatchEvent::Ready {
                break;
            }
            assert_eq!(ev, WatchEvent::Cached);
        }
        stop2.stop();
        h2.join().unwrap().unwrap();

        let reader = crate::open_read(&db).unwrap();
        assert_eq!(
            crate::search(&reader, "added_offline.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        assert!(
            crate::search(&reader, "rename_old.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            crate::search(&reader, "rename_new.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        let moved = crate::search(&reader, "move_me.txt", crate::Mode::Name, 10, None).unwrap();
        assert_eq!(moved.len(), 1);
        assert!(moved[0].path.contains("dir_02"));
        assert!(
            crate::search(&reader, "delete_me.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );

        let visited = visited_on_done.load(Ordering::Acquire);
        assert!(
            visited < 120,
            "USN replay should scan only touched directories/files, not all 210+ entries (visited={visited})"
        );
        let saved_scope = crate::saved_index_scope(&reader).unwrap().unwrap();
        let saved_after = load_saved_checkpoints(&reader, &saved_scope).unwrap();
        assert!(
            saved_after.get(&drive).unwrap().next_usn > usn_before,
            "USN checkpoint should advance after replay"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_dual_drive_single_volume_failure_isolates_healthy_drive() {
        use crate::{ScanPhase, ScanProgressReporter, Scope, WatchEvent, WatchStop};
        use std::{
            fs,
            path::PathBuf,
            sync::{
                Arc,
                atomic::{AtomicU64, Ordering},
                mpsc,
            },
            time::Duration,
        };

        // Find a second writable fixed NTFS drive distinct from the temp drive (e.g. D:\).
        let temp_base = std::env::temp_dir();
        let primary_drive = drive_letter_from_str(&temp_base.to_string_lossy()).unwrap();
        let mut second_drive = None;
        for letter in b'C'..=b'Z' {
            if letter == primary_drive {
                continue;
            }
            if supports_usn_volume(letter) {
                let probe = PathBuf::from(format!(
                    r"{}:\lumen-dual-test-probe-{}",
                    letter as char,
                    std::process::id()
                ));
                if fs::create_dir(&probe).is_ok() {
                    let _ = fs::remove_dir(&probe);
                    second_drive = Some(letter);
                    break;
                }
            }
        }
        let Some(other_drive) = second_drive else {
            // Single-volume Windows environment (e.g., GitHub-hosted runner without writable D:\);
            // pure multi-volume isolation logic is still covered by `plan_volume_recoveries_*`.
            return;
        };

        struct Cleanup(Vec<PathBuf>);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for path in &self.0 {
                    let _ = fs::remove_dir_all(path);
                }
            }
        }

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base_a = temp_base.join(format!("lumen-dual-a-{}-{stamp}", std::process::id()));
        let root_a = base_a.join("root_a");
        let root_b = PathBuf::from(format!(
            r"{}:\lumen-dual-b-{}-{stamp}",
            other_drive as char,
            std::process::id()
        ));
        let _cleanup = Cleanup(vec![base_a.clone(), root_b.clone()]);

        for (root, prefix) in [(&root_a, "a"), (&root_b, "b")] {
            for d in 0..10 {
                let sub = root.join(format!("dir_{d:02}"));
                fs::create_dir_all(&sub).unwrap();
                for f in 0..25 {
                    fs::write(sub.join(format!("{prefix}_{d:02}_{f:02}.txt")), "seed").unwrap();
                }
            }
        }
        let db = base_a.join("dual.sqlite");
        let scope = Scope {
            roots: vec![root_a.clone(), root_b.clone()],
            ..Scope::default()
        };

        // 1. Initial dual-drive watch saves BOTH drives' USN checkpoints.
        let stop1 = Arc::new(WatchStop::new());
        let (tx1, rx1) = mpsc::channel();
        let db1 = db.clone();
        let stop1_bg = Arc::clone(&stop1);
        let h1 = std::thread::spawn(move || {
            crate::watch_with_control(&db1, &scope, None, false, Some(stop1_bg), move |ev| {
                let _ = tx1.send(ev);
                Ok(())
            })
        });
        assert_eq!(
            rx1.recv_timeout(Duration::from_secs(20)).unwrap(),
            WatchEvent::Ready
        );
        stop1.stop();
        h1.join().unwrap().unwrap();

        // 2. Corrupt ONLY `other_drive`'s saved `journal_id` to simulate a single-volume reset,
        //    leaving `primary_drive`'s USN checkpoint intact.
        {
            let (conn, _lease) = crate::open_write(&db, true).unwrap();
            let saved_scope = crate::saved_index_scope(&conn).unwrap().unwrap();
            let mut cps = load_saved_checkpoints(&conn, &saved_scope).unwrap();
            assert!(cps.contains_key(&primary_drive));
            assert!(cps.contains_key(&other_drive));
            cps.get_mut(&other_drive).unwrap().identity.journal_id ^= 0xDEAD_BEEF;
            save_volume_checkpoints(&conn, &saved_scope, &cps).unwrap();
        }

        // 3. Offline mutations on BOTH drives.
        fs::write(root_a.join("dir_01").join("a_offline_new.txt"), "new a").unwrap();
        fs::remove_file(root_a.join("dir_00").join("a_00_00.txt")).unwrap();
        fs::write(root_b.join("dir_01").join("b_offline_new.txt"), "new b").unwrap();
        fs::remove_file(root_b.join("dir_00").join("b_00_00.txt")).unwrap();

        // 4. Restart watch: primary_drive replays via USN (~27 entries), ONLY other_drive reconciles (~260 entries).
        let visited_on_done = Arc::new(AtomicU64::new(u64::MAX));
        let visited_cb = Arc::clone(&visited_on_done);
        let reporter = ScanProgressReporter::start(move |p| {
            if p.phase == ScanPhase::Done {
                visited_cb.store(p.entries, Ordering::Release);
            }
            Ok(())
        })
        .unwrap();

        let stop2 = Arc::new(WatchStop::new());
        let (tx2, rx2) = mpsc::channel();
        let db2 = db.clone();
        let stop2_bg = Arc::clone(&stop2);
        let h2 = std::thread::spawn(move || {
            crate::watch_with_control(
                &db2,
                &Scope::default(),
                Some(&reporter),
                true,
                Some(stop2_bg),
                move |ev| {
                    let _ = tx2.send(ev);
                    Ok(())
                },
            )
        });
        loop {
            let ev = rx2.recv_timeout(Duration::from_secs(20)).unwrap();
            if ev == WatchEvent::Ready {
                break;
            }
            assert_eq!(ev, WatchEvent::Cached);
        }
        stop2.stop();
        h2.join().unwrap().unwrap();

        let reader = crate::open_read(&db).unwrap();
        assert_eq!(
            crate::search(&reader, "a_offline_new.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        assert!(
            crate::search(&reader, "a_00_00.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            crate::search(&reader, "b_offline_new.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        assert!(
            crate::search(&reader, "b_00_00.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );

        let visited = visited_on_done.load(Ordering::Acquire);
        assert!(
            visited < 420,
            "corrupted second volume must not drag healthy first volume into full 520+ entry scan (visited={visited})"
        );
        let saved_scope = crate::saved_index_scope(&reader).unwrap().unwrap();
        let cps_after = load_saved_checkpoints(&reader, &saved_scope).unwrap();
        assert!(cps_after.contains_key(&primary_drive));
        assert!(cps_after.contains_key(&other_drive));
    }

    #[test]
    fn replay_usn_range_rejects_short_read_stall_truncation_overflow_and_timeout() {
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        let make_single_v2_chunk = |next_usn: i64, rec_usn: i64, name: &str| -> Vec<u8> {
            let mut buf = Vec::new();
            buf.extend_from_slice(&next_usn.to_le_bytes());
            let wide: Vec<u16> = name.encode_utf16().collect();
            let name_bytes = wide.len() * 2;
            let len = (60 + name_bytes + 7) & !7;
            let start = buf.len();
            buf.resize(start + len, 0);
            buf[start..start + 4].copy_from_slice(&(len as u32).to_le_bytes());
            buf[start + 4..start + 6].copy_from_slice(&2_u16.to_le_bytes());
            buf[start + 8..start + 16].copy_from_slice(&100_u64.to_le_bytes());
            buf[start + 16..start + 24].copy_from_slice(&5_u64.to_le_bytes());
            buf[start + 24..start + 32].copy_from_slice(&rec_usn.to_le_bytes());
            buf[start + 40..start + 44].copy_from_slice(&USN_REASON_FILE_CREATE.to_le_bytes());
            buf[start + 52..start + 56].copy_from_slice(&0x20_u32.to_le_bytes());
            buf[start + 56..start + 58].copy_from_slice(&(name_bytes as u16).to_le_bytes());
            buf[start + 58..start + 60].copy_from_slice(&60_u16.to_le_bytes());
            for (i, u) in wide.iter().enumerate() {
                buf[start + 60 + i * 2..start + 62 + i * 2].copy_from_slice(&u.to_le_bytes());
            }
            buf
        };

        let stop = AtomicBool::new(false);
        let live = LiveJournalBounds {
            journal_id: 777,
            first_usn: 50,
            lowest_valid_usn: 20,
            next_usn: 300,
        };
        let future = Instant::now() + Duration::from_secs(10);

        // 1. Journal truncated by `first_usn` (even though >= lowest_valid_usn).
        assert_eq!(
            replay_usn_range_with(
                40,
                live,
                777,
                100,
                future,
                &stop,
                |_| unreachable!(),
                |_| Ok(0),
            ),
            UsnReplayLoopOutcome::Failed("journal_truncated_first_usn")
        );

        // 2. Journal ID mismatch.
        assert_eq!(
            replay_usn_range_with(
                100,
                live,
                888,
                100,
                future,
                &stop,
                |_| unreachable!(),
                |_| Ok(0),
            ),
            UsnReplayLoopOutcome::Failed("journal_id_mismatch")
        );

        // 3. Short read (< 8 bytes) MUST fail, never claim success.
        assert_eq!(
            replay_usn_range_with(
                100,
                live,
                777,
                100,
                future,
                &stop,
                |_| Some(vec![1, 2, 3, 4]),
                |_| Ok(0),
            ),
            UsnReplayLoopOutcome::Failed("short_usn_read")
        );

        // 4. 8-byte empty chunk before reaching target_end_usn MUST fail (no progress).
        assert_eq!(
            replay_usn_range_with(
                100,
                live,
                777,
                100,
                future,
                &stop,
                |_| Some(150_i64.to_le_bytes().to_vec()),
                |_| Ok(0),
            ),
            UsnReplayLoopOutcome::Failed("usn_no_progress")
        );

        // 5. Stalled cursor (`next_usn <= start_usn`) MUST fail.
        assert_eq!(
            replay_usn_range_with(
                100,
                live,
                777,
                100,
                future,
                &stop,
                |_| Some(make_single_v2_chunk(100, 100, "stall.txt")),
                |_| Ok(1),
            ),
            UsnReplayLoopOutcome::Failed("usn_cursor_stalled")
        );

        // 6. Queue overflow MUST fail.
        assert_eq!(
            replay_usn_range_with(
                100,
                live,
                777,
                1,
                future,
                &stop,
                |_| Some(make_single_v2_chunk(200, 150, "overflow.txt")),
                |_| Ok(1),
            ),
            UsnReplayLoopOutcome::Failed("replay_queue_overflow")
        );

        // 7. Timeout MUST fail.
        assert_eq!(
            replay_usn_range_with(
                100,
                live,
                777,
                100,
                Instant::now() - Duration::from_secs(1),
                &stop,
                |_| unreachable!(),
                |_| Ok(0),
            ),
            UsnReplayLoopOutcome::Failed("replay_timeout")
        );

        // 8. Cooperative stop returns Stopped.
        let stopped = AtomicBool::new(true);
        assert_eq!(
            replay_usn_range_with(
                100,
                live,
                777,
                100,
                future,
                &stopped,
                |_| unreachable!(),
                |_| Ok(0),
            ),
            UsnReplayLoopOutcome::Stopped
        );

        // A busy volume may return records appended after the captured upper fence.
        // Leave them for the next replay, even when delivered in the same read.
        let mut mixed = make_single_v2_chunk(420, 200, "before.txt");
        mixed.extend_from_slice(&make_single_v2_chunk(420, 300, "later.txt")[8..]);
        let mut seen = Vec::new();
        let result = replay_usn_range_with(
            100,
            live,
            777,
            100,
            future,
            &stop,
            |_| Some(mixed.clone()),
            |record| {
                seen.push(record.usn);
                Ok(seen.len())
            },
        );
        assert_eq!(seen, [200]);
        assert_eq!(
            result,
            UsnReplayLoopOutcome::Replayed {
                end_usn: 300,
                replayed_records: 1
            }
        );

        // Do not publish a cursor for a partially decoded or unsupported record stream.
        let mut truncated = make_single_v2_chunk(300, 140, "ok.txt");
        truncated.extend_from_slice(&[1, 2, 3]);
        let mut unsupported = make_single_v2_chunk(300, 140, "unknown.txt");
        unsupported[12..14].copy_from_slice(&4u16.to_le_bytes());
        for invalid in [
            truncated,
            unsupported,
            make_single_v2_chunk(300, 40, "too-old.txt"),
            make_single_v2_chunk(300, 320, "past-cursor.txt"),
        ] {
            assert_eq!(
                replay_usn_range_with(
                    100,
                    live,
                    777,
                    100,
                    future,
                    &stop,
                    |_| Some(invalid.clone()),
                    |_| Ok(1)
                ),
                UsnReplayLoopOutcome::Failed("corrupt_usn_buffer")
            );
        }

        // 9. Clean multi-chunk replay across [100, 300) succeeds with exact record count.
        let mut step = 0usize;
        let mut processed = 0usize;
        let ok = replay_usn_range_with(
            100,
            live,
            777,
            100,
            future,
            &stop,
            |cursor| {
                step += 1;
                match (step, cursor) {
                    (1, 100) => Some(make_single_v2_chunk(200, 120, "first.txt")),
                    (2, 200) => Some(make_single_v2_chunk(300, 260, "second.txt")),
                    _ => None,
                }
            },
            |_| {
                processed += 1;
                Ok(processed)
            },
        );
        assert_eq!(
            ok,
            UsnReplayLoopOutcome::Replayed {
                end_usn: 300,
                replayed_records: 2,
            }
        );
    }

    #[test]
    fn building_state_and_atomic_commit_order_survive_triggers_and_crash() {
        let tmp = std::env::temp_dir().join(format!(
            "lumen-atomic-commit-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = crate::absolute(&tmp.join("root")).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let db = crate::absolute(&tmp.join("index.sqlite")).unwrap();
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        let (mut conn, _lease) = crate::open_write(&db, true).unwrap();
        let coverage = crate::index::Coverage::new(db.clone(), &scope).unwrap();
        crate::index::restrict_scope(&mut conn, &coverage).unwrap();
        install_checkpoint_invalidation(&conn).unwrap();

        // Persist building state (C: complete, D: incomplete) simulating mid-build state.
        let id_c = VolumeIdentity {
            drive: b'C',
            volume_serial: 0x1111,
            journal_id: 42,
            roots: vec![(root.clone(), 1, [1; 16])],
            pdf_helper: None,
        };
        let mut build_vols = BTreeMap::new();
        build_vols.insert(
            b'C',
            VolumeBuildRecord {
                drive: b'C',
                identity: Some(id_c.clone()),
                baseline_usn: Some(100),
                engine: "mft".to_string(),
                completed: true,
                committed_usn: Some(150),
            },
        );
        build_vols.insert(
            b'D',
            VolumeBuildRecord {
                drive: b'D',
                identity: None,
                baseline_usn: None,
                engine: "standard".to_string(),
                completed: false,
                committed_usn: None,
            },
        );
        let building = InitialBuildState {
            scope: coverage.scope.clone(),
            volumes: build_vols,
            untracked_completed: true,
        };
        let mut saved = VolumeCheckpoint {
            identity: id_c.clone(),
            next_usn: 150,
        };
        let record = &building.volumes[&b'C'];
        assert!(record.owns_checkpoint(&saved));
        saved.next_usn = 140;
        assert!(
            !record.owns_checkpoint(&saved),
            "cursor from a previous build"
        );
        saved.next_usn = 150;
        saved.identity.journal_id += 1;
        assert!(
            !record.owns_checkpoint(&saved),
            "cursor from another journal"
        );
        save_building_state(&conn, &building).unwrap();

        // Even if a prior `scan` row existed, active `building` MUST keep index_is_complete == false.
        conn.execute("INSERT INTO info(key,value) VALUES('scan','{}')", [])
            .unwrap();
        assert!(!crate::index::index_is_complete_conn(&conn).unwrap());
        assert!(!crate::index_is_complete(&db));
        assert_eq!(load_building_state(&conn).unwrap(), Some(building));

        // Atomic commit: scan -> watch_win_usn_v2 -> clear building in one transaction.
        let mut cps = BTreeMap::new();
        cps.insert(
            b'C',
            VolumeCheckpoint {
                identity: id_c,
                next_usn: 200,
            },
        );
        let stats = crate::ScanStats {
            roots: vec![root.display().to_string()],
            items: 1,
            ..crate::ScanStats::default()
        };
        // Fail at the last operation in the real publication transaction. Neither
        // the scan row nor the earlier checkpoint may be changed by this abort.
        let mut previous = cps.clone();
        previous.get_mut(&b'C').unwrap().next_usn = 150;
        save_volume_checkpoints(&conn, &coverage.scope, &previous).unwrap();
        conn.execute_batch("CREATE TEMP TRIGGER abort_publication BEFORE DELETE ON info
            WHEN OLD.key='watch_win_initial_build_v1' BEGIN SELECT RAISE(ABORT,'interrupted'); END;").unwrap();
        let error = crate::index::commit_scan_with_windows_checkpoints(
            &mut conn, &coverage, &stats, 1, 1, false, &cps, None,
        )
        .unwrap_err();
        assert!(error.to_string().contains("interrupted"));
        let reader = crate::open_read(&db).unwrap();
        assert_eq!(
            load_saved_checkpoints(&reader, &coverage.scope).unwrap(),
            previous
        );
        assert!(load_building_state(&reader).unwrap().is_some());
        assert_eq!(
            reader
                .query_row("SELECT value FROM info WHERE key='scan'", [], |r| r
                    .get::<_, String>(0))
                .unwrap(),
            "{}"
        );
        drop(reader);
        conn.execute_batch("DROP TRIGGER abort_publication")
            .unwrap();

        crate::index::commit_scan_with_windows_checkpoints(
            &mut conn, &coverage, &stats, 1, 1, false, &cps, None,
        )
        .unwrap();

        // Checkpoint MUST survive the `watch_win_usn_v2_*` triggers on `info.scan`,
        // building marker MUST be cleared, and index_is_complete MUST now be true!
        assert!(crate::index::index_is_complete_conn(&conn).unwrap());
        assert!(crate::index_is_complete(&db));
        assert!(load_building_state(&conn).unwrap().is_none());
        let loaded_cps = load_saved_checkpoints(&conn, &coverage.scope).unwrap();
        assert_eq!(loaded_cps.get(&b'C').map(|c| c.next_usn), Some(200));

        // A notification gap after publication can be followed immediately
        // by process exit. The next startup must validate the saved cursor
        // instead of advertising a cached snapshot.
        let recovery_scope = Scope {
            roots: vec![PathBuf::from(r"C:\files"), PathBuf::from(r"D:\files")],
            ..Scope::default()
        };
        save_volume_checkpoints(&conn, &recovery_scope, &loaded_cps).unwrap();
        mark_startup_loss(&conn, &recovery_scope).unwrap();
        assert!(!crate::index_is_complete(&db));
        let interrupted = load_building_state(&conn).unwrap().unwrap();
        assert!(interrupted.volumes[&b'C'].owns_checkpoint(&loaded_cps[&b'C']));
        assert!(!interrupted.volumes[&b'D'].completed);
        invalidate_checkpoints(&conn).unwrap();
        mark_startup_loss(&conn, &recovery_scope).unwrap();
        assert_eq!(load_building_state(&conn).unwrap(), Some(interrupted));

        drop(_lease);
        drop(conn);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(windows)]
    #[test]
    fn windows_mft_handoff_concurrent_mutations_fallback_and_crash_recovery() {
        use crate::{
            MftCandidateEntry, MftEnumOutcome, MftEnumSummary, MftVolumeProvider, MftVolumeRequest,
            VolumeInitialScanTelemetry, WatchEvent, WatchStop, WindowsInitialIndexPolicy,
        };
        use std::{
            fs,
            path::PathBuf,
            sync::{
                Arc, Mutex,
                atomic::{AtomicBool, Ordering},
                mpsc,
            },
            time::{Duration, SystemTime, UNIX_EPOCH},
        };

        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let base = std::env::temp_dir().join(format!(
            "lumen-win-mft-handoff-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let root = base.join("root");
        let cachedir = root.join("cache_dir");
        fs::create_dir_all(&cachedir).unwrap();
        fs::write(
            cachedir.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        fs::write(cachedir.join("ignored_cache.txt"), "skip me").unwrap();

        let keep = root.join("keep.txt");
        fs::write(&keep, "hello mft world 12345").unwrap();
        let hardlink = root.join("keep_link.txt");
        fs::hard_link(&keep, &hardlink).unwrap();
        let to_rename = root.join("before_rename.txt");
        fs::write(&to_rename, "rename me").unwrap();
        let to_delete = root.join("before_delete.txt");
        fs::write(&to_delete, "delete me").unwrap();

        let _cleanup = Cleanup(base.clone());
        let db = base.join("watch.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };

        struct ConcurrentMutationProvider {
            root: PathBuf,
            mutate_once: AtomicBool,
        }

        impl MftVolumeProvider for ConcurrentMutationProvider {
            fn probe_volume(&self, _req: &MftVolumeRequest) -> std::result::Result<(), String> {
                Ok(())
            }

            fn enumerate_volume_batches(
                &self,
                req: &MftVolumeRequest,
                cancel: &AtomicBool,
                on_batch: &mut dyn FnMut(Vec<MftCandidateEntry>) -> crate::Result<()>,
            ) -> crate::Result<MftEnumOutcome> {
                if cancel.load(Ordering::Acquire) {
                    return Ok(MftEnumOutcome::Cancelled);
                }
                // Snapshot pre-mutation entries (intentionally emitting only `keep.txt`, NOT
                // `keep_link.txt`, so hard-link discovery by visible path is also verified!).
                let batch = vec![
                    MftCandidateEntry {
                        path: self.root.join("keep.txt"),
                        file_attributes: 0x20,
                        is_directory: false,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    },
                    MftCandidateEntry {
                        path: self.root.join("before_rename.txt"),
                        file_attributes: 0x20,
                        is_directory: false,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    },
                    MftCandidateEntry {
                        path: self.root.join("before_delete.txt"),
                        file_attributes: 0x20,
                        is_directory: false,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    },
                    MftCandidateEntry {
                        path: self.root.join("cache_dir"),
                        file_attributes: FILE_ATTRIBUTE_DIRECTORY,
                        is_directory: true,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    },
                    MftCandidateEntry {
                        path: self.root.join("cache_dir").join("ignored_cache.txt"),
                        file_attributes: 0x20,
                        is_directory: false,
                        is_cloud_placeholder: false,
                        is_reparse_point: false,
                    },
                ];
                on_batch(batch)?;

                // Perform concurrent mutations MID-ENUMERATION (after U0, before U1)!
                if self.mutate_once.swap(false, Ordering::AcqRel) {
                    fs::write(self.root.join("concurrent_added.txt"), "brand new").unwrap();
                    fs::rename(
                        self.root.join("before_rename.txt"),
                        self.root.join("after_rename.txt"),
                    )
                    .unwrap();
                    fs::remove_file(self.root.join("before_delete.txt")).unwrap();
                }

                Ok(MftEnumOutcome::Completed(MftEnumSummary {
                    enumerated: 5,
                    skipped_cyclic_or_deep: 0,
                    peak_working_set_bytes: 1024,
                    journal_id: req.expected_journal_id.unwrap_or(0),
                    baseline_usn: req.high_usn.unwrap_or(0),
                }))
            }
        }

        // A provider can cancel independently of WatchStop. Ending the watch
        // must not advertise the incomplete build or silently start another.
        struct CancelledProvider;
        impl MftVolumeProvider for CancelledProvider {
            fn probe_volume(&self, _: &MftVolumeRequest) -> std::result::Result<(), String> {
                Ok(())
            }

            fn enumerate_volume_batches(
                &self,
                _: &MftVolumeRequest,
                _: &AtomicBool,
                _: &mut dyn FnMut(Vec<MftCandidateEntry>) -> crate::Result<()>,
            ) -> crate::Result<MftEnumOutcome> {
                Ok(MftEnumOutcome::Cancelled)
            }
        }
        let cancelled_db = base.join("cancelled.sqlite");
        let result = crate::watch_with_policy(
            &cancelled_db,
            &scope,
            None,
            false,
            None,
            WindowsInitialIndexPolicy {
                mft_enabled: true,
                provider: Some(Arc::new(CancelledProvider)),
                ..Default::default()
            },
            |event| panic!("unexpected watch event after provider cancellation: {event:?}"),
        );
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        assert!(!crate::index_is_complete(&cancelled_db));
        assert!(
            load_building_state(&crate::open_read(&cancelled_db).unwrap())
                .unwrap()
                .is_some()
        );

        let telemetry_slot: Arc<Mutex<Vec<VolumeInitialScanTelemetry>>> =
            Arc::new(Mutex::new(Vec::new()));
        let telemetry_cb = Arc::clone(&telemetry_slot);
        let policy = WindowsInitialIndexPolicy {
            mft_enabled: true,
            provider: Some(Arc::new(ConcurrentMutationProvider {
                root: root.clone(),
                mutate_once: AtomicBool::new(true),
            })),
            on_telemetry: Some(Arc::new(move |items| {
                *telemetry_cb.lock().unwrap() = items;
            })),
        };

        let stop = Arc::new(WatchStop::new());
        let (tx, rx) = mpsc::channel();
        let db1 = db.clone();
        let scope1 = scope.clone();
        let stop1 = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            crate::watch_with_policy(&db1, &scope1, None, false, Some(stop1), policy, move |ev| {
                let _ = tx.send(ev);
                Ok(())
            })
        });

        let ev = rx.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(ev, WatchEvent::Ready);
        stop.stop();
        handle.join().unwrap().unwrap();

        // Must emit Ready exactly once.
        let extra_ready = rx.try_iter().filter(|e| *e == WatchEvent::Ready).count();
        assert_eq!(extra_ready, 0, "must never emit double WatchEvent::Ready");

        assert!(crate::index_is_complete(&db));
        let reader = crate::open_read(&db).unwrap();
        assert_eq!(
            crate::search(&reader, "keep.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            crate::search(&reader, "keep_link.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1,
            "hard-link sibling must be indexed by visible path"
        );
        assert_eq!(
            crate::search(&reader, "concurrent_added.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1,
            "concurrent add during MFT enum must be caught by USN handoff"
        );
        assert_eq!(
            crate::search(&reader, "after_rename.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .len(),
            1
        );
        assert!(
            crate::search(&reader, "before_rename.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );
        assert!(
            crate::search(&reader, "before_delete.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty()
        );
        assert!(
            crate::search(&reader, "ignored_cache.txt", crate::Mode::Name, 10, None)
                .unwrap()
                .is_empty(),
            "CACHEDIR.TAG subtree must be excluded"
        );
        // Real file size must be persisted (not 0 or fake USN metadata).
        let keep_size: i64 = reader
            .query_row(
                "SELECT s.bytes FROM item i JOIN item_size s ON i.id=s.id WHERE i.display='keep.txt'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(keep_size, "hello mft world 12345".len() as i64);

        let tel = telemetry_slot.lock().unwrap().clone();
        assert_eq!(tel.len(), 1);
        assert_eq!(tel[0].requested_engine, "mft");
        assert_eq!(tel[0].effective_engine, "mft");
        assert!(tel[0].committed_usn.is_some());
        drop(reader);

        // Now test standard-user denial fallback: probe denies MFT -> seamless Standard + USN.
        struct DeniedProvider;
        impl MftVolumeProvider for DeniedProvider {
            fn probe_volume(&self, _req: &MftVolumeRequest) -> std::result::Result<(), String> {
                Err("mft_access_denied".to_string())
            }
            fn enumerate_volume_batches(
                &self,
                _req: &MftVolumeRequest,
                _cancel: &AtomicBool,
                _on_batch: &mut dyn FnMut(Vec<MftCandidateEntry>) -> crate::Result<()>,
            ) -> crate::Result<MftEnumOutcome> {
                unreachable!("must not enumerate when probe denied")
            }
        }

        let fallback_tel: Arc<Mutex<Vec<VolumeInitialScanTelemetry>>> =
            Arc::new(Mutex::new(Vec::new()));
        let fallback_cb = Arc::clone(&fallback_tel);
        let fallback_policy = WindowsInitialIndexPolicy {
            mft_enabled: true,
            provider: Some(Arc::new(DeniedProvider)),
            on_telemetry: Some(Arc::new(move |items| {
                *fallback_cb.lock().unwrap() = items;
            })),
        };
        crate::scan_with_policy(&db, &scope, None, None, &fallback_policy).unwrap();
        let fb = fallback_tel.lock().unwrap().clone();
        assert_eq!(fb.len(), 1);
        assert_eq!(fb[0].requested_engine, "mft");
        assert_eq!(fb[0].effective_engine, "standard");
        assert_eq!(fb[0].fallback_reason.as_deref(), Some("mft_access_denied"));
        assert!(fb[0].committed_usn.is_some());

        // Now test crash recovery when `building` marker was left behind:
        // must NOT emit WatchEvent::Cached, must repair and clear `building`.
        let drive = drive_letter_from_str(&root.to_string_lossy()).unwrap();
        {
            let (conn, _lease) = crate::open_write(&db, true).unwrap();
            let saved_scope = crate::saved_index_scope(&conn).unwrap().unwrap();
            let mut vols = BTreeMap::new();
            vols.insert(
                drive,
                VolumeBuildRecord {
                    drive,
                    identity: None,
                    baseline_usn: None,
                    engine: "standard".to_string(),
                    completed: false,
                    committed_usn: None,
                },
            );
            save_building_state(
                &conn,
                &InitialBuildState {
                    scope: saved_scope,
                    volumes: vols,
                    untracked_completed: true,
                },
            )
            .unwrap();
        }
        assert!(!crate::index_is_complete(&db));

        let stop2 = Arc::new(WatchStop::new());
        let (tx2, rx2) = mpsc::channel();
        let db2 = db.clone();
        let stop2_bg = Arc::clone(&stop2);
        let h2 = std::thread::spawn(move || {
            crate::watch_with_policy(
                &db2,
                &Scope::default(),
                None,
                true,
                Some(stop2_bg),
                WindowsInitialIndexPolicy::default(),
                move |ev| {
                    let _ = tx2.send(ev);
                    Ok(())
                },
            )
        });
        let first_after_crash = rx2.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(
            first_after_crash,
            WatchEvent::Ready,
            "incomplete building DB must NOT emit WatchEvent::Cached before repair"
        );
        stop2.stop();
        h2.join().unwrap().unwrap();
        assert!(crate::index_is_complete(&db));
    }
}
