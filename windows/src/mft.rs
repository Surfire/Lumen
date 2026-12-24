//! Opt-in NTFS MFT/USN volume probing, compact FRN graph with UTF-16 arena, and
//! non-elevated streaming batch enumeration for the shared `lumen` indexing core.

use anyhow::{Result, bail, ensure};
#[cfg(windows)]
use lumen::MftEnumSummary;
use lumen::{MftCandidateEntry, MftEnumOutcome, MftVolumeProvider, MftVolumeRequest};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Win32 `FILE_ATTRIBUTE_DIRECTORY`.
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
/// Win32 `FILE_ATTRIBUTE_REPARSE_POINT`.
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
/// Win32 `FILE_ATTRIBUTE_OFFLINE`.
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_OPEN`.
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`.
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// Maximum directory depth allowed during parent FRN chain reconstruction.
pub const MAX_MFT_PATH_DEPTH: usize = 256;
/// Streaming batch size matching `src/index.rs::WORKER_BATCH`.
pub const MFT_STREAM_BATCH_SIZE: usize = 1024;
/// Narrow non-root subtrees smaller than this threshold stay on standard parallel walk
/// so tiny folders never pay full-volume MFT enumeration overhead.
pub const DEFAULT_MIN_MFT_SCOPE_ENTRIES: usize = 2_000;
pub const DEFAULT_MIN_MFT_SCOPE_DIRS: usize = 64;

const USN_V2_HEADER_LEN: usize = 60;
const USN_V3_HEADER_LEN: usize = 76;
// Estimated resident graph budget, including directory resolution state. This is
// separate from the process high-water mark reported by the kernel.
#[cfg(any(windows, test))]
const GRAPH_BUDGET: usize = 192 * 1024 * 1024;
const MAX_CACHED_PATH_BYTES: usize = 32 * 1024 * 1024;
const NONE_NODE: u32 = u32::MAX;
const FRN_FLAG_DIRECTORY: u16 = 1 << 0;
const FRN_FLAG_CLOUD_PLACEHOLDER: u16 = 1 << 1;
const FRN_FLAG_REPARSE_POINT: u16 = 1 << 2;
/// NTFS root directory (`\`) always occupies MFT record index 5 (lower 48 bits).
const NTFS_ROOT_RECORD_INDEX: u128 = 5;
const NTFS_RECORD_INDEX_MASK: u128 = 0x0000_FFFF_FFFF_FFFF;

/// Access status for non-elevated NTFS MFT volume enumeration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MftAccessState {
    Available,
    RequiresElevation,
    NotNtfs,
    Unavailable,
}

/// Metadata, USN readability, and MFT accessibility state for a fixed Windows drive.
/// `usn_journal_readable` and `mft_accessible` are probed independently: standard users can
/// often read unprivileged USN journals on `C:\` while `FSCTL_ENUM_USN_DATA` (MFT) is denied.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NtfsVolumeInfo {
    pub drive_letter: String,
    pub root_path: String,
    pub volume_label: String,
    pub filesystem: String,
    pub mft_accessible: bool,
    #[serde(default)]
    pub usn_journal_readable: bool,
    pub access_state: MftAccessState,
    pub fallback_reason: Option<String>,
    #[serde(default)]
    pub is_external: bool,
}

/// Returns `true` when a detected fixed volume can be offered as a primary scan-root quick-add pill.
/// External/removable/USB/SD/MMC fixed drives must be indexed through the External Volumes card instead.
pub fn is_primary_quick_add_eligible(vol: &NtfsVolumeInfo) -> bool {
    !vol.is_external
}

/// Cloud-placeholder and reparse tags derived solely from Win32 file attributes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MftAttributeFlags {
    pub is_directory: bool,
    pub is_cloud_placeholder: bool,
    pub is_reparse_point: bool,
}

/// Classifies Win32 `FileAttributes` without opening or hydrating the target file.
pub fn classify_mft_attributes(file_attributes: u32) -> MftAttributeFlags {
    MftAttributeFlags {
        is_directory: (file_attributes & FILE_ATTRIBUTE_DIRECTORY) != 0,
        is_cloud_placeholder: (file_attributes
            & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_OFFLINE))
            != 0,
        is_reparse_point: (file_attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0,
    }
}

/// Compact 16-byte MFT node referencing the contiguous UTF-16 name arena and an
/// interned parent FRN handle (preserving full V2 64-bit / V3 128-bit sequence numbers).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrnNode {
    pub parent_frn_id: u32,
    pub name_offset: u32,
    pub name_len: u16,
    pub flags: u16,
    pub file_attributes: u32,
}

impl FrnNode {
    pub fn is_directory(self) -> bool {
        (self.flags & FRN_FLAG_DIRECTORY) != 0
    }

    pub fn is_cloud_placeholder(self) -> bool {
        (self.flags & FRN_FLAG_CLOUD_PLACEHOLDER) != 0
    }

    pub fn is_reparse_point(self) -> bool {
        (self.flags & FRN_FLAG_REPARSE_POINT) != 0
    }
}

/// One parsed `USN_RECORD_V2` or `USN_RECORD_V3` entry from an NTFS USN/MFT buffer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsnRecordEntry {
    pub major_version: u16,
    pub file_ref: u128,
    pub parent_file_ref: u128,
    pub usn: i64,
    pub timestamp: i64,
    pub reason: u32,
    pub file_attributes: u32,
    pub file_name: String,
    pub flags: MftAttributeFlags,
}

/// Parsed page returned by `FSCTL_ENUM_USN_DATA` (8-byte cursor prefix + USN records).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsnEnumBuffer {
    pub next_file_reference_number: u64,
    pub records: Vec<UsnRecordEntry>,
}

/// Reconstructed NTFS entry with full drive-rooted Windows path and zero-hydration tags.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MftIndexedEntry {
    pub path: String,
    pub file_name: String,
    pub file_ref: u128,
    pub parent_file_ref: u128,
    pub file_attributes: u32,
    pub is_directory: bool,
    pub is_cloud_placeholder: bool,
    pub is_reparse_point: bool,
}

/// Output of cycle-safe parent FRN path reconstruction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MftReconstructionResult {
    pub entries: Vec<MftIndexedEntry>,
    pub skipped_cyclic_or_deep: usize,
}

/// Outcome of an opt-in NTFS MFT enumeration run (never prompts for UAC elevation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MftScanOutcome {
    Completed {
        drive_root: String,
        entries: Vec<MftIndexedEntry>,
        usn_journal_id: u64,
        next_usn: i64,
        total_raw_records: usize,
        skipped_cyclic_or_deep: usize,
    },
    Cancelled,
    FallbackToStandard {
        reason: String,
    },
}

/// Statistics returned by [`CompactMftGraph::emit_batches`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MftEmitStats {
    pub enumerated: u64,
    pub emitted: u64,
    pub skipped_cyclic_or_deep: u64,
    pub incomplete_in_scope: bool,
    pub cancelled: bool,
}

#[derive(Clone, Debug)]
enum DirResolveState {
    Unresolved,
    Invalid,
    Root,
    /// Directory is inside at least one configured root; all children inherit scope.
    Inside(Arc<str>),
    /// Directory is a strict ancestor of a configured root; only matching children enter scope.
    Ancestor(Arc<str>),
    /// Directory is completely outside all configured roots; children skip with 0 allocations.
    Outside,
}

/// Memory-bounded NTFS MFT graph:
/// - Compact 16-byte `FrnNode`s (never deduplicates hard-linked file records)
/// - Independent full-width V2/V3 FRN map (zero sequence-number truncation)
/// - Contiguous UTF-16 filename arena (zero per-record heap `String` allocation)
/// - Streaming batched path emission scoped to configured roots
#[derive(Default)]
pub struct CompactMftGraph {
    nodes: Vec<FrnNode>,
    utf16_arena: Vec<u16>,
    frn_to_id: HashMap<u128, u32>,
    frn_values: Vec<u128>,
    dir_node_by_frn_id: Vec<u32>,
    total_raw_records: usize,
    skipped_invalid_at_ingest: usize,
    directories_only: bool,
}

impl CompactMftGraph {
    pub fn new() -> Self {
        Self::default()
    }

    // One MFT record can represent several directory entries. Production
    // retains directory FRNs only; the core lists leaves in each eligible
    // directory with the same bulk metadata API used by the standard walker.
    #[cfg(any(windows, test))]
    fn for_directory_scan() -> Self {
        Self {
            directories_only: true,
            ..Self::default()
        }
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn total_raw_records(&self) -> usize {
        self.total_raw_records
    }

    pub fn skipped_invalid_at_ingest(&self) -> usize {
        self.skipped_invalid_at_ingest
    }

    pub fn arena_units(&self) -> usize {
        self.utf16_arena.len()
    }

    fn intern_frn(&mut self, frn: u128) -> Result<u32> {
        if let Some(&id) = self.frn_to_id.get(&frn) {
            return Ok(id);
        }
        let id = u32::try_from(self.frn_values.len())
            .map_err(|_| anyhow::anyhow!("MFT FRN table exceeded u32 capacity"))?;
        self.frn_values.push(frn);
        self.dir_node_by_frn_id.push(NONE_NODE);
        self.frn_to_id.insert(frn, id);
        Ok(id)
    }

    /// Pushes one parsed MFT record directly from raw UTF-16 filename bytes into the compact arena.
    pub fn push_record_utf16(
        &mut self,
        file_ref: u128,
        parent_file_ref: u128,
        file_attributes: u32,
        name_utf16_le: &[u8],
    ) -> Result<()> {
        self.total_raw_records += 1;
        ensure!(
            name_utf16_le.len().is_multiple_of(2),
            "USN FileNameLength {} must be even UTF-16 byte count",
            name_utf16_le.len()
        );
        if self.directories_only && file_attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
            // Discarded non-directory records must not intern out-of-scope parent FRNs
            // or inflate ingest-skip counters on unrelated volume churn.
            return Ok(());
        }
        let unit_count = name_utf16_le.len() / 2;
        if unit_count == 0 || unit_count > u16::MAX as usize {
            self.skipped_invalid_at_ingest += 1;
            return Ok(());
        }

        // Validate segment characters directly on UTF-16 units without heap allocation.
        const SLASH: u16 = b'/' as u16;
        const BACKSLASH: u16 = b'\\' as u16;
        const DOT: u16 = b'.' as u16;
        let (pairs, rem) = name_utf16_le.as_chunks::<2>();
        debug_assert!(rem.is_empty());
        let first = u16::from_le_bytes(pairs[0]);
        // NTFS may report its own self-referential "." directory. It anchors
        // the graph but is not a child path or evidence of a broken chain.
        if file_ref == parent_file_ref
            && is_ntfs_root_frn(file_ref)
            && unit_count == 1
            && first == DOT
            && file_attributes & FILE_ATTRIBUTE_DIRECTORY != 0
        {
            return Ok(());
        }
        if (unit_count == 1 && first == DOT)
            || (unit_count == 2 && first == DOT && u16::from_le_bytes(pairs[1]) == DOT)
        {
            self.skipped_invalid_at_ingest += 1;
            return Ok(());
        }
        for pair in pairs {
            let unit = u16::from_le_bytes(*pair);
            if unit == b':' as u16 {
                // Benign NTFS alternate data stream (`:Zone.Identifier`, etc.).
                return Ok(());
            }
            if unit == 0 || unit == SLASH || unit == BACKSLASH {
                self.skipped_invalid_at_ingest += 1;
                return Ok(());
            }
        }

        // Catch direct self-parent cycle immediately.
        if file_ref == parent_file_ref {
            self.skipped_invalid_at_ingest += 1;
            return Ok(());
        }

        let parent_frn_id = self.intern_frn(parent_file_ref)?;

        let name_offset = u32::try_from(self.utf16_arena.len())
            .map_err(|_| anyhow::anyhow!("MFT UTF-16 name arena exceeded u32 capacity"))?;
        self.utf16_arena.reserve(unit_count);
        for pair in pairs {
            self.utf16_arena.push(u16::from_le_bytes(*pair));
        }

        let attr_flags = classify_mft_attributes(file_attributes);
        let mut flags = 0u16;
        if attr_flags.is_directory {
            flags |= FRN_FLAG_DIRECTORY;
        }
        if attr_flags.is_cloud_placeholder {
            flags |= FRN_FLAG_CLOUD_PLACEHOLDER;
        }
        if attr_flags.is_reparse_point {
            flags |= FRN_FLAG_REPARSE_POINT;
        }

        let node_idx = u32::try_from(self.nodes.len())
            .map_err(|_| anyhow::anyhow!("MFT node table exceeded u32 capacity"))?;
        self.nodes.push(FrnNode {
            parent_frn_id,
            name_offset,
            name_len: unit_count as u16,
            flags,
            file_attributes,
        });

        // Register directories in the independent FRN map (preserving full V2/V3 FRN + seq).
        // Non-directory files are NOT deduplicated so hard links with distinct (parent, name)
        // both reconstruct to their visible paths.
        if attr_flags.is_directory {
            let self_frn_id = self.intern_frn(file_ref)?;
            let slot = &mut self.dir_node_by_frn_id[self_frn_id as usize];
            if *slot == NONE_NODE {
                *slot = node_idx;
            }
        }

        Ok(())
    }

    /// Parses one `FSCTL_ENUM_USN_DATA` page (`[u64 next_frn][USN_RECORD_V2/V3...]`)
    /// directly into the compact graph with zero intermediate `UsnRecordEntry` allocation.
    /// Returns `(next_file_reference_number, records_in_page)`.
    pub fn ingest_enum_page(&mut self, buf: &[u8]) -> Result<(u64, usize)> {
        ensure!(
            buf.len() >= 8,
            "USN enumeration buffer too small ({} bytes; expected >= 8)",
            buf.len()
        );
        let next_frn = u64::from_le_bytes(buf[..8].try_into().expect("8-byte USN header"));
        let records_buf = &buf[8..];
        let mut offset = 0usize;
        let mut page_count = 0usize;

        while offset < records_buf.len() {
            let remaining = records_buf.len() - offset;
            ensure!(
                remaining >= 8,
                "truncated USN record header at byte offset {offset}"
            );
            let rec = &records_buf[offset..];
            let record_len = read_u32_le(rec, 0)? as usize;
            ensure!(
                record_len >= 8 && record_len <= remaining,
                "invalid USN RecordLength {record_len} at offset {offset} (remaining {remaining})"
            );
            let record_slice = &rec[..record_len];
            let major_version = read_u16_le(record_slice, 4)?;

            match major_version {
                2 => {
                    ensure!(
                        record_slice.len() >= USN_V2_HEADER_LEN,
                        "truncated USN_RECORD_V2 ({} bytes)",
                        record_slice.len()
                    );
                    let file_ref = u128::from(read_u64_le(record_slice, 8)?);
                    let parent_file_ref = u128::from(read_u64_le(record_slice, 16)?);
                    let file_attributes = read_u32_le(record_slice, 52)?;
                    let name_len = read_u16_le(record_slice, 56)? as usize;
                    let name_offset = read_u16_le(record_slice, 58)? as usize;
                    let name_bytes =
                        slice_usn_filename(record_slice, USN_V2_HEADER_LEN, name_offset, name_len)?;
                    self.push_record_utf16(file_ref, parent_file_ref, file_attributes, name_bytes)?;
                    page_count += 1;
                }
                3 => {
                    ensure!(
                        record_slice.len() >= USN_V3_HEADER_LEN,
                        "truncated USN_RECORD_V3 ({} bytes)",
                        record_slice.len()
                    );
                    let file_ref = read_u128_le(record_slice, 8)?;
                    let parent_file_ref = read_u128_le(record_slice, 24)?;
                    let file_attributes = read_u32_le(record_slice, 68)?;
                    let name_len = read_u16_le(record_slice, 72)? as usize;
                    let name_offset = read_u16_le(record_slice, 74)? as usize;
                    let name_bytes =
                        slice_usn_filename(record_slice, USN_V3_HEADER_LEN, name_offset, name_len)?;
                    self.push_record_utf16(file_ref, parent_file_ref, file_attributes, name_bytes)?;
                    page_count += 1;
                }
                v => bail!("unsupported USN record major version {v}"),
            }

            offset += record_len;
        }

        Ok((next_frn, page_count))
    }

    /// Only ERROR_HANDLE_EOF ends the enumeration. A successful filtered page
    /// can contain just the next FRN, but it must still advance the cursor.
    #[cfg(any(windows, test))]
    fn advance_page(
        &mut self,
        page: &[u8],
        previous: u64,
        budget: usize,
    ) -> std::result::Result<u64, &'static str> {
        let (next, _) = self
            .ingest_enum_page(page)
            .map_err(|_| "mft_corrupt_page")?;
        if next <= previous {
            return Err("mft_cursor_stalled");
        }
        let reserved = self.nodes.capacity() * size_of::<FrnNode>()
            + self.utf16_arena.capacity() * size_of::<u16>()
            + self.frn_values.capacity() * size_of::<u128>()
            + self.dir_node_by_frn_id.capacity() * size_of::<u32>()
            + self.frn_to_id.capacity() * (size_of::<(u128, u32)>() + 1)
            + self.frn_values.len() * size_of::<DirResolveState>()
            + MAX_CACHED_PATH_BYTES;
        if reserved > budget {
            return Err("mft_graph_budget");
        }
        Ok(next)
    }

    fn decode_node_name(&self, node: FrnNode) -> String {
        let start = node.name_offset as usize;
        let end = start + node.name_len as usize;
        String::from_utf16_lossy(&self.utf16_arena[start..end])
    }

    /// Streams reconstructed [`MftCandidateEntry`] batches matching `scope_roots` (or the entire
    /// drive when `scope_roots` is empty or contains the drive root) without retaining all full paths.
    pub fn emit_batches(
        &self,
        drive_root: &str,
        scope_roots: &[PathBuf],
        known_root_frn: Option<u128>,
        batch_size: usize,
        cancel: &AtomicBool,
        on_batch: &mut dyn FnMut(Vec<MftCandidateEntry>) -> Result<()>,
    ) -> Result<MftEmitStats> {
        let root_prefix = drive_root.trim().trim_end_matches(['\\', '/']);
        let normalized_roots: Vec<String> = scope_roots
            .iter()
            .map(|r| normalize_windows_filter_path(&r.to_string_lossy()))
            .filter(|s| !s.is_empty())
            .collect();
        let whole_drive = normalized_roots.is_empty()
            || normalized_roots
                .iter()
                .any(|r| r.eq_ignore_ascii_case(root_prefix));

        let mut dir_states: Vec<DirResolveState> =
            vec![DirResolveState::Unresolved; self.frn_values.len()];
        let mut chain: Vec<u32> = Vec::with_capacity(32);
        let mut cached_path_bytes = 0usize;

        let batch_cap = batch_size.max(1);
        let mut batch: Vec<MftCandidateEntry> = Vec::with_capacity(batch_cap);
        let mut stats = MftEmitStats {
            enumerated: self.total_raw_records as u64,
            emitted: 0,
            skipped_cyclic_or_deep: self.skipped_invalid_at_ingest as u64,
            incomplete_in_scope: false,
            cancelled: false,
        };

        for (idx, &node) in self.nodes.iter().enumerate() {
            if (idx & 0xFF) == 0 && cancel.load(Ordering::Acquire) {
                stats.cancelled = true;
                return Ok(stats);
            }

            let parent_state = self.resolve_dir_state(
                node.parent_frn_id,
                root_prefix,
                &normalized_roots,
                whole_drive,
                known_root_frn,
                &mut dir_states,
                &mut chain,
                &mut stats.incomplete_in_scope,
            );

            // The chain lists only newly resolved parents. Limit the lifetime
            // of absolute directory names on deep trees, retaining compact FRNs.
            for &id in &chain {
                if let DirResolveState::Inside(path) | DirResolveState::Ancestor(path) =
                    &dir_states[id as usize]
                {
                    cached_path_bytes += path.len() + 2 * size_of::<usize>();
                }
            }
            if cached_path_bytes >= MAX_CACHED_PATH_BYTES {
                dir_states.fill(DirResolveState::Unresolved);
                cached_path_bytes = 0;
            }

            match parent_state {
                DirResolveState::Invalid => {
                    stats.skipped_cyclic_or_deep += 1;
                    continue;
                }
                DirResolveState::Outside => continue,
                DirResolveState::Root => {
                    let name = self.decode_node_name(node);
                    let mut full = String::with_capacity(root_prefix.len() + 1 + name.len());
                    full.push_str(root_prefix);
                    full.push('\\');
                    full.push_str(&name);
                    if !whole_drive && !path_is_inside_any_root(&full, &normalized_roots) {
                        continue;
                    }
                    batch.push(MftCandidateEntry {
                        path: PathBuf::from(full),
                        file_attributes: node.file_attributes,
                        is_directory: node.is_directory(),
                        is_cloud_placeholder: node.is_cloud_placeholder(),
                        is_reparse_point: node.is_reparse_point(),
                    });
                    stats.emitted += 1;
                }
                DirResolveState::Inside(parent_path) => {
                    let name = self.decode_node_name(node);
                    let mut full = String::with_capacity(parent_path.len() + 1 + name.len());
                    full.push_str(&parent_path);
                    full.push('\\');
                    full.push_str(&name);
                    batch.push(MftCandidateEntry {
                        path: PathBuf::from(full),
                        file_attributes: node.file_attributes,
                        is_directory: node.is_directory(),
                        is_cloud_placeholder: node.is_cloud_placeholder(),
                        is_reparse_point: node.is_reparse_point(),
                    });
                    stats.emitted += 1;
                }
                DirResolveState::Ancestor(parent_path) => {
                    let name = self.decode_node_name(node);
                    let mut full = String::with_capacity(parent_path.len() + 1 + name.len());
                    full.push_str(&parent_path);
                    full.push('\\');
                    full.push_str(&name);
                    if !path_is_inside_any_root(&full, &normalized_roots) {
                        continue;
                    }
                    batch.push(MftCandidateEntry {
                        path: PathBuf::from(full),
                        file_attributes: node.file_attributes,
                        is_directory: node.is_directory(),
                        is_cloud_placeholder: node.is_cloud_placeholder(),
                        is_reparse_point: node.is_reparse_point(),
                    });
                    stats.emitted += 1;
                }
                DirResolveState::Unresolved => unreachable!("resolve_dir_state always resolves"),
            }

            if batch.len() >= batch_cap {
                let to_send = std::mem::replace(&mut batch, Vec::with_capacity(batch_cap));
                on_batch(to_send)?;
                if cancel.load(Ordering::Acquire) {
                    stats.cancelled = true;
                    return Ok(stats);
                }
            }
        }

        if !batch.is_empty() {
            on_batch(batch)?;
        }
        Ok(stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_dir_state(
        &self,
        start_frn_id: u32,
        root_prefix: &str,
        normalized_roots: &[String],
        whole_drive: bool,
        known_root_frn: Option<u128>,
        states: &mut [DirResolveState],
        chain: &mut Vec<u32>,
        incomplete_in_scope: &mut bool,
    ) -> DirResolveState {
        chain.clear();
        if !matches!(states[start_frn_id as usize], DirResolveState::Unresolved) {
            return states[start_frn_id as usize].clone();
        }

        let mut curr = start_frn_id;
        let terminal: DirResolveState = loop {
            match &states[curr as usize] {
                DirResolveState::Unresolved => {}
                resolved => {
                    break resolved.clone();
                }
            }

            let node_idx = self.dir_node_by_frn_id[curr as usize];
            if node_idx == NONE_NODE {
                let frn = self.frn_values[curr as usize];
                let state = if matches_root_frn(frn, known_root_frn) {
                    DirResolveState::Root
                } else {
                    DirResolveState::Invalid
                };
                states[curr as usize] = state.clone();
                break state;
            }

            // Cycle or depth guard: reserve 1 slot for the child node itself (`MAX_MFT_PATH_DEPTH`).
            if chain.contains(&curr) || chain.len() + 1 >= MAX_MFT_PATH_DEPTH {
                break DirResolveState::Invalid;
            }

            chain.push(curr);
            curr = self.nodes[node_idx as usize].parent_frn_id;
        };

        let mut base = terminal;
        // Check depth including already-resolved prefix path segments when `base` is resolved.
        let mut current_depth = match &base {
            DirResolveState::Inside(p) | DirResolveState::Ancestor(p) => {
                p.bytes().filter(|&b| b == b'\\').count()
            }
            _ => 0,
        };

        // Unwind from topmost ancestor down to `start_frn_id`, memoizing every directory once.
        for &frn_id in chain.iter().rev() {
            if matches!(base, DirResolveState::Outside | DirResolveState::Invalid) {
                states[frn_id as usize] = base.clone();
                continue;
            }
            current_depth += 1;
            if current_depth >= MAX_MFT_PATH_DEPTH {
                if matches!(
                    base,
                    DirResolveState::Inside(_) | DirResolveState::Ancestor(_)
                ) || (whole_drive && matches!(base, DirResolveState::Root))
                {
                    *incomplete_in_scope = true;
                }
                base = DirResolveState::Invalid;
                states[frn_id as usize] = DirResolveState::Invalid;
                continue;
            }
            let node = self.nodes[self.dir_node_by_frn_id[frn_id as usize] as usize];
            base = match base {
                DirResolveState::Invalid | DirResolveState::Outside => unreachable!(),
                DirResolveState::Root => {
                    let name = self.decode_node_name(node);
                    let mut path = String::with_capacity(root_prefix.len() + 1 + name.len());
                    path.push_str(root_prefix);
                    path.push('\\');
                    path.push_str(&name);
                    classify_dir_path(path, normalized_roots, whole_drive)
                }
                DirResolveState::Inside(ref parent_path) => {
                    let name = self.decode_node_name(node);
                    let mut path = String::with_capacity(parent_path.len() + 1 + name.len());
                    path.push_str(parent_path);
                    path.push('\\');
                    path.push_str(&name);
                    DirResolveState::Inside(Arc::from(path))
                }
                DirResolveState::Ancestor(ref parent_path) => {
                    let name = self.decode_node_name(node);
                    let mut path = String::with_capacity(parent_path.len() + 1 + name.len());
                    path.push_str(parent_path);
                    path.push('\\');
                    path.push_str(&name);
                    classify_dir_path(path, normalized_roots, whole_drive)
                }
                DirResolveState::Unresolved => unreachable!(),
            };
            states[frn_id as usize] = base.clone();
        }

        states[start_frn_id as usize].clone()
    }
}

fn is_ntfs_root_frn(frn: u128) -> bool {
    frn <= u64::MAX as u128 && (frn & NTFS_RECORD_INDEX_MASK) == NTFS_ROOT_RECORD_INDEX
}

fn matches_root_frn(frn: u128, known_root_frn: Option<u128>) -> bool {
    match known_root_frn {
        Some(expected) => frn == expected || frn == NTFS_ROOT_RECORD_INDEX,
        None => is_ntfs_root_frn(frn),
    }
}

fn normalize_windows_filter_path(raw: &str) -> String {
    let stripped = raw
        .trim()
        .strip_prefix(r"\\?\")
        .unwrap_or(raw.trim())
        .replace('/', "\\");
    stripped.trim_end_matches('\\').to_string()
}

fn path_starts_with_ci(path: &str, prefix: &str) -> bool {
    if path.len() < prefix.len() {
        return false;
    }
    let Some((head, tail)) = path.split_at_checked(prefix.len()) else {
        return false;
    };
    head.eq_ignore_ascii_case(prefix) && (tail.is_empty() || tail.starts_with('\\'))
}

fn path_is_inside_any_root(path: &str, normalized_roots: &[String]) -> bool {
    normalized_roots
        .iter()
        .any(|root| path_starts_with_ci(path, root))
}

fn classify_dir_path(
    path: String,
    normalized_roots: &[String],
    whole_drive: bool,
) -> DirResolveState {
    if whole_drive || path_is_inside_any_root(&path, normalized_roots) {
        return DirResolveState::Inside(Arc::from(path));
    }
    if normalized_roots
        .iter()
        .any(|root| path_starts_with_ci(root, &path))
    {
        return DirResolveState::Ancestor(Arc::from(path));
    }
    DirResolveState::Outside
}

#[cfg(any(windows, test))]
fn mark_seen_scope_roots(
    batch: &[MftCandidateEntry],
    norm_scope_roots: &[String],
    seen_scope_roots: &mut [bool],
) {
    if seen_scope_roots.iter().all(|&seen| seen) {
        return;
    }
    for entry in batch {
        let Some(entry_str) = entry.path.to_str() else {
            continue;
        };
        for (seen, root) in seen_scope_roots.iter_mut().zip(norm_scope_roots) {
            if !*seen && !root.is_empty() && path_starts_with_ci(entry_str, root) {
                *seen = true;
            }
        }
    }
}

#[cfg(any(windows, test))]
fn should_fallback_incomplete_mft_paths(
    stats: &MftEmitStats,
    drive_root: &str,
    scope_roots: &[PathBuf],
    norm_scope_roots: &[String],
    seen_scope_roots: &[bool],
    mut is_live_dir: impl FnMut(&Path) -> bool,
) -> bool {
    if stats.incomplete_in_scope {
        return true;
    }
    let root_prefix = drive_root.trim().trim_end_matches(['\\', '/']);
    scope_roots
        .iter()
        .zip(norm_scope_roots)
        .zip(seen_scope_roots)
        .any(|((raw_root, norm_root), &seen)| {
            !seen
                && !norm_root.is_empty()
                && !norm_root.eq_ignore_ascii_case(root_prefix)
                && is_live_dir(raw_root)
        })
}

// A size probe must not traverse a junction, symlink or online-only folder.
// Skip even hydrated reparse points here and leave them to the normal walker.
fn probe_directory(path: &Path) -> bool {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let flags = classify_mft_attributes(metadata.file_attributes());
        if flags.is_reparse_point || flags.is_cloud_placeholder {
            return false;
        }
    }
    metadata.is_dir()
}

/// Evaluates whether MFT enumeration should be attempted for `roots` on `drive`:
/// - External volumes stay on the independent external catalog boundary (`Err("external_volume")`).
/// - Drive roots (`X:\`), top-level roots (`X:\Folder`), or `USERPROFILE` are eligible immediately.
/// - Narrow deep subtrees perform a fast bounded BFS probe up to `(min_entries, min_dirs)` so small
///   folders stay on standard parallel walk without wasting a full-volume MFT pass.
pub fn evaluate_mft_scope_eligibility(
    drive: u8,
    roots: &[PathBuf],
    min_entries: usize,
    min_dirs: usize,
    is_external: impl Fn(&Path) -> bool,
) -> std::result::Result<(), String> {
    if roots.is_empty() {
        return Err("no_roots_on_volume".to_string());
    }
    let drive_root = PathBuf::from(format!("{}:\\", (drive as char).to_ascii_uppercase()));
    if is_external(&drive_root) || roots.iter().any(|r| is_external(r)) {
        return Err("external_volume".to_string());
    }

    let user_profile = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(|v| normalize_windows_filter_path(&v.to_string_lossy()));

    for root in roots {
        let norm = normalize_windows_filter_path(&root.to_string_lossy());
        let depth = norm.bytes().filter(|&b| b == b'\\').count();
        if depth <= 1 {
            return Ok(());
        }
        if user_profile
            .as_deref()
            .is_some_and(|profile| norm.eq_ignore_ascii_case(profile))
        {
            return Ok(());
        }
    }

    if min_entries == 0 && min_dirs == 0 {
        return Ok(());
    }

    // Fast bounded breadth-first size probe for narrow deep roots.
    let mut queue: VecDeque<PathBuf> = roots
        .iter()
        .filter(|root| {
            let mut parents: Vec<_> = root.ancestors().skip(1).collect();
            parents.reverse();
            parents.into_iter().all(probe_directory)
        })
        .cloned()
        .collect();
    let mut entries_seen = 0usize;
    let mut dirs_seen = 0usize;

    while let Some(dir) = queue.pop_front() {
        if !probe_directory(&dir) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for item in rd.flatten() {
            entries_seen += 1;
            if item.file_type().is_ok_and(|ft| ft.is_dir()) {
                dirs_seen += 1;
                if dirs_seen >= min_dirs {
                    return Ok(());
                }
                queue.push_back(item.path());
            }
            if entries_seen >= min_entries {
                return Ok(());
            }
        }
    }

    Err("small_scope_standard_preferred".to_string())
}

/// Production Windows NTFS MFT provider implementing `lumen::MftVolumeProvider`.
#[derive(Clone, Debug)]
pub struct WindowsMftProvider {
    min_small_scope_entries: usize,
    min_small_scope_dirs: usize,
}

impl Default for WindowsMftProvider {
    fn default() -> Self {
        Self {
            min_small_scope_entries: DEFAULT_MIN_MFT_SCOPE_ENTRIES,
            min_small_scope_dirs: DEFAULT_MIN_MFT_SCOPE_DIRS,
        }
    }
}

impl WindowsMftProvider {
    pub fn with_small_scope_thresholds(min_entries: usize, min_dirs: usize) -> Self {
        Self {
            min_small_scope_entries: min_entries,
            min_small_scope_dirs: min_dirs,
        }
    }
}

impl MftVolumeProvider for WindowsMftProvider {
    fn probe_volume(&self, req: &MftVolumeRequest) -> std::result::Result<(), String> {
        let letter = (req.drive as char).to_ascii_uppercase();
        if !letter.is_ascii_alphabetic() {
            return Err("invalid_drive_letter".to_string());
        }
        evaluate_mft_scope_eligibility(
            letter as u8,
            &req.roots,
            self.min_small_scope_entries,
            self.min_small_scope_dirs,
            lumen::is_external_path,
        )?;
        #[cfg(windows)]
        {
            probe_mft_volume_access_windows(letter)
                .map(|_| ())
                .map_err(|(_, reason)| reason)
        }
        #[cfg(not(windows))]
        {
            Err("non_windows_platform".to_string())
        }
    }

    fn enumerate_volume_batches(
        &self,
        req: &MftVolumeRequest,
        cancel: &AtomicBool,
        on_batch: &mut dyn FnMut(Vec<MftCandidateEntry>) -> Result<()>,
    ) -> Result<MftEnumOutcome> {
        if cancel.load(Ordering::Acquire) {
            return Ok(MftEnumOutcome::Cancelled);
        }
        let letter = (req.drive as char).to_ascii_uppercase();
        if !letter.is_ascii_alphabetic() {
            return Ok(MftEnumOutcome::Fallback {
                reason: "invalid_drive_letter".to_string(),
            });
        }
        #[cfg(windows)]
        {
            enumerate_volume_batches_windows(letter, req, cancel, on_batch)
        }
        #[cfg(not(windows))]
        {
            let _ = on_batch;
            Ok(MftEnumOutcome::Fallback {
                reason: "non_windows_platform".to_string(),
            })
        }
    }
}

/// Detects fixed drives and checks read-only USN journal readability and `\\.\X:` MFT
/// enumerability independently without UAC prompts or journal modification.
pub fn detect_ntfs_volumes() -> Vec<NtfsVolumeInfo> {
    #[cfg(windows)]
    {
        detect_ntfs_volumes_windows()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Parses an `FSCTL_ENUM_USN_DATA` output buffer (`[u64 next_frn][USN_RECORD_V2/V3...]`).
pub fn parse_usn_enum_buffer(buf: &[u8]) -> Result<UsnEnumBuffer> {
    ensure!(
        buf.len() >= 8,
        "USN enumeration buffer too small ({} bytes; expected >= 8)",
        buf.len()
    );
    let next_file_reference_number =
        u64::from_le_bytes(buf[..8].try_into().expect("8-byte USN header"));
    let records = parse_usn_records(&buf[8..])?;
    Ok(UsnEnumBuffer {
        next_file_reference_number,
        records,
    })
}

/// Parses packed `USN_RECORD_V2` / `USN_RECORD_V3` structs from a raw record slice.
pub fn parse_usn_records(buf: &[u8]) -> Result<Vec<UsnRecordEntry>> {
    let mut records = Vec::new();
    let mut offset = 0usize;

    while offset < buf.len() {
        let remaining = buf.len() - offset;
        ensure!(
            remaining >= 8,
            "truncated USN record header at byte offset {offset}"
        );
        let rec = &buf[offset..];
        let record_len = read_u32_le(rec, 0)? as usize;
        ensure!(
            record_len >= 8 && record_len <= remaining,
            "invalid USN RecordLength {record_len} at offset {offset} (remaining {remaining})"
        );
        let record_slice = &rec[..record_len];
        let major_version = read_u16_le(record_slice, 4)?;

        match major_version {
            2 => records.push(parse_usn_v2(record_slice)?),
            3 => records.push(parse_usn_v3(record_slice)?),
            v if v >= 4 => {
                // Skip newer kernel record revisions while preserving forward offset alignment.
            }
            v => bail!("unsupported USN record major version {v}"),
        }

        offset += record_len;
    }

    Ok(records)
}

fn parse_usn_v2(rec: &[u8]) -> Result<UsnRecordEntry> {
    ensure!(
        rec.len() >= USN_V2_HEADER_LEN,
        "truncated USN_RECORD_V2 ({} bytes)",
        rec.len()
    );
    let file_ref = u128::from(read_u64_le(rec, 8)?);
    let parent_file_ref = u128::from(read_u64_le(rec, 16)?);
    let usn = read_i64_le(rec, 24)?;
    let timestamp = read_i64_le(rec, 32)?;
    let reason = read_u32_le(rec, 40)?;
    let file_attributes = read_u32_le(rec, 52)?;
    let name_len = read_u16_le(rec, 56)? as usize;
    let name_offset = read_u16_le(rec, 58)? as usize;
    let file_name = decode_usn_filename(rec, USN_V2_HEADER_LEN, name_offset, name_len)?;

    Ok(UsnRecordEntry {
        major_version: 2,
        file_ref,
        parent_file_ref,
        usn,
        timestamp,
        reason,
        file_attributes,
        file_name,
        flags: classify_mft_attributes(file_attributes),
    })
}

fn parse_usn_v3(rec: &[u8]) -> Result<UsnRecordEntry> {
    ensure!(
        rec.len() >= USN_V3_HEADER_LEN,
        "truncated USN_RECORD_V3 ({} bytes)",
        rec.len()
    );
    let file_ref = read_u128_le(rec, 8)?;
    let parent_file_ref = read_u128_le(rec, 24)?;
    let usn = read_i64_le(rec, 40)?;
    let timestamp = read_i64_le(rec, 48)?;
    let reason = read_u32_le(rec, 56)?;
    let file_attributes = read_u32_le(rec, 68)?;
    let name_len = read_u16_le(rec, 72)? as usize;
    let name_offset = read_u16_le(rec, 74)? as usize;
    let file_name = decode_usn_filename(rec, USN_V3_HEADER_LEN, name_offset, name_len)?;

    Ok(UsnRecordEntry {
        major_version: 3,
        file_ref,
        parent_file_ref,
        usn,
        timestamp,
        reason,
        file_attributes,
        file_name,
        flags: classify_mft_attributes(file_attributes),
    })
}

fn slice_usn_filename(
    rec: &[u8],
    min_offset: usize,
    name_offset: usize,
    name_len: usize,
) -> Result<&[u8]> {
    ensure!(
        name_offset >= min_offset,
        "USN FileNameOffset {name_offset} overlaps fixed header (< {min_offset})"
    );
    ensure!(
        name_len.is_multiple_of(2),
        "USN FileNameLength {name_len} must be even UTF-16 byte count"
    );
    let end = name_offset
        .checked_add(name_len)
        .filter(|&end| end <= rec.len())
        .ok_or_else(|| anyhow::anyhow!("USN FileName span exceeds record bounds"))?;
    Ok(&rec[name_offset..end])
}

fn decode_usn_filename(
    rec: &[u8],
    min_offset: usize,
    name_offset: usize,
    name_len: usize,
) -> Result<String> {
    let name_bytes = slice_usn_filename(rec, min_offset, name_offset, name_len)?;
    let (pairs, rem) = name_bytes.as_chunks::<2>();
    debug_assert!(rem.is_empty());
    let utf16: Vec<u16> = pairs.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    Ok(String::from_utf16_lossy(&utf16))
}

fn read_u16_le(buf: &[u8], offset: usize) -> Result<u16> {
    let slice: [u8; 2] = buf
        .get(offset..offset + 2)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| anyhow::anyhow!("out-of-bounds u16 read at {offset}"))?;
    Ok(u16::from_le_bytes(slice))
}

fn read_u32_le(buf: &[u8], offset: usize) -> Result<u32> {
    let slice: [u8; 4] = buf
        .get(offset..offset + 4)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| anyhow::anyhow!("out-of-bounds u32 read at {offset}"))?;
    Ok(u32::from_le_bytes(slice))
}

fn read_u64_le(buf: &[u8], offset: usize) -> Result<u64> {
    let slice: [u8; 8] = buf
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| anyhow::anyhow!("out-of-bounds u64 read at {offset}"))?;
    Ok(u64::from_le_bytes(slice))
}

fn read_i64_le(buf: &[u8], offset: usize) -> Result<i64> {
    let slice: [u8; 8] = buf
        .get(offset..offset + 8)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| anyhow::anyhow!("out-of-bounds i64 read at {offset}"))?;
    Ok(i64::from_le_bytes(slice))
}

fn read_u128_le(buf: &[u8], offset: usize) -> Result<u128> {
    let slice: [u8; 16] = buf
        .get(offset..offset + 16)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| anyhow::anyhow!("out-of-bounds u128 read at {offset}"))?;
    Ok(u128::from_le_bytes(slice))
}

/// Reconstructs rooted Windows paths (`X:\dir\file`) from parent FRNs with cycle & depth guards
/// using [`CompactMftGraph`].
pub fn reconstruct_mft_paths(
    drive_root: &str,
    entries: &[UsnRecordEntry],
) -> MftReconstructionResult {
    let mut graph = CompactMftGraph::new();
    let mut refs_for_valid_nodes: Vec<(u128, u128)> = Vec::with_capacity(entries.len());
    for entry in entries {
        let mut utf16_bytes = Vec::with_capacity(entry.file_name.len() * 2);
        for unit in entry.file_name.encode_utf16() {
            utf16_bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let before = graph.node_count();
        let _ = graph.push_record_utf16(
            entry.file_ref,
            entry.parent_file_ref,
            entry.file_attributes,
            &utf16_bytes,
        );
        if graph.node_count() > before {
            refs_for_valid_nodes.push((entry.file_ref, entry.parent_file_ref));
        }
    }

    let root_prefix = drive_root.trim().trim_end_matches(['\\', '/']);
    let mut dir_states = vec![DirResolveState::Unresolved; graph.frn_values.len()];
    let mut chain = Vec::with_capacity(32);
    let mut out = Vec::with_capacity(graph.nodes.len());
    let mut skipped_cyclic_or_deep = graph.skipped_invalid_at_ingest;
    let mut incomplete_in_scope = false;

    for (idx, &node) in graph.nodes.iter().enumerate() {
        let state = graph.resolve_dir_state(
            node.parent_frn_id,
            root_prefix,
            &[],
            true,
            None,
            &mut dir_states,
            &mut chain,
            &mut incomplete_in_scope,
        );
        let full_path = match state {
            DirResolveState::Invalid | DirResolveState::Outside => {
                skipped_cyclic_or_deep += 1;
                continue;
            }
            DirResolveState::Root => {
                let name = graph.decode_node_name(node);
                format!("{root_prefix}\\{name}")
            }
            DirResolveState::Inside(parent) | DirResolveState::Ancestor(parent) => {
                let name = graph.decode_node_name(node);
                format!("{parent}\\{name}")
            }
            DirResolveState::Unresolved => unreachable!(),
        };
        let file_name = graph.decode_node_name(node);
        let (file_ref, parent_file_ref) = refs_for_valid_nodes[idx];
        out.push(MftIndexedEntry {
            path: full_path,
            file_name,
            file_ref,
            parent_file_ref,
            file_attributes: node.file_attributes,
            is_directory: node.is_directory(),
            is_cloud_placeholder: node.is_cloud_placeholder(),
            is_reparse_point: node.is_reparse_point(),
        });
    }

    MftReconstructionResult {
        entries: out,
        skipped_cyclic_or_deep,
    }
}

fn parse_drive_letter(drive_root: &str) -> Result<char> {
    let trimmed = drive_root.trim();
    let bytes = trimmed.as_bytes();
    ensure!(
        bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':',
        "invalid Windows drive root '{drive_root}'"
    );
    if bytes.len() > 2 {
        ensure!(
            bytes.len() == 3 && (bytes[2] == b'\\' || bytes[2] == b'/'),
            "invalid Windows drive root '{drive_root}'"
        );
    }
    Ok((bytes[0] as char).to_ascii_uppercase())
}

/// Enumerates NTFS USN/MFT records on `drive_root` when already accessible without elevation,
/// gracefully returning [`MftScanOutcome::FallbackToStandard`] on permission denial or non-NTFS.
pub fn enumerate_ntfs_mft(drive_root: &str, cancel: &AtomicBool) -> MftScanOutcome {
    if cancel.load(Ordering::Acquire) {
        return MftScanOutcome::Cancelled;
    }

    let letter = match parse_drive_letter(drive_root) {
        Ok(ch) => ch,
        Err(err) => {
            return MftScanOutcome::FallbackToStandard {
                reason: err.to_string(),
            };
        }
    };

    #[cfg(windows)]
    {
        enumerate_ntfs_mft_windows(letter, cancel)
    }

    #[cfg(not(windows))]
    {
        let _ = letter;
        MftScanOutcome::FallbackToStandard {
            reason: "NTFS MFT enumeration is only supported on Windows".to_string(),
        }
    }
}

#[cfg(windows)]
const DRIVE_FIXED: u32 = 3;
#[cfg(windows)]
const FSCTL_ENUM_USN_DATA: u32 = 590_003;
#[cfg(windows)]
const FSCTL_QUERY_USN_JOURNAL: u32 = 590_068;
#[cfg(windows)]
const ERROR_JOURNAL_DELETE_IN_PROGRESS_CODE: u32 = 1178;
#[cfg(windows)]
const ERROR_JOURNAL_NOT_ACTIVE_CODE: u32 = 1179;
#[cfg(windows)]
const FILE_ID_INFO_CLASS: i32 = 18;

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct UsnJournalDataV0 {
    usn_journal_id: u64,
    first_usn: i64,
    next_usn: i64,
    lowest_valid_usn: i64,
    max_usn: i64,
    maximum_size: u64,
    allocation_delta: u64,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct MftEnumDataV0 {
    start_file_reference_number: u64,
    low_usn: i64,
    high_usn: i64,
}

#[cfg(windows)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileIdInfo {
    volume_serial_number: u64,
    file_id: [u8; 16],
}

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn K32GetProcessMemoryInfo(
        process: *mut core::ffi::c_void,
        ppsmem_counters: *mut ProcessMemoryCounters,
        cb: u32,
    ) -> i32;
    fn GetFileInformationByHandleEx(
        h_file: *mut core::ffi::c_void,
        file_information_class: i32,
        lp_file_information: *mut core::ffi::c_void,
        dw_buffer_size: u32,
    ) -> i32;
}

#[cfg(windows)]
fn current_peak_working_set_bytes() -> u64 {
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess().0,
            &raw mut counters,
            std::mem::size_of::<ProcessMemoryCounters>() as u32,
        )
    };
    if ok != 0 {
        counters.peak_working_set_size as u64
    } else {
        0
    }
}

#[cfg(windows)]
struct HandleGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn decode_wide_z(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end]).trim().to_string()
}

#[cfg(windows)]
fn open_volume_read_only(
    letter: char,
) -> std::result::Result<HandleGuard, (MftAccessState, String)> {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, GENERIC_READ};
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows_core::{HRESULT, PCWSTR};

    let device = format!("\\\\.\\{letter}:");
    let device_w = to_wide_null(&device);
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    match unsafe {
        CreateFileW(
            PCWSTR::from_raw(device_w.as_ptr()),
            GENERIC_READ.0,
            share,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    } {
        Ok(handle) => Ok(HandleGuard(handle)),
        Err(err) => {
            if err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) {
                Err((
                    MftAccessState::RequiresElevation,
                    "mft_access_denied".to_string(),
                ))
            } else {
                Err((
                    MftAccessState::Unavailable,
                    format!("volume_open_failed:0x{:08x}", err.code().0 as u32),
                ))
            }
        }
    }
}

#[cfg(windows)]
fn query_usn_journal_readonly(
    handle: windows::Win32::Foundation::HANDLE,
) -> std::result::Result<UsnJournalDataV0, (MftAccessState, String)> {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows_core::HRESULT;

    let mut journal = UsnJournalDataV0::default();
    let mut returned: u32 = 0;
    match unsafe {
        DeviceIoControl(
            handle,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some((&raw mut journal).cast()),
            std::mem::size_of::<UsnJournalDataV0>() as u32,
            Some(&raw mut returned),
            None,
        )
    } {
        Ok(()) => {
            if journal.usn_journal_id == 0 || journal.next_usn < 0 {
                Err((
                    MftAccessState::Unavailable,
                    "usn_journal_invalid_state".to_string(),
                ))
            } else {
                Ok(journal)
            }
        }
        Err(err) => {
            let code = err.code();
            if code == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) {
                Err((
                    MftAccessState::RequiresElevation,
                    "mft_access_denied".to_string(),
                ))
            } else if code == HRESULT::from_win32(ERROR_JOURNAL_NOT_ACTIVE_CODE)
                || code == HRESULT::from_win32(ERROR_JOURNAL_DELETE_IN_PROGRESS_CODE)
            {
                Err((
                    MftAccessState::Unavailable,
                    "usn_journal_inactive".to_string(),
                ))
            } else {
                Err((
                    MftAccessState::Unavailable,
                    format!("usn_query_failed:0x{:08x}", code.0 as u32),
                ))
            }
        }
    }
}

#[cfg(windows)]
const FILE_READ_ATTRIBUTES_MASK: u32 = 0x0000_0080;

/// Checks whether unprivileged read-only USN journal query succeeds on `X:\`.
/// Explicitly separated from MFT enumerability!
#[cfg(windows)]
fn probe_unprivileged_usn_readable_windows(letter: char) -> bool {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_core::PCWSTR;

    let root = format!("{letter}:\\");
    let root_w = to_wide_null(&root);
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_NO_RECALL;
    for access in [FILE_READ_ATTRIBUTES_MASK, 0] {
        if let Ok(handle) = unsafe {
            CreateFileW(
                PCWSTR::from_raw(root_w.as_ptr()),
                access,
                share,
                None,
                OPEN_EXISTING,
                flags,
                None,
            )
        } {
            let guard = HandleGuard(handle);
            if query_usn_journal_readonly(guard.0).is_ok() {
                return true;
            }
        }
    }
    false
}

/// Queries the exact NTFS root directory (`X:\`) FRN so orphan records with deleted parents
/// are never mis-rooted onto `X:\`.
#[cfg(windows)]
fn query_volume_root_frn_windows(letter: char) -> Option<u128> {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_NO_RECALL, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_core::PCWSTR;

    let root = format!("{letter}:\\");
    let root_w = to_wide_null(&root);
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    let handle = unsafe {
        CreateFileW(
            PCWSTR::from_raw(root_w.as_ptr()),
            FILE_READ_ATTRIBUTES_MASK,
            share,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_NO_RECALL,
            None,
        )
    }
    .ok()?;
    let guard = HandleGuard(handle);
    let mut info = FileIdInfo::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            guard.0.0,
            FILE_ID_INFO_CLASS,
            (&raw mut info).cast(),
            std::mem::size_of::<FileIdInfo>() as u32,
        )
    };
    (ok != 0).then(|| u128::from_le_bytes(info.file_id))
}

/// Performs a genuine read-only MFT enumerability probe (never UAC, never modifies USN journal):
/// requires `\\.\X:` open + active USN journal + 1-page `FSCTL_ENUM_USN_DATA` authorization.
#[cfg(windows)]
fn probe_mft_volume_access_windows(
    letter: char,
) -> std::result::Result<(HandleGuard, UsnJournalDataV0), (MftAccessState, String)> {
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_HANDLE_EOF};
    use windows::Win32::System::IO::DeviceIoControl;
    use windows_core::HRESULT;

    let (_, filesystem) =
        query_fixed_volume_info(letter).map_err(|reason| (MftAccessState::Unavailable, reason))?;
    if !filesystem.eq_ignore_ascii_case("NTFS") {
        return Err((MftAccessState::NotNtfs, "not_ntfs".to_string()));
    }
    let volume = open_volume_read_only(letter)?;
    let journal = query_usn_journal_readonly(volume.0)?;

    // Single read-only probe page to confirm the kernel actually permits FSCTL_ENUM_USN_DATA.
    let probe_in = MftEnumDataV0 {
        start_file_reference_number: 0,
        low_usn: 0,
        high_usn: journal.next_usn,
    };
    let mut probe_buf = vec![0u8; 64 * 1024];
    let mut bytes_returned: u32 = 0;
    let res = unsafe {
        DeviceIoControl(
            volume.0,
            FSCTL_ENUM_USN_DATA,
            Some((&raw const probe_in).cast()),
            std::mem::size_of::<MftEnumDataV0>() as u32,
            Some(probe_buf.as_mut_ptr().cast()),
            probe_buf.len() as u32,
            Some(&raw mut bytes_returned),
            None,
        )
    };
    match res {
        Ok(()) => Ok((volume, journal)),
        Err(err) if err.code() == HRESULT::from_win32(ERROR_HANDLE_EOF.0) => Ok((volume, journal)),
        Err(err) if err.code() == HRESULT::from_win32(ERROR_ACCESS_DENIED.0) => Err((
            MftAccessState::RequiresElevation,
            "mft_access_denied".to_string(),
        )),
        Err(err) => Err((
            MftAccessState::Unavailable,
            format!("mft_enum_probe_failed:0x{:08x}", err.code().0 as u32),
        )),
    }
}

#[cfg(windows)]
fn query_fixed_volume_info(letter: char) -> std::result::Result<(String, String), String> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeInformationW};
    use windows_core::PCWSTR;

    let root = format!("{letter}:\\");
    let root_w = to_wide_null(&root);
    let drive_type = unsafe { GetDriveTypeW(PCWSTR::from_raw(root_w.as_ptr())) };
    if drive_type != DRIVE_FIXED {
        return Err(format!("not_fixed_drive:{drive_type}"));
    }

    let mut vol_label_w = [0u16; 260];
    let mut fs_name_w = [0u16; 64];
    unsafe {
        GetVolumeInformationW(
            PCWSTR::from_raw(root_w.as_ptr()),
            Some(&mut vol_label_w),
            None,
            None,
            None,
            Some(&mut fs_name_w),
        )
    }
    .map_err(|err| format!("volume_info_failed:0x{:08x}", err.code().0 as u32))?;

    Ok((decode_wide_z(&vol_label_w), decode_wide_z(&fs_name_w)))
}

#[cfg(windows)]
fn detect_ntfs_volumes_windows() -> Vec<NtfsVolumeInfo> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows_core::PCWSTR;

    let mask = unsafe { GetLogicalDrives() };
    let mut volumes = Vec::new();

    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = (b'A' + bit) as char;
        let drive_letter = format!("{letter}:");
        let root_path = format!("{letter}:\\");
        let root_w = to_wide_null(&root_path);
        if unsafe { GetDriveTypeW(PCWSTR::from_raw(root_w.as_ptr())) } != DRIVE_FIXED {
            continue;
        }
        let is_external = lumen::is_external_path(Path::new(&root_path));

        let (volume_label, filesystem) = match query_fixed_volume_info(letter) {
            Ok(info) => info,
            Err(reason) => {
                volumes.push(NtfsVolumeInfo {
                    drive_letter,
                    root_path,
                    volume_label: String::new(),
                    filesystem: String::new(),
                    mft_accessible: false,
                    usn_journal_readable: false,
                    access_state: MftAccessState::Unavailable,
                    fallback_reason: Some(reason),
                    is_external,
                });
                continue;
            }
        };

        if !filesystem.eq_ignore_ascii_case("NTFS") {
            volumes.push(NtfsVolumeInfo {
                drive_letter,
                root_path,
                volume_label,
                filesystem: filesystem.clone(),
                mft_accessible: false,
                usn_journal_readable: false,
                access_state: MftAccessState::NotNtfs,
                fallback_reason: Some("not_ntfs".to_string()),
                is_external,
            });
            continue;
        }

        if is_external {
            volumes.push(NtfsVolumeInfo {
                drive_letter,
                root_path,
                volume_label,
                filesystem,
                mft_accessible: false,
                usn_journal_readable: false,
                access_state: MftAccessState::Unavailable,
                fallback_reason: Some("external_volume".to_string()),
                is_external: true,
            });
            continue;
        }

        let usn_journal_readable = probe_unprivileged_usn_readable_windows(letter);
        match probe_mft_volume_access_windows(letter) {
            Ok(_) => volumes.push(NtfsVolumeInfo {
                drive_letter,
                root_path,
                volume_label,
                filesystem,
                mft_accessible: true,
                usn_journal_readable: true,
                access_state: MftAccessState::Available,
                fallback_reason: None,
                is_external: false,
            }),
            Err((access_state, reason)) => volumes.push(NtfsVolumeInfo {
                drive_letter,
                root_path,
                volume_label,
                filesystem,
                mft_accessible: false,
                usn_journal_readable,
                access_state,
                fallback_reason: Some(reason),
                is_external: false,
            }),
        }
    }

    volumes
}

#[cfg(windows)]
fn enumerate_volume_batches_windows(
    letter: char,
    req: &MftVolumeRequest,
    cancel: &AtomicBool,
    on_batch: &mut dyn FnMut(Vec<MftCandidateEntry>) -> Result<()>,
) -> Result<MftEnumOutcome> {
    use windows::Win32::Foundation::ERROR_HANDLE_EOF;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows_core::HRESULT;

    let root_path = format!("{letter}:\\");
    let (volume, journal) = match probe_mft_volume_access_windows(letter) {
        Ok(pair) => pair,
        Err((_, reason)) => return Ok(MftEnumOutcome::Fallback { reason }),
    };
    if let Some(expected_id) = req.expected_journal_id
        && journal.usn_journal_id != expected_id
    {
        return Ok(MftEnumOutcome::Fallback {
            reason: "journal_id_mismatch".to_string(),
        });
    }
    let high_usn = req.high_usn.unwrap_or(journal.next_usn);
    if high_usn < 0 || high_usn > journal.next_usn {
        return Ok(MftEnumOutcome::Fallback {
            reason: "invalid_baseline_usn".to_string(),
        });
    }

    let known_root_frn = query_volume_root_frn_windows(letter);
    let mut enum_data = MftEnumDataV0 {
        start_file_reference_number: 0,
        low_usn: 0,
        high_usn,
    };
    let mut buffer = vec![0u8; 256 * 1024];
    let mut graph = CompactMftGraph::for_directory_scan();
    let eof_hr = HRESULT::from_win32(ERROR_HANDLE_EOF.0);

    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(MftEnumOutcome::Cancelled);
        }
        let mut bytes_returned: u32 = 0;
        let res = unsafe {
            DeviceIoControl(
                volume.0,
                FSCTL_ENUM_USN_DATA,
                Some((&raw const enum_data).cast()),
                std::mem::size_of::<MftEnumDataV0>() as u32,
                Some(buffer.as_mut_ptr().cast()),
                buffer.len() as u32,
                Some(&raw mut bytes_returned),
                None,
            )
        };
        if let Err(err) = res {
            if err.code() == eof_hr {
                break;
            }
            return Ok(MftEnumOutcome::Fallback {
                reason: format!("mft_enum_failed:0x{:08x}", err.code().0 as u32),
            });
        }

        let used = bytes_returned as usize;
        if used < 8 || used > buffer.len() {
            return Ok(MftEnumOutcome::Fallback {
                reason: "mft_short_or_oversized_page".to_string(),
            });
        }
        enum_data.start_file_reference_number = match graph.advance_page(
            &buffer[..used],
            enum_data.start_file_reference_number,
            GRAPH_BUDGET,
        ) {
            Ok(next) => next,
            Err(reason) => {
                return Ok(MftEnumOutcome::Fallback {
                    reason: reason.into(),
                });
            }
        };
    }

    // Dense IDs and parent indices suffice after ingestion.
    drop(std::mem::take(&mut graph.frn_to_id));
    drop(buffer);
    drop(volume);

    let peak_working_set_bytes = current_peak_working_set_bytes();
    let norm_scope_roots: Vec<String> = req
        .roots
        .iter()
        .map(|r| normalize_windows_filter_path(&r.to_string_lossy()))
        .collect();
    let mut seen_scope_roots = vec![false; norm_scope_roots.len()];
    let emit_stats = graph.emit_batches(
        &root_path,
        &req.roots,
        known_root_frn,
        MFT_STREAM_BATCH_SIZE,
        cancel,
        &mut |batch| {
            mark_seen_scope_roots(&batch, &norm_scope_roots, &mut seen_scope_roots);
            on_batch(batch)
        },
    )?;
    drop(graph);

    if emit_stats.cancelled || cancel.load(Ordering::Acquire) {
        return Ok(MftEnumOutcome::Cancelled);
    }

    if should_fallback_incomplete_mft_paths(
        &emit_stats,
        &root_path,
        &req.roots,
        &norm_scope_roots,
        &seen_scope_roots,
        probe_directory,
    ) {
        // An in-scope ancestor chain could not be reconstructed in the MFT graph.
        // Fall back rather than retiring existing rows or advancing a checkpoint.
        return Ok(MftEnumOutcome::Fallback {
            reason: "mft_incomplete_paths".into(),
        });
    }

    Ok(MftEnumOutcome::Completed(MftEnumSummary {
        enumerated: emit_stats.enumerated,
        skipped_cyclic_or_deep: emit_stats.skipped_cyclic_or_deep,
        peak_working_set_bytes: peak_working_set_bytes.max(current_peak_working_set_bytes()),
        journal_id: journal.usn_journal_id,
        baseline_usn: high_usn,
    }))
}

#[cfg(windows)]
fn enumerate_ntfs_mft_windows(letter: char, cancel: &AtomicBool) -> MftScanOutcome {
    let root_path = format!("{letter}:\\");
    let req = MftVolumeRequest {
        drive: letter as u8,
        roots: vec![PathBuf::from(&root_path)],
        expected_journal_id: None,
        high_usn: None,
    };
    let mut entries = Vec::new();
    match enumerate_volume_batches_windows(letter, &req, cancel, &mut |batch| {
        for item in batch {
            let file_name = item
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            entries.push(MftIndexedEntry {
                path: item.path.to_string_lossy().into_owned(),
                file_name,
                file_ref: 0,
                parent_file_ref: 0,
                file_attributes: item.file_attributes,
                is_directory: item.is_directory,
                is_cloud_placeholder: item.is_cloud_placeholder,
                is_reparse_point: item.is_reparse_point,
            });
        }
        Ok(())
    }) {
        Ok(MftEnumOutcome::Completed(summary)) => MftScanOutcome::Completed {
            drive_root: root_path,
            entries,
            usn_journal_id: summary.journal_id,
            next_usn: summary.baseline_usn,
            total_raw_records: summary.enumerated as usize,
            skipped_cyclic_or_deep: summary.skipped_cyclic_or_deep as usize,
        },
        Ok(MftEnumOutcome::Cancelled) => MftScanOutcome::Cancelled,
        Ok(MftEnumOutcome::Fallback { reason }) => MftScanOutcome::FallbackToStandard { reason },
        Err(err) => MftScanOutcome::FallbackToStandard {
            reason: err.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_usn_v2_record(
        file_ref: u64,
        parent_ref: u64,
        file_attributes: u32,
        name: &str,
    ) -> Vec<u8> {
        let name_utf16: Vec<u16> = name.encode_utf16().collect();
        let name_bytes_len = name_utf16.len() * 2;
        let raw_len = USN_V2_HEADER_LEN + name_bytes_len;
        let record_len = raw_len.div_ceil(8) * 8;
        let mut rec = vec![0u8; record_len];
        rec[0..4].copy_from_slice(&(record_len as u32).to_le_bytes());
        rec[4..6].copy_from_slice(&2u16.to_le_bytes());
        rec[6..8].copy_from_slice(&0u16.to_le_bytes());
        rec[8..16].copy_from_slice(&file_ref.to_le_bytes());
        rec[16..24].copy_from_slice(&parent_ref.to_le_bytes());
        rec[24..32].copy_from_slice(&42i64.to_le_bytes());
        rec[32..40].copy_from_slice(&1000i64.to_le_bytes());
        rec[40..44].copy_from_slice(&1u32.to_le_bytes());
        rec[52..56].copy_from_slice(&file_attributes.to_le_bytes());
        rec[56..58].copy_from_slice(&(name_bytes_len as u16).to_le_bytes());
        rec[58..60].copy_from_slice(&(USN_V2_HEADER_LEN as u16).to_le_bytes());
        for (i, unit) in name_utf16.iter().enumerate() {
            let pos = USN_V2_HEADER_LEN + i * 2;
            rec[pos..pos + 2].copy_from_slice(&unit.to_le_bytes());
        }
        rec
    }

    fn encode_usn_v3_record(
        file_ref: u128,
        parent_ref: u128,
        file_attributes: u32,
        name: &str,
    ) -> Vec<u8> {
        let name_utf16: Vec<u16> = name.encode_utf16().collect();
        let name_bytes_len = name_utf16.len() * 2;
        let raw_len = USN_V3_HEADER_LEN + name_bytes_len;
        let record_len = raw_len.div_ceil(8) * 8;
        let mut rec = vec![0u8; record_len];
        rec[0..4].copy_from_slice(&(record_len as u32).to_le_bytes());
        rec[4..6].copy_from_slice(&3u16.to_le_bytes());
        rec[6..8].copy_from_slice(&0u16.to_le_bytes());
        rec[8..24].copy_from_slice(&file_ref.to_le_bytes());
        rec[24..40].copy_from_slice(&parent_ref.to_le_bytes());
        rec[40..48].copy_from_slice(&99i64.to_le_bytes());
        rec[48..56].copy_from_slice(&2000i64.to_le_bytes());
        rec[56..60].copy_from_slice(&2u32.to_le_bytes());
        rec[68..72].copy_from_slice(&file_attributes.to_le_bytes());
        rec[72..74].copy_from_slice(&(name_bytes_len as u16).to_le_bytes());
        rec[74..76].copy_from_slice(&(USN_V3_HEADER_LEN as u16).to_le_bytes());
        for (i, unit) in name_utf16.iter().enumerate() {
            let pos = USN_V3_HEADER_LEN + i * 2;
            rec[pos..pos + 2].copy_from_slice(&unit.to_le_bytes());
        }
        rec
    }

    #[test]
    fn compact_frn_node_layout_stays_16_bytes() {
        assert_eq!(std::mem::size_of::<FrnNode>(), 16);
    }

    #[test]
    fn parse_usn_enum_buffer_decodes_v2_and_v3_records_and_placeholder_tags() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&0x1234_5678u64.to_le_bytes());
        buf.extend_from_slice(&encode_usn_v2_record(
            10,
            5,
            FILE_ATTRIBUTE_DIRECTORY,
            "OneDrive",
        ));
        buf.extend_from_slice(&encode_usn_v3_record(
            0xAABB_CCDD_EEFF_0011_0000_0000_0000_0020,
            10,
            FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            "云端文档.docx",
        ));
        buf.extend_from_slice(&encode_usn_v2_record(
            30,
            10,
            FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN,
            "deferred.pdf",
        ));

        let parsed = parse_usn_enum_buffer(&buf).expect("valid V2+V3 USN buffer");
        assert_eq!(parsed.next_file_reference_number, 0x1234_5678);
        assert_eq!(parsed.records.len(), 3);

        assert_eq!(parsed.records[0].major_version, 2);
        assert_eq!(parsed.records[0].file_name, "OneDrive");
        assert!(parsed.records[0].flags.is_directory);
        assert!(!parsed.records[0].flags.is_cloud_placeholder);

        assert_eq!(parsed.records[1].major_version, 3);
        assert_eq!(parsed.records[1].file_name, "云端文档.docx");
        assert!(parsed.records[1].flags.is_cloud_placeholder);
        assert!(parsed.records[1].flags.is_reparse_point);
        assert!(!parsed.records[1].flags.is_directory);

        assert!(parsed.records[2].flags.is_cloud_placeholder);
        assert!(!parsed.records[2].flags.is_reparse_point);
    }

    #[test]
    fn compact_graph_handles_out_of_order_v2_v3_seq_hardlinks_cycles_scoping_and_cancel() {
        // V2 FRN with non-zero sequence number in high 16 bits, and V3 FRN with full 128-bit seq!
        let dir_users_v2: u64 = (0x0007_u64 << 48) | 100;
        let dir_alice_v3: u128 = 0x1122_3344_5566_7788_0003_0000_0000_0200;
        let dir_bob_v2: u64 = (0x0002_u64 << 48) | 100; // SAME 48-bit index as dir_users_v2, DIFFERENT seq!
        let hardlink_file_v3: u128 = 0xDEAD_BEEF_0000_0001_0000_0000_0000_0999;

        let mut page1 = Vec::new();
        page1.extend_from_slice(&500u64.to_le_bytes());
        // Emit children BEFORE parents (out-of-order parent chain).
        page1.extend_from_slice(&encode_usn_v3_record(
            hardlink_file_v3,
            dir_alice_v3,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            "shared_a.txt",
        ));
        page1.extend_from_slice(&encode_usn_v3_record(
            hardlink_file_v3,
            dir_alice_v3,
            0,
            "shared_b.txt",
        ));
        // File inside Bob (different seq number, must NOT collide with Users!).
        page1.extend_from_slice(&encode_usn_v2_record(300, dir_bob_v2, 0, "outside.txt"));
        // Cycle 900 <-> 901 + self-loop 902 -> 902.
        page1.extend_from_slice(&encode_usn_v2_record(
            900,
            901,
            FILE_ATTRIBUTE_DIRECTORY,
            "c1",
        ));
        page1.extend_from_slice(&encode_usn_v2_record(
            901,
            900,
            FILE_ATTRIBUTE_DIRECTORY,
            "c2",
        ));
        page1.extend_from_slice(&encode_usn_v2_record(
            902,
            902,
            FILE_ATTRIBUTE_DIRECTORY,
            "self",
        ));

        let mut page2 = Vec::new();
        page2.extend_from_slice(&999u64.to_le_bytes());
        // Parents arrive in page 2!
        page2.extend_from_slice(&encode_usn_v3_record(
            dir_alice_v3,
            u128::from(dir_users_v2),
            FILE_ATTRIBUTE_DIRECTORY,
            "Alice",
        ));
        page2.extend_from_slice(&encode_usn_v2_record(
            dir_users_v2,
            5,
            FILE_ATTRIBUTE_DIRECTORY,
            "Users",
        ));
        page2.extend_from_slice(&encode_usn_v2_record(
            dir_bob_v2,
            5,
            FILE_ATTRIBUTE_DIRECTORY,
            "Bob",
        ));

        let mut graph = CompactMftGraph::new();
        let (next1, count1) = graph.ingest_enum_page(&page1).unwrap();
        assert_eq!(next1, 500);
        assert_eq!(count1, 6);
        let (next2, count2) = graph.ingest_enum_page(&page2).unwrap();
        assert_eq!(next2, 999);
        assert_eq!(count2, 3);

        // Stream scoped strictly to C:\Users\Alice with batch_size=2.
        let active = AtomicBool::new(false);
        let mut batches = Vec::new();
        let stats = graph
            .emit_batches(
                "C:\\",
                &[PathBuf::from(r"C:\Users\Alice")],
                Some(5),
                2,
                &active,
                &mut |batch| {
                    batches.push(batch);
                    Ok(())
                },
            )
            .unwrap();
        assert!(!stats.cancelled);
        assert_eq!(stats.skipped_cyclic_or_deep, 3);
        let all_paths: Vec<String> = batches
            .iter()
            .flatten()
            .map(|e| e.path.to_string_lossy().into_owned())
            .collect();
        assert!(all_paths.contains(&r"C:\Users\Alice".to_string()));
        assert!(all_paths.contains(&r"C:\Users\Alice\shared_a.txt".to_string()));
        assert!(all_paths.contains(&r"C:\Users\Alice\shared_b.txt".to_string()));
        assert!(
            !all_paths
                .iter()
                .any(|p| p.contains("Bob") || p.contains("outside.txt")),
            "directories outside scope must be pruned without leaking: {all_paths:?}"
        );
        assert!(
            batches.iter().all(|b| b.len() <= 2),
            "streaming batches must respect configured batch size"
        );

        // Cancellation stops immediately.
        let cancelled = AtomicBool::new(true);
        let mut called = 0usize;
        let c_stats = graph
            .emit_batches("C:\\", &[], Some(5), 2, &cancelled, &mut |_| {
                called += 1;
                Ok(())
            })
            .unwrap();
        assert!(c_stats.cancelled);
        assert_eq!(called, 0);
    }

    #[test]
    fn parse_usn_enum_buffer_rejects_corrupt_or_truncated_records() {
        assert!(parse_usn_enum_buffer(&[1, 2, 3]).is_err());

        let mut bad_len = vec![0u8; 8 + 16];
        bad_len[8..12].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse_usn_enum_buffer(&bad_len).is_err());
        assert!(CompactMftGraph::new().ingest_enum_page(&bad_len).is_err());

        let mut bad_ver = vec![0u8; 8 + 64];
        bad_ver[8..12].copy_from_slice(&64u32.to_le_bytes());
        bad_ver[12..14].copy_from_slice(&1u16.to_le_bytes());
        assert!(parse_usn_enum_buffer(&bad_ver).is_err());
        assert!(CompactMftGraph::new().ingest_enum_page(&bad_ver).is_err());

        // Odd UTF-16 byte length must be rejected.
        let mut odd_name = vec![0u8; 8 + 64];
        odd_name[8..12].copy_from_slice(&64u32.to_le_bytes());
        odd_name[12..14].copy_from_slice(&2u16.to_le_bytes());
        odd_name[8 + 56..8 + 58].copy_from_slice(&3u16.to_le_bytes());
        odd_name[8 + 58..8 + 60].copy_from_slice(&60u16.to_le_bytes());
        assert!(parse_usn_enum_buffer(&odd_name).is_err());
        assert!(CompactMftGraph::new().ingest_enum_page(&odd_name).is_err());

        // Unknown v4+ records are skipped safely without breaking adjacent V2 records.
        let mut v4_plus_v2 = Vec::new();
        v4_plus_v2.extend_from_slice(&1u64.to_le_bytes());
        let mut v4_rec = vec![0u8; 16];
        v4_rec[0..4].copy_from_slice(&16u32.to_le_bytes());
        v4_rec[4..6].copy_from_slice(&4u16.to_le_bytes());
        v4_plus_v2.extend_from_slice(&v4_rec);
        v4_plus_v2.extend_from_slice(&encode_usn_v2_record(77, 5, 0, "after_v4.txt"));
        let mixed = parse_usn_enum_buffer(&v4_plus_v2).expect("v4 skipped cleanly");
        assert_eq!(mixed.records.len(), 1);
        assert_eq!(mixed.records[0].file_name, "after_v4.txt");
    }

    #[test]
    fn reconstruct_mft_paths_handles_hierarchy_cycles_and_depth_cap() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&0u64.to_le_bytes());
        // Valid hierarchy: C:\Users\Alice\notes.txt
        buf.extend_from_slice(&encode_usn_v2_record(
            10,
            5,
            FILE_ATTRIBUTE_DIRECTORY,
            "Users",
        ));
        buf.extend_from_slice(&encode_usn_v2_record(
            11,
            10,
            FILE_ATTRIBUTE_DIRECTORY,
            "Alice",
        ));
        buf.extend_from_slice(&encode_usn_v2_record(
            12,
            11,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            "notes.txt",
        ));
        // Mutual 2-cycle: 100 <-> 101
        buf.extend_from_slice(&encode_usn_v2_record(
            100,
            101,
            FILE_ATTRIBUTE_DIRECTORY,
            "cycle_a",
        ));
        buf.extend_from_slice(&encode_usn_v2_record(
            101,
            100,
            FILE_ATTRIBUTE_DIRECTORY,
            "cycle_b",
        ));
        // Self-cycle: 200 -> 200
        buf.extend_from_slice(&encode_usn_v2_record(
            200,
            200,
            FILE_ATTRIBUTE_DIRECTORY,
            "self_loop",
        ));

        let parsed = parse_usn_enum_buffer(&buf).unwrap();
        let res = reconstruct_mft_paths("C:\\", &parsed.records);
        assert_eq!(res.skipped_cyclic_or_deep, 3);
        assert_eq!(res.entries.len(), 3);
        assert_eq!(res.entries[0].path, "C:\\Users");
        assert_eq!(res.entries[1].path, "C:\\Users\\Alice");
        assert_eq!(res.entries[2].path, "C:\\Users\\Alice\\notes.txt");
        assert!(res.entries[2].is_cloud_placeholder);

        // Chain deeper than MAX_MFT_PATH_DEPTH is safely terminated and skipped.
        let mut deep_entries = Vec::new();
        let chain_len = (MAX_MFT_PATH_DEPTH + 10) as u128;
        for i in 1..=chain_len {
            deep_entries.push(UsnRecordEntry {
                major_version: 2,
                file_ref: 1000 + i,
                parent_file_ref: if i == 1 { 5 } else { 1000 + i - 1 },
                usn: i as i64,
                timestamp: 0,
                reason: 0,
                file_attributes: FILE_ATTRIBUTE_DIRECTORY,
                file_name: format!("d{i}"),
                flags: classify_mft_attributes(FILE_ATTRIBUTE_DIRECTORY),
            });
        }
        let deep_res = reconstruct_mft_paths("D:\\", &deep_entries);
        assert!(deep_res.skipped_cyclic_or_deep >= 10);
        assert_eq!(deep_res.entries.len(), MAX_MFT_PATH_DEPTH);
    }

    #[test]
    fn small_scope_threshold_and_external_boundary_guard_mft_selection() {
        // Drive root and top-level directory are eligible immediately.
        assert!(
            evaluate_mft_scope_eligibility(b'D', &[PathBuf::from(r"D:\")], 2000, 64, |_| false)
                .is_ok()
        );
        assert!(
            evaluate_mft_scope_eligibility(
                b'D',
                &[PathBuf::from(r"D:\Projects")],
                2000,
                64,
                |_| false
            )
            .is_ok()
        );

        // External volume is always rejected to keep external catalog boundary intact.
        assert_eq!(
            evaluate_mft_scope_eligibility(b'E', &[PathBuf::from(r"E:\")], 2000, 64, |_| true),
            Err("external_volume".to_string())
        );

        // Tiny deep folder stays on standard walk below threshold.
        let tmp = std::env::temp_dir().join(format!(
            "lumen-mft-small-scope-{}-a/b/c",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("tiny.txt"), "hi").unwrap();
        assert_eq!(
            evaluate_mft_scope_eligibility(b'C', std::slice::from_ref(&tmp), 10, 5, |_| false),
            Err("small_scope_standard_preferred".to_string())
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn enumerate_ntfs_mft_respects_cancellation_and_falls_back_gracefully() {
        let cancelled = AtomicBool::new(true);
        assert_eq!(
            enumerate_ntfs_mft("C:\\", &cancelled),
            MftScanOutcome::Cancelled
        );

        let active = AtomicBool::new(false);
        let invalid = enumerate_ntfs_mft("invalid-root", &active);
        assert!(matches!(invalid, MftScanOutcome::FallbackToStandard { .. }));

        #[cfg(not(windows))]
        {
            assert!(detect_ntfs_volumes().is_empty());
            assert!(matches!(
                enumerate_ntfs_mft("C:\\", &active),
                MftScanOutcome::FallbackToStandard { .. }
            ));
        }

        #[cfg(windows)]
        {
            // Probing fixed volumes must never elevate or panic.
            let vols = detect_ntfs_volumes();
            for vol in vols {
                assert!(!vol.drive_letter.is_empty());
                assert!(!vol.root_path.is_empty());
            }
        }
    }

    #[test]
    fn primary_quick_add_excludes_external_fixed_drives() {
        let internal = NtfsVolumeInfo {
            drive_letter: "D:".to_string(),
            root_path: r"D:\".to_string(),
            volume_label: "Data".to_string(),
            filesystem: "NTFS".to_string(),
            mft_accessible: false,
            usn_journal_readable: true,
            access_state: MftAccessState::RequiresElevation,
            fallback_reason: Some("mft_access_denied".to_string()),
            is_external: false,
        };
        let usb_fixed = NtfsVolumeInfo {
            drive_letter: "E:".to_string(),
            root_path: r"E:\".to_string(),
            volume_label: "USB SSD".to_string(),
            filesystem: "NTFS".to_string(),
            mft_accessible: false,
            usn_journal_readable: false,
            access_state: MftAccessState::Unavailable,
            fallback_reason: Some("external_volume".to_string()),
            is_external: true,
        };
        assert!(is_primary_quick_add_eligible(&internal));
        assert!(!is_primary_quick_add_eligible(&usb_fixed));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "native NTFS first-build comparison using the current Windows token"]
    fn live_initial_index_matches_standard_with_real_volume_policy() -> Result<()> {
        use crate::engine::EngineHandle;
        use std::fs;
        let dir = std::env::temp_dir().join(format!("lumen-ntfs-{}", std::process::id()));
        fs::create_dir(&dir)?;
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        let root = dir.join("corpus");
        fs::create_dir(&root)?;
        for group in 0..100 {
            let sub = root.join(format!("group-{group}"));
            fs::create_dir(&sub)?;
            for i in 0..100 {
                fs::write(
                    sub.join(format!("item-{i}.txt")),
                    format!("item {group} {i}"),
                )?;
            }
        }
        fs::hard_link(root.join("group-0/item-0.txt"), root.join("alias.txt"))?;
        // The FRN's original name predates U0 and is outside the scanned root.
        let outside = dir.join("outside.txt");
        fs::write(&outside, "visible by alias")?;
        fs::hard_link(&outside, root.join("group-1/visible.txt"))?;
        let scope = lumen::Scope {
            roots: vec![root],
            ..Default::default()
        };
        let mut reference = None;
        for round in 0..5 {
            // Alternate ordering to reduce bias from the filesystem cache.
            for enabled in [round % 2 == 1, round % 2 == 0] {
                let db = dir.join(format!("index-{round}-{enabled}.sqlite"));
                let handle = EngineHandle::open(&db)?;
                handle.set_mft_enabled(enabled);
                lumen::scan_with_policy(
                    &db,
                    &scope,
                    None,
                    None,
                    &handle.build_initial_index_policy(),
                )?;
                let volumes = handle.volume_telemetry();
                assert_eq!(volumes.len(), 1);
                let report = &volumes[0];
                eprintln!("round={round} {}", serde_json::to_string(report)?);
                assert_eq!(
                    report.requested_engine,
                    if enabled { "mft" } else { "standard" }
                );
                if report.effective_engine == "standard" {
                    assert_eq!(report.fallback_reason.is_some(), enabled);
                    assert_eq!(report.full_scan_count, 1);
                } else {
                    assert!(enabled);
                    assert_eq!(report.effective_engine, "mft");
                    assert!(report.committed_usn.is_some());
                }
                assert!(lumen::index_is_complete(&db));
                let conn = lumen::open_read(&db)?;
                let mut stmt = conn.prepare(
                    "SELECT i.path,i.kind,i.availability,i.mtime,s.bytes FROM item i
                     LEFT JOIN item_size s ON s.id=i.id ORDER BY i.path",
                )?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, Option<i64>>(4)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                assert_eq!(rows.len(), 10_103);
                if let Some(standard) = &reference {
                    assert!(
                        &rows == standard,
                        "first build differed from the standard walk"
                    );
                } else {
                    reference = Some(rows);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn production_graph_retains_directory_paths_and_checks_leaf_parents() {
        let mut page = 90u64.to_le_bytes().to_vec();
        page.extend_from_slice(&encode_usn_v2_record(40, 20, 0, "origin.txt"));
        page.extend_from_slice(&encode_usn_v2_record(
            20,
            5,
            FILE_ATTRIBUTE_DIRECTORY,
            "Outside",
        ));
        page.extend_from_slice(&encode_usn_v2_record(
            10,
            5,
            FILE_ATTRIBUTE_DIRECTORY,
            "Corpus",
        ));
        page.extend_from_slice(&encode_usn_v2_record(
            30,
            10,
            FILE_ATTRIBUTE_DIRECTORY,
            "Sub",
        ));
        page.extend_from_slice(&encode_usn_v3_record(50, 30, 0, "in-scope.txt"));
        let mut graph = CompactMftGraph::for_directory_scan();
        assert_eq!(graph.advance_page(&page, 0, GRAPH_BUDGET), Ok(90));
        assert_eq!(graph.node_count(), 3);
        assert_eq!(graph.arena_units(), "OutsideCorpusSub".len());
        let emit = |graph: &CompactMftGraph| {
            let mut paths = Vec::new();
            let stats = graph
                .emit_batches(
                    "C:\\",
                    &[PathBuf::from(r"\\?\C:\Corpus")],
                    Some(5),
                    1,
                    &AtomicBool::new(false),
                    &mut |batch| {
                        paths.extend(batch.into_iter().map(|row| row.path));
                        Ok(())
                    },
                )
                .unwrap();
            (stats, paths)
        };
        let (stats, paths) = emit(&graph);
        assert_eq!(stats.enumerated, 5);
        assert_eq!(stats.skipped_cyclic_or_deep, 0);
        assert!(!stats.incomplete_in_scope);
        assert_eq!(
            paths,
            [PathBuf::from(r"C:\Corpus"), PathBuf::from(r"C:\Corpus\Sub")]
        );

        // Out-of-scope `%TEMP%` churn (orphan file, orphan directory with missing parent
        // FRN `NONE_NODE`, and NTFS `:` alternate data streams) must NOT poison the graph
        // or trigger `mft_incomplete_paths` abort for `C:\Corpus`.
        let mut churn = 100u64.to_le_bytes().to_vec();
        churn.extend_from_slice(&encode_usn_v2_record(60, 55, 0, "lost.txt"));
        churn.extend_from_slice(&encode_usn_v2_record(
            61,
            55,
            FILE_ATTRIBUTE_DIRECTORY,
            "temp-orphan-dir",
        ));
        churn.extend_from_slice(&encode_usn_v2_record(
            62,
            10,
            FILE_ATTRIBUTE_DIRECTORY,
            "Sub:Zone.Identifier",
        ));
        churn.extend_from_slice(&encode_usn_v2_record(
            63,
            30,
            0,
            "in-scope.txt:Zone.Identifier",
        ));
        assert_eq!(graph.advance_page(&churn, 90, GRAPH_BUDGET), Ok(100));
        assert_eq!(graph.skipped_invalid_at_ingest(), 0);
        let scope_roots = vec![PathBuf::from(r"\\?\C:\Corpus")];
        let norm_roots = vec![normalize_windows_filter_path(r"\\?\C:\Corpus")];
        let mut seen_roots = vec![false; 1];
        let mut paths_after_churn = Vec::new();
        let stats = graph
            .emit_batches(
                "C:\\",
                &scope_roots,
                Some(5),
                1,
                &AtomicBool::new(false),
                &mut |batch| {
                    mark_seen_scope_roots(&batch, &norm_roots, &mut seen_roots);
                    paths_after_churn.extend(batch.into_iter().map(|row| row.path));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(
            paths_after_churn,
            [PathBuf::from(r"C:\Corpus"), PathBuf::from(r"C:\Corpus\Sub")]
        );
        assert!(!stats.incomplete_in_scope);
        assert!(!should_fallback_incomplete_mft_paths(
            &stats,
            "C:\\",
            &scope_roots,
            &norm_roots,
            &seen_roots,
            |_| true,
        ));

        // Conversely, if a live configured scope root itself has a broken parent chain
        // (`NONE_NODE`) in `$MFT`, `should_fallback_incomplete_mft_paths` DOES detect it.
        let mut broken_scope_graph = CompactMftGraph::for_directory_scan();
        let mut broken_page = 50u64.to_le_bytes().to_vec();
        broken_page.extend_from_slice(&encode_usn_v2_record(
            10,
            999,
            FILE_ATTRIBUTE_DIRECTORY,
            "Corpus",
        ));
        assert_eq!(
            broken_scope_graph.advance_page(&broken_page, 0, GRAPH_BUDGET),
            Ok(50)
        );
        let mut broken_seen = vec![false; 1];
        let broken_stats = broken_scope_graph
            .emit_batches(
                "C:\\",
                &scope_roots,
                Some(5),
                8,
                &AtomicBool::new(false),
                &mut |batch| {
                    mark_seen_scope_roots(&batch, &norm_roots, &mut broken_seen);
                    Ok(())
                },
            )
            .unwrap();
        assert!(should_fallback_incomplete_mft_paths(
            &broken_stats,
            "C:\\",
            &scope_roots,
            &norm_roots,
            &broken_seen,
            |_| true,
        ));
    }

    #[test]
    fn filtered_page_advances_to_later_records_and_budget_exhaustion_falls_back() {
        let mut graph = CompactMftGraph::new();
        let cursor = graph
            .advance_page(&90u64.to_le_bytes(), 0, GRAPH_BUDGET)
            .unwrap();
        assert_eq!(cursor, 90);
        assert_eq!(
            graph.advance_page(&90u64.to_le_bytes(), cursor, GRAPH_BUDGET),
            Err("mft_cursor_stalled")
        );
        let mut next = 120u64.to_le_bytes().to_vec();
        next.extend_from_slice(&encode_usn_v2_record(5, 5, FILE_ATTRIBUTE_DIRECTORY, "."));
        next.extend_from_slice(&encode_usn_v2_record(100, 5, 0, "later.txt"));
        assert_eq!(graph.advance_page(&next, cursor, GRAPH_BUDGET), Ok(120));
        assert_eq!(graph.node_count(), 1);
        assert_eq!(graph.skipped_invalid_at_ingest(), 0);
        assert_eq!(
            CompactMftGraph::new().advance_page(&next, cursor, MAX_CACHED_PATH_BYTES),
            Err("mft_graph_budget")
        );
    }

    #[test]
    fn production_graph_never_skips_a_record_revision_or_promotes_unknown_parents() {
        let mut page = 90u64.to_le_bytes().to_vec();
        let mut unsupported = encode_usn_v2_record(100, 5, 0, "hidden");
        unsupported[4..6].copy_from_slice(&4u16.to_le_bytes());
        page.extend_from_slice(&unsupported);
        assert!(CompactMftGraph::new().ingest_enum_page(&page).is_err());

        let mut graph = CompactMftGraph::new();
        page.truncate(8);
        page.extend_from_slice(&encode_usn_v2_record(11, 5, 0, "valid"));
        page.extend_from_slice(&encode_usn_v2_record(12, 99, 0, "missing_parent"));
        page.extend_from_slice(&encode_usn_v2_record(13, 11, 0, "file_as_parent"));
        graph.ingest_enum_page(&page).unwrap();
        let mut paths = Vec::new();
        let stats = graph
            .emit_batches(
                r"C:\",
                &[],
                None,
                1,
                &AtomicBool::new(false),
                &mut |batch| {
                    paths.extend(batch.into_iter().map(|entry| entry.path));
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(paths, [PathBuf::from(r"C:\valid")]);
        assert_eq!(stats.skipped_cyclic_or_deep, 2);
    }

    #[cfg(unix)]
    #[test]
    fn narrow_scope_probe_does_not_count_files_reached_through_a_symlink() {
        let base = std::env::temp_dir().join(format!("lumen-probe-links-{}", std::process::id()));
        let target = base.join("outside");
        let link = base.join("nested").join("link");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::write(target.join("unrelated"), b"content").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let result = evaluate_mft_scope_eligibility(b'C', &[link], 1, 2, |_| false);
        std::fs::remove_dir_all(base).unwrap();
        assert_eq!(result, Err("small_scope_standard_preferred".to_string()));
    }

    #[test]
    fn compact_graph_filters_orphan_parents_when_known_root_frn_is_provided() {
        let mut page = Vec::new();
        page.extend_from_slice(&100u64.to_le_bytes());
        // Valid child directly under NTFS root (FRN 5).
        page.extend_from_slice(&encode_usn_v2_record(10, 5, 0, "valid_root_child.txt"));
        // Orphan child whose parent FRN 99999 was deleted mid-scan (not root 5 and absent from graph).
        page.extend_from_slice(&encode_usn_v2_record(20, 99999, 0, "orphan_child.txt"));

        let mut graph = CompactMftGraph::new();
        graph.ingest_enum_page(&page).unwrap();

        let active = AtomicBool::new(false);
        let mut emitted = Vec::new();
        let stats = graph
            .emit_batches(
                "C:\\",
                &[],
                Some(0x0005_0000_0000_0005),
                16,
                &active,
                &mut |batch| {
                    emitted.extend(batch);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].path, PathBuf::from(r"C:\valid_root_child.txt"));
        assert_eq!(stats.skipped_cyclic_or_deep, 1);
    }
}
