//! Opt-in NTFS MFT/USN volume probing, pure-Rust USN record parsing, and non-elevated enumeration.

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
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

const USN_V2_HEADER_LEN: usize = 60;
const USN_V3_HEADER_LEN: usize = 76;

/// Access status for non-elevated NTFS MFT volume enumeration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MftAccessState {
    Available,
    RequiresElevation,
    NotNtfs,
    Unavailable,
}

/// Metadata and MFT accessibility state for a fixed Windows drive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NtfsVolumeInfo {
    pub drive_letter: String,
    pub root_path: String,
    pub volume_label: String,
    pub filesystem: String,
    pub mft_accessible: bool,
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

/// Detects fixed drives and checks read-only `\\.\X:` MFT accessibility without UAC prompts.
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

fn decode_usn_filename(
    rec: &[u8],
    min_offset: usize,
    name_offset: usize,
    name_len: usize,
) -> Result<String> {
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
    let name_bytes = &rec[name_offset..end];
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

fn is_valid_segment_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

/// Reconstructs rooted Windows paths (`X:\dir\file`) from parent FRNs with cycle & depth guards.
pub fn reconstruct_mft_paths(
    drive_root: &str,
    entries: &[UsnRecordEntry],
) -> MftReconstructionResult {
    let root_prefix = drive_root.trim().trim_end_matches(['\\', '/']);

    // Map FRN -> entry index (preferring directory entries if duplicate FRNs occur).
    let mut by_ref: HashMap<u128, usize> = HashMap::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        by_ref
            .entry(entry.file_ref)
            .and_modify(|existing| {
                if !entries[*existing].flags.is_directory && entry.flags.is_directory {
                    *existing = idx;
                }
            })
            .or_insert(idx);
    }

    let mut out = Vec::with_capacity(entries.len());
    let mut skipped_cyclic_or_deep = 0usize;
    let mut visited: HashSet<u128> = HashSet::with_capacity(16);
    let mut segments: Vec<&str> = Vec::with_capacity(16);

    for entry in entries {
        if !is_valid_segment_name(&entry.file_name) {
            skipped_cyclic_or_deep += 1;
            continue;
        }

        visited.clear();
        segments.clear();
        visited.insert(entry.file_ref);
        segments.push(entry.file_name.as_str());

        let mut curr_parent = entry.parent_file_ref;
        let mut corrupt_or_deep = false;

        while let Some(&parent_idx) = by_ref.get(&curr_parent) {
            if !visited.insert(curr_parent) || segments.len() >= MAX_MFT_PATH_DEPTH {
                corrupt_or_deep = true;
                break;
            }
            let parent = &entries[parent_idx];
            if !is_valid_segment_name(&parent.file_name) {
                corrupt_or_deep = true;
                break;
            }
            segments.push(parent.file_name.as_str());
            curr_parent = parent.parent_file_ref;
        }

        // Also catch direct self-parent cycle if entry wasn't in by_ref under its own parent.
        if !corrupt_or_deep && visited.contains(&curr_parent) && by_ref.contains_key(&curr_parent) {
            corrupt_or_deep = true;
        }

        if corrupt_or_deep {
            skipped_cyclic_or_deep += 1;
            continue;
        }

        segments.reverse();
        let total_len = root_prefix.len() + segments.iter().map(|s| 1 + s.len()).sum::<usize>();
        let mut full_path = String::with_capacity(total_len);
        full_path.push_str(root_prefix);
        for seg in &segments {
            full_path.push('\\');
            full_path.push_str(seg);
        }

        out.push(MftIndexedEntry {
            path: full_path,
            file_name: entry.file_name.clone(),
            file_ref: entry.file_ref,
            parent_file_ref: entry.parent_file_ref,
            file_attributes: entry.file_attributes,
            is_directory: entry.flags.is_directory,
            is_cloud_placeholder: entry.flags.is_cloud_placeholder,
            is_reparse_point: entry.flags.is_reparse_point,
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
    if cancel.load(Ordering::Relaxed) {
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
                    "MFT access requires administrator elevation; falling back to standard indexer"
                        .to_string(),
                ))
            } else {
                Err((
                    MftAccessState::Unavailable,
                    format!("CreateFileW({device}) failed: {err}"),
                ))
            }
        }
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
        return Err(format!(
            "drive {letter}: is not a fixed drive (type {drive_type})"
        ));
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
    .map_err(|err| format!("GetVolumeInformationW({root}) failed: {err}"))?;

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
        let is_external = lumen::is_external_path(std::path::Path::new(&root_path));

        let (volume_label, filesystem) = match query_fixed_volume_info(letter) {
            Ok(info) => info,
            Err(reason) => {
                volumes.push(NtfsVolumeInfo {
                    drive_letter,
                    root_path,
                    volume_label: String::new(),
                    filesystem: String::new(),
                    mft_accessible: false,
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
                access_state: MftAccessState::NotNtfs,
                fallback_reason: Some(format!("filesystem is {filesystem}, not NTFS")),
                is_external,
            });
            continue;
        }

        match open_volume_read_only(letter) {
            Ok(_handle) => volumes.push(NtfsVolumeInfo {
                drive_letter,
                root_path,
                volume_label,
                filesystem,
                mft_accessible: true,
                access_state: MftAccessState::Available,
                fallback_reason: None,
                is_external,
            }),
            Err((access_state, reason)) => volumes.push(NtfsVolumeInfo {
                drive_letter,
                root_path,
                volume_label,
                filesystem,
                mft_accessible: false,
                access_state,
                fallback_reason: Some(reason),
                is_external,
            }),
        }
    }

    volumes
}

#[cfg(windows)]
fn enumerate_ntfs_mft_windows(letter: char, cancel: &AtomicBool) -> MftScanOutcome {
    use windows::Win32::Foundation::ERROR_HANDLE_EOF;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows_core::HRESULT;

    let root_path = format!("{letter}:\\");
    let (_, filesystem) = match query_fixed_volume_info(letter) {
        Ok(info) => info,
        Err(reason) => return MftScanOutcome::FallbackToStandard { reason },
    };
    if !filesystem.eq_ignore_ascii_case("NTFS") {
        return MftScanOutcome::FallbackToStandard {
            reason: format!("volume {root_path} filesystem is {filesystem}, not NTFS"),
        };
    }

    let volume = match open_volume_read_only(letter) {
        Ok(handle) => handle,
        Err((_, reason)) => return MftScanOutcome::FallbackToStandard { reason },
    };

    let mut journal = UsnJournalDataV0::default();
    let mut returned: u32 = 0;
    if let Err(err) = unsafe {
        DeviceIoControl(
            volume.0,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some((&raw mut journal).cast()),
            std::mem::size_of::<UsnJournalDataV0>() as u32,
            Some(&raw mut returned),
            None,
        )
    } {
        return MftScanOutcome::FallbackToStandard {
            reason: format!("FSCTL_QUERY_USN_JOURNAL failed on {root_path}: {err}"),
        };
    }

    let mut enum_data = MftEnumDataV0 {
        start_file_reference_number: 0,
        low_usn: 0,
        high_usn: journal.next_usn,
    };
    let mut buffer = vec![0u8; 64 * 1024];
    let mut raw_records = Vec::new();
    let eof_hr = HRESULT::from_win32(ERROR_HANDLE_EOF.0);

    loop {
        if cancel.load(Ordering::Relaxed) {
            return MftScanOutcome::Cancelled;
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
            return MftScanOutcome::FallbackToStandard {
                reason: format!("FSCTL_ENUM_USN_DATA failed on {root_path}: {err}"),
            };
        }

        let used = bytes_returned as usize;
        if used < 8 || used > buffer.len() {
            break;
        }
        let page = match parse_usn_enum_buffer(&buffer[..used]) {
            Ok(page) => page,
            Err(err) => {
                return MftScanOutcome::FallbackToStandard {
                    reason: format!("failed parsing USN enumeration buffer: {err}"),
                };
            }
        };
        let prev_frn = enum_data.start_file_reference_number;
        let next_frn = page.next_file_reference_number;
        let batch_empty = page.records.is_empty();
        raw_records.extend(page.records);
        if batch_empty || next_frn <= prev_frn {
            break;
        }
        enum_data.start_file_reference_number = next_frn;
    }

    let total_raw_records = raw_records.len();
    let reconstructed = reconstruct_mft_paths(&root_path, &raw_records);

    MftScanOutcome::Completed {
        drive_root: root_path,
        entries: reconstructed.entries,
        usn_journal_id: journal.usn_journal_id,
        next_usn: journal.next_usn,
        total_raw_records,
        skipped_cyclic_or_deep: reconstructed.skipped_cyclic_or_deep,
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
    fn parse_usn_enum_buffer_rejects_corrupt_or_truncated_records() {
        assert!(parse_usn_enum_buffer(&[1, 2, 3]).is_err());

        let mut bad_len = vec![0u8; 8 + 16];
        bad_len[8..12].copy_from_slice(&0u32.to_le_bytes());
        assert!(parse_usn_enum_buffer(&bad_len).is_err());

        let mut bad_ver = vec![0u8; 8 + 64];
        bad_ver[8..12].copy_from_slice(&64u32.to_le_bytes());
        bad_ver[12..14].copy_from_slice(&1u16.to_le_bytes());
        assert!(parse_usn_enum_buffer(&bad_ver).is_err());

        // Odd UTF-16 byte length must be rejected.
        let mut odd_name = vec![0u8; 8 + 64];
        odd_name[8..12].copy_from_slice(&64u32.to_le_bytes());
        odd_name[12..14].copy_from_slice(&2u16.to_le_bytes());
        odd_name[8 + 56..8 + 58].copy_from_slice(&3u16.to_le_bytes());
        odd_name[8 + 58..8 + 60].copy_from_slice(&60u16.to_le_bytes());
        assert!(parse_usn_enum_buffer(&odd_name).is_err());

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
            access_state: MftAccessState::RequiresElevation,
            fallback_reason: None,
            is_external: false,
        };
        let usb_fixed = NtfsVolumeInfo {
            drive_letter: "E:".to_string(),
            root_path: r"E:\".to_string(),
            volume_label: "USB SSD".to_string(),
            filesystem: "NTFS".to_string(),
            mft_accessible: false,
            access_state: MftAccessState::RequiresElevation,
            fallback_reason: None,
            is_external: true,
        };
        assert!(is_primary_quick_add_eligible(&internal));
        assert!(!is_primary_quick_add_eligible(&usb_fixed));
    }
}
