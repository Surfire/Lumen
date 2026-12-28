//! Compact, immutable name-search snapshot. Row IDs are dense offsets into
//! columns, never SQLite row IDs. Only the winning rows allocate hit paths.
use crate::{
    Hit, Result, Scope, open_read, pinyin,
    query::{Kind, Terms},
};
use rusqlite::{Connection, OptionalExtension};
use std::{
    borrow::Cow,
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, HashMap, hash_map::Entry},
    mem::{align_of, size_of},
    ops::Index,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
};

pub(super) const MAX_INCREMENTAL_DELTA_ROWS: usize = 4_096;
const COMPACT_TOMBSTONE_PERCENT: usize = 15;
const TIER_ACRONYM: u8 = 5;
const TIER_TYPO: u8 = 6;

pub(crate) const LOW_RAM_INDEX_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const MAX_INDEX_BYTES: usize = 256 * 1024 * 1024;
const HIGH_RAM_INDEX_BYTES: usize = 512 * 1024 * 1024;

pub(crate) fn index_budget_for_memory(ram_bytes: u64) -> usize {
    match crate::platform::memory_tier_for_bytes(ram_bytes) {
        crate::platform::MemoryTier::Low => LOW_RAM_INDEX_BYTES,
        crate::platform::MemoryTier::Balanced => MAX_INDEX_BYTES,
        crate::platform::MemoryTier::High => HIGH_RAM_INDEX_BYTES,
    }
}

pub(super) fn default_index_budget() -> usize {
    index_budget_for_memory(crate::platform::effective_memory_bytes())
}

fn path_has_noise_or_backup_segment(path: &Path) -> bool {
    path.components().any(|part| {
        part.as_os_str().to_str().is_some_and(|name| {
            crate::development_noise_name(name) || crate::backup_or_archive_segment(name)
        })
    })
}

pub(crate) const DIRECTORY: u8 = 1;
pub(crate) const PACKAGE: u8 = 2;
pub(crate) const USER_AREA: u8 = 4;
pub(crate) const NOISE: u8 = 8;
pub(crate) const LOCAL: u8 = 0;
pub(crate) const PROVIDER: u8 = 16;
pub(crate) const PLACEHOLDER: u8 = 32;
pub(crate) const HAS_EXTRA: u8 = 64;
pub(crate) const INSTALLED_APP: u8 = 128;

#[cfg_attr(not(windows), allow(dead_code))]
fn is_windows_start_menu_dir(parent: &str) -> bool {
    let mut prev_start_menu = false;
    for seg in parent.split(['/', '\\']).filter(|s| !s.is_empty()) {
        if prev_start_menu && seg.eq_ignore_ascii_case("programs") {
            return true;
        }
        prev_start_menu = seg.eq_ignore_ascii_case("start menu");
    }
    false
}

#[cfg_attr(not(windows), allow(dead_code))]
fn strip_windows_app_suffix(name: &str) -> Option<&str> {
    for suffix in [".lnk", ".appref-ms"] {
        if name.len() > suffix.len() {
            let split = name.len() - suffix.len();
            if name.is_char_boundary(split) && name[split..].eq_ignore_ascii_case(suffix) {
                return Some(&name[..split]);
            }
        }
    }
    None
}

fn strip_installed_app_suffix(name: &str) -> Option<&str> {
    #[cfg(windows)]
    {
        name.strip_suffix(".app")
            .or_else(|| strip_windows_app_suffix(name))
    }
    #[cfg(not(windows))]
    {
        name.strip_suffix(".app")
    }
}

fn is_installed_app_dir(parent: &Path, home: Option<&Path>) -> bool {
    let base = parent.starts_with("/Applications")
        || parent.starts_with("/System/Applications")
        || home.is_some_and(|h| parent.starts_with(h.join("Applications")));
    #[cfg(windows)]
    {
        base || parent.to_str().is_some_and(is_windows_start_menu_dir)
    }
    #[cfg(not(windows))]
    {
        base
    }
}

#[inline]
pub(crate) fn rank_prefix(
    worst: u8,
    best: u8,
    sum: u16,
    flags: u8,
    mtime: u32,
    kind: Kind,
) -> (bool, u8, u8, u16, bool, bool, Reverse<u32>, u8) {
    let installed_app = flags & INSTALLED_APP != 0 && flags & NOISE == 0;
    // Installed apps under /Applications, /System/Applications, or ~/Applications
    // share top priority with the user's home area and outrank non-app matches
    // at the same lexical tier even when their bundle mtime is older.
    let deprioritized = (flags & NOISE != 0) || (!installed_app && flags & USER_AREA == 0);
    let path_only = best >= 4;
    (
        path_only,
        worst,
        best,
        sum,
        deprioritized,
        !installed_app,
        Reverse(mtime),
        match kind {
            Kind::App => 0,
            Kind::Doc => 1,
            Kind::Folder if flags & PACKAGE == 0 => 1,
            Kind::Folder => Kind::Other as u8,
            _ => kind as u8,
        },
    )
}

// ---------------------------------------------------------------------------
// Read-only OS `mmap` Region & Hybrid Zero-Copy Columns (`<db>-names.soa`)
// ---------------------------------------------------------------------------

const SOA_MAGIC: &[u8; 8] = b"LUMNSOA1";
const SOA_FORMAT_VERSION: u32 = 1;
const SOA_HEADER_BYTES: usize = 96;
const SOA_FLAG_HAS_MTIME: u32 = 1 << 0;
const SOA_FLAG_HAS_ITEM_SIZE: u32 = 1 << 1;
const SOA_FLAG_HAS_DELTA_SEQ: u32 = 1 << 2;
const MAX_SOA_CACHE_BYTES: usize = 512 * 1024 * 1024;

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc = CRC32_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    crc
}

fn crc32_two(a: &[u8], b: &[u8]) -> u32 {
    !crc32_update(crc32_update(0xFFFF_FFFF, a), b)
}

#[inline]
const fn align8(offset: usize) -> Option<usize> {
    match offset.checked_add(7) {
        Some(n) => Some(n & !7),
        None => None,
    }
}

/// Private immutable OS file mapping (`PROT_READ` / `MAP_PRIVATE` on Unix,
/// `PAGE_READONLY` / `FILE_MAP_READ` on Windows), unmapped automatically on `Drop`.
struct MmapRegion {
    ptr: *const u8,
    len: usize,
}

// SAFETY: `MmapRegion` is an immutable read-only OS mapping released only in `Drop`
// once every `Arc<MmapRegion>` clone (held by `MmapSlice`/`MmapStr`) has been dropped.
unsafe impl Send for MmapRegion {}
unsafe impl Sync for MmapRegion {}

impl MmapRegion {
    #[cfg(unix)]
    fn open_readonly(path: &Path, max_bytes: usize) -> Option<Arc<Self>> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};

        #[cfg(target_os = "macos")]
        let flags = libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
        #[cfg(not(target_os = "macos"))]
        let flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;

        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.permissions().mode() & 0o077 != 0
        {
            return None;
        }
        let len = usize::try_from(meta.len()).ok()?;
        if len < SOA_HEADER_BYTES || len > max_bytes.min(MAX_SOA_CACHE_BYTES) {
            return None;
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr == libc::MAP_FAILED || ptr.is_null() {
            return None;
        }
        // `file` closes immediately; the kernel keeps the mapping alive until `munmap`.
        Some(Arc::new(Self {
            ptr: ptr.cast::<u8>(),
            len,
        }))
    }

    #[cfg(windows)]
    fn open_readonly(path: &Path, max_bytes: usize) -> Option<Arc<Self>> {
        use std::ffi::c_void;
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use std::os::windows::io::AsRawHandle;

        const FILE_SHARE_READ: u32 = 0x0000_0001;
        const FILE_SHARE_DELETE: u32 = 0x0000_0004;
        const PAGE_READONLY: u32 = 0x02;
        const FILE_MAP_READ: u32 = 0x0004;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateFileMappingW(
                h_file: *mut c_void,
                lp_file_mapping_attributes: *const c_void,
                fl_protect: u32,
                dw_maximum_size_high: u32,
                dw_maximum_size_low: u32,
                lp_name: *const u16,
            ) -> *mut c_void;
            fn MapViewOfFile(
                h_file_mapping_object: *mut c_void,
                dw_desired_access: u32,
                dw_file_offset_high: u32,
                dw_file_offset_low: u32,
                dw_number_of_bytes_to_map: usize,
            ) -> *mut c_void;
            fn CloseHandle(h_object: *mut c_void) -> i32;
        }

        let lmeta = std::fs::symlink_metadata(path).ok()?;
        if !lmeta.is_file() || crate::platform::is_windows_reparse_point(lmeta.file_attributes()) {
            return None;
        }
        // Share read + delete only (omit FILE_SHARE_WRITE) so writers cannot truncate the
        // mapped file in place while still allowing atomic replacement via temp + rename.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(path)
            .ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || crate::platform::is_windows_reparse_point(meta.file_attributes()) {
            return None;
        }
        let len = usize::try_from(meta.len()).ok()?;
        if len < SOA_HEADER_BYTES || len > max_bytes.min(MAX_SOA_CACHE_BYTES) {
            return None;
        }
        let mapping = unsafe {
            CreateFileMappingW(
                file.as_raw_handle().cast(),
                std::ptr::null(),
                PAGE_READONLY,
                0,
                0,
                std::ptr::null(),
            )
        };
        if mapping.is_null() {
            return None;
        }
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, len) };
        unsafe { CloseHandle(mapping) };
        if view.is_null() {
            return None;
        }
        Some(Arc::new(Self {
            ptr: view.cast::<u8>(),
            len,
        }))
    }

    #[cfg(not(any(unix, windows)))]
    fn open_readonly(_path: &Path, _max_bytes: usize) -> Option<Arc<Self>> {
        None
    }

    #[inline]
    fn as_bytes(&self) -> &[u8] {
        // SAFETY: `self.ptr` is valid for `self.len` immutable bytes for the lifetime of `self`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for MmapRegion {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::munmap(self.ptr.cast_mut().cast(), self.len);
        }
        #[cfg(windows)]
        {
            use std::ffi::c_void;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn UnmapViewOfFile(lp_base_address: *const c_void) -> i32;
            }
            unsafe {
                UnmapViewOfFile(self.ptr.cast());
            }
        }
    }
}

struct MmapSlice<T: Copy> {
    _region: Arc<MmapRegion>,
    ptr: *const T,
    len: usize,
}

// SAFETY: `MmapSlice` points into an immutable `Arc<MmapRegion>` validated for alignment,
// bounds, and bit-pattern invariants before construction.
unsafe impl<T: Copy + Sync> Send for MmapSlice<T> {}
unsafe impl<T: Copy + Sync> Sync for MmapSlice<T> {}

impl<T: Copy> MmapSlice<T> {
    /// # Safety
    /// Caller must ensure the bytes at `byte_off .. byte_off + count * size_of::<T>()`
    /// represent valid bit patterns for `T`.
    unsafe fn from_region(region: &Arc<MmapRegion>, byte_off: usize, count: usize) -> Option<Self> {
        let byte_len = count.checked_mul(size_of::<T>())?;
        let end = byte_off.checked_add(byte_len)?;
        if end > region.len {
            return None;
        }
        if count == 0 {
            return Some(Self {
                _region: Arc::clone(region),
                ptr: std::ptr::NonNull::<T>::dangling().as_ptr(),
                len: 0,
            });
        }
        let raw_ptr = unsafe { region.ptr.add(byte_off) };
        if !(raw_ptr as usize).is_multiple_of(align_of::<T>()) {
            return None;
        }
        Some(Self {
            _region: Arc::clone(region),
            ptr: raw_ptr.cast::<T>(),
            len: count,
        })
    }

    #[inline]
    fn as_slice(&self) -> &[T] {
        if self.len == 0 {
            &[]
        } else {
            // SAFETY: Validated non-null, aligned, in-bounds, and backed by `_region`.
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.len
    }
}

struct MmapStr {
    _region: Arc<MmapRegion>,
    ptr: *const u8,
    len: usize,
}

// SAFETY: `MmapStr` points to immutable UTF-8 bytes validated inside `Arc<MmapRegion>`.
unsafe impl Send for MmapStr {}
unsafe impl Sync for MmapStr {}

impl MmapStr {
    fn from_region(region: &Arc<MmapRegion>, byte_off: usize, len: usize) -> Option<Self> {
        let end = byte_off.checked_add(len)?;
        let bytes = region.as_bytes().get(byte_off..end)?;
        std::str::from_utf8(bytes).ok()?;
        Some(Self {
            _region: Arc::clone(region),
            ptr: if len == 0 {
                std::ptr::NonNull::<u8>::dangling().as_ptr()
            } else {
                bytes.as_ptr()
            },
            len,
        })
    }

    #[inline]
    fn as_str(&self) -> &str {
        if self.len == 0 {
            ""
        } else {
            // SAFETY: Validated UTF-8 and backed by `_region`.
            unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.ptr, self.len)) }
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.len
    }
}

/// Hybrid column: optional zero-copy `mmap` read-only base + writable in-memory delta tail.
pub(crate) struct Col<T: Copy> {
    base: Option<MmapSlice<T>>,
    tail: Vec<T>,
}

impl<T: Copy> Default for Col<T> {
    fn default() -> Self {
        Self {
            base: None,
            tail: Vec::new(),
        }
    }
}

impl<T: Copy> Col<T> {
    fn from_mmap(base: MmapSlice<T>) -> Self {
        Self {
            base: Some(base),
            tail: Vec::new(),
        }
    }

    #[inline]
    pub(crate) fn base_len(&self) -> usize {
        self.base.as_ref().map_or(0, MmapSlice::len)
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.base_len() + self.tail.len()
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    fn contiguous_slice(&self) -> &[T] {
        debug_assert!(self.base.is_none() || self.tail.is_empty());
        if let Some(ref base) = self.base {
            base.as_slice()
        } else {
            &self.tail
        }
    }

    #[inline]
    fn push_build(&mut self, value: T) {
        push(&mut self.tail, value);
    }

    #[inline]
    fn push_tail(&mut self, value: T) {
        push_tail(&mut self.tail, value);
    }

    fn shrink_to_fit(&mut self) {
        self.tail.shrink_to_fit();
    }

    fn capacity_bytes(&self) -> usize {
        self.base_len() * size_of::<T>() + capacity_bytes(&self.tail)
    }

    /// Copy-on-write materialization of the read-only mmap base into `self.tail` for rare
    /// runtime `scope` changes that recompute `NOISE` bits in place.
    fn materialize_mut(&mut self) -> &mut Vec<T> {
        if let Some(base) = self.base.take() {
            let base_slice = base.as_slice();
            let mut merged = Vec::with_capacity(base_slice.len() + self.tail.len());
            merged.extend_from_slice(base_slice);
            merged.extend_from_slice(&self.tail);
            self.tail = merged;
        }
        &mut self.tail
    }
}

impl<T: Copy> Index<usize> for Col<T> {
    type Output = T;

    #[inline]
    fn index(&self, idx: usize) -> &Self::Output {
        let base_len = self.base_len();
        if idx < base_len {
            &self.base.as_ref().expect("base slice").as_slice()[idx]
        } else {
            &self.tail[idx - base_len]
        }
    }
}

#[derive(Default)]
pub(crate) struct Pool {
    base_bytes: Option<MmapStr>,
    base_ends: Option<MmapSlice<u32>>,
    pub(crate) bytes: String,
    pub(crate) ends: Vec<u32>,
}

impl Pool {
    fn from_mmap(bytes: MmapStr, ends: MmapSlice<u32>) -> Self {
        Self {
            base_bytes: Some(bytes),
            base_ends: Some(ends),
            bytes: String::new(),
            ends: Vec::new(),
        }
    }

    #[inline]
    fn base_row_count(&self) -> usize {
        self.base_ends.as_ref().map_or(0, MmapSlice::len)
    }

    #[cfg(test)]
    pub(crate) fn push(&mut self, pieces: &[&str]) {
        assert!(
            self.try_push(pieces, u32::MAX as usize),
            "pool exceeded u32::MAX bytes"
        );
    }

    pub(crate) fn try_push(&mut self, pieces: &[&str], budget: usize) -> bool {
        self.try_push_capped(pieces, budget, u32::MAX as usize)
    }

    fn try_push_tail(&mut self, pieces: &[&str], budget: usize) -> bool {
        let Some(additional) = pieces
            .iter()
            .try_fold(0usize, |acc, s| acc.checked_add(s.len()))
        else {
            return false;
        };
        let Some(new_len) = self.bytes.len().checked_add(additional) else {
            return false;
        };
        let limit = budget.min(u32::MAX as usize);
        if new_len > limit
            || self.base_row_count().saturating_add(self.ends.len()) >= u32::MAX as usize
        {
            return false;
        }
        if new_len > self.bytes.capacity() {
            let grow = additional.max(4096).min(limit - self.bytes.len());
            self.bytes.reserve_exact(grow);
        }
        for piece in pieces {
            self.bytes.push_str(piece);
        }
        push_tail(&mut self.ends, new_len as u32);
        true
    }

    fn try_push_capped(&mut self, pieces: &[&str], budget: usize, cap: usize) -> bool {
        let Some(additional) = pieces
            .iter()
            .try_fold(0usize, |acc, s| acc.checked_add(s.len()))
        else {
            return false;
        };
        let Some(new_len) = self.bytes.len().checked_add(additional) else {
            return false;
        };
        let limit = budget.min(cap).min(u32::MAX as usize);
        if new_len > limit
            || self.base_row_count().saturating_add(self.ends.len()) >= u32::MAX as usize
        {
            return false;
        }
        if new_len > self.bytes.capacity() {
            let grow = additional.max(64 * 1024).min(limit - self.bytes.len());
            self.bytes.reserve_exact(grow);
        }
        for piece in pieces {
            self.bytes.push_str(piece);
        }
        push(&mut self.ends, new_len as u32);
        true
    }

    #[inline]
    pub(crate) fn get(&self, id: usize) -> &str {
        let base_n = self.base_row_count();
        if id < base_n {
            let ends = self.base_ends.as_ref().expect("base ends").as_slice();
            let start = if id == 0 { 0 } else { ends[id - 1] as usize };
            let end = ends[id] as usize;
            &self.base_bytes.as_ref().expect("base bytes").as_str()[start..end]
        } else {
            let tid = id - base_n;
            let start = if tid == 0 {
                0
            } else {
                self.ends[tid - 1] as usize
            };
            let end = self.ends[tid] as usize;
            &self.bytes[start..end]
        }
    }

    fn capacity_bytes(&self) -> usize {
        self.base_bytes.as_ref().map_or(0, MmapStr::len)
            + self.base_row_count() * size_of::<u32>()
            + self.bytes.capacity()
            + capacity_bytes(&self.ends)
    }

    fn shrink_to_fit(&mut self) {
        self.bytes.shrink_to_fit();
        self.ends.shrink_to_fit();
    }
}

fn push<T>(column: &mut Vec<T>, value: T) {
    if column.len() == column.capacity() {
        column.reserve_exact(16 * 1024);
    }
    column.push(value);
}

fn push_tail<T>(column: &mut Vec<T>, value: T) {
    if column.len() == column.capacity() {
        column.reserve_exact(256);
    }
    column.push(value);
}

fn capacity_bytes<T>(column: &Vec<T>) -> usize {
    column.capacity() * size_of::<T>()
}

#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[inline]
fn is_word_separator(b: u8) -> bool {
    matches!(
        b,
        b'_' | b'-' | b' ' | b'.' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'+' | b'/' | b'\\'
    )
}

/// Computes a 64-bit word-boundary bitmask over the original display basename.
/// Bit `i` is set when byte `i` starts a camelCase, snake_case, kebab-case,
/// space-delimited, or dot-delimited word. Non-ASCII basenames return `0`.
#[inline]
pub(crate) fn compute_word_mask(display: &str) -> u64 {
    if !display.is_ascii() || display.is_empty() {
        return 0;
    }
    let bytes = display.as_bytes();
    let len = bytes.len().min(64);
    let mut mask = 1u64;
    for i in 1..len {
        let cur = bytes[i];
        let prev = bytes[i - 1];
        let sep_boundary = is_word_separator(prev) && cur.is_ascii_alphanumeric();
        let camel_boundary = cur.is_ascii_uppercase()
            && (prev.is_ascii_lowercase()
                || prev.is_ascii_digit()
                || (prev.is_ascii_uppercase()
                    && i + 1 < bytes.len()
                    && bytes[i + 1].is_ascii_lowercase()));
        if sep_boundary || camel_boundary {
            mask |= 1u64 << i;
        }
    }
    mask
}

#[inline]
fn is_acronym_eligible(text: &str) -> bool {
    let len = text.len();
    (2..=16).contains(&len)
        && text.bytes().all(|b| b.is_ascii_alphanumeric())
        && text.bytes().filter(|b| b.is_ascii_alphabetic()).count() >= 2
}

#[inline]
fn is_typo_eligible(text: &str) -> bool {
    let len = text.len();
    (5..=64).contains(&len) && text.bytes().all(|b| b.is_ascii_alphabetic())
}

/// Matches `query` as a word-boundary-anchored acronym or prefix-chain
/// subsequence (e.g. `nf` -> `NameFast.rs`, `lfa` -> `LauncherFileActions`,
/// `ns` -> `name_soa.rs`). Requires spanning at least 2 word boundaries so
/// contiguous single-word prefixes stay in tiers 0..=2.
#[inline]
pub(crate) fn matches_word_subsequence(name: &[u8], word_mask: u64, query: &[u8]) -> bool {
    if word_mask == 0 || word_mask.count_ones() < 2 || query.len() < 2 || name.len() < query.len() {
        return false;
    }
    let q0 = query[0];
    let limit_len = name.len().min(64);
    let valid_mask = if limit_len == 64 {
        word_mask
    } else {
        word_mask & ((1u64 << limit_len) - 1)
    };
    let mut starts = valid_mask;
    while starts != 0 {
        let pos = starts.trailing_zeros() as usize;
        starts &= starts - 1;
        if name[pos] == q0 {
            let mut steps = 0usize;
            if match_subseq_from(name, valid_mask, query, 1, pos, 1, &mut steps) {
                return true;
            }
        }
    }
    false
}

fn match_subseq_from(
    name: &[u8],
    word_mask: u64,
    query: &[u8],
    qi: usize,
    cur: usize,
    boundaries_used: u8,
    steps: &mut usize,
) -> bool {
    if qi == query.len() {
        return boundaries_used >= 2;
    }
    if *steps >= 32 {
        return false;
    }
    *steps += 1;
    let qc = query[qi];
    // Option 1: jump to a later word boundary matching `qc`.
    if cur + 1 < 64 {
        let mut next_boundaries = word_mask & !((1u64 << (cur + 1)) - 1);
        while next_boundaries != 0 {
            let bpos = next_boundaries.trailing_zeros() as usize;
            next_boundaries &= next_boundaries - 1;
            if name[bpos] == qc
                && match_subseq_from(
                    name,
                    word_mask,
                    query,
                    qi + 1,
                    bpos,
                    boundaries_used.saturating_add(1),
                    steps,
                )
            {
                return true;
            }
        }
    }
    // Option 2: continue contiguously within the current word token.
    if cur + 1 < name.len() && name[cur + 1] == qc {
        let next_is_boundary = cur + 1 < 64 && ((word_mask >> (cur + 1)) & 1) != 0;
        let next_boundaries_used = if next_is_boundary {
            boundaries_used.saturating_add(1)
        } else {
            boundaries_used
        };
        if match_subseq_from(
            name,
            word_mask,
            query,
            qi + 1,
            cur + 1,
            next_boundaries_used,
            steps,
        ) {
            return true;
        }
    }
    false
}

/// Myers (1999) bit-parallel semi-global Levenshtein matcher for edit distance <= 1.
pub(crate) struct MyersPattern {
    peq: [u64; 256],
    len: usize,
    high_bit: u64,
}

impl MyersPattern {
    pub(crate) fn new(pattern: &[u8]) -> Self {
        debug_assert!(!pattern.is_empty() && pattern.len() <= 64);
        let mut peq = [0u64; 256];
        for (i, &b) in pattern.iter().enumerate() {
            peq[b as usize] |= 1u64 << i;
        }
        Self {
            peq,
            len: pattern.len(),
            high_bit: 1u64 << (pattern.len() - 1),
        }
    }

    /// Returns true iff `pattern` occurs as a substring of `haystack` with Levenshtein distance <= 1.
    #[inline]
    pub(crate) fn matches_edit_le1(&self, haystack: &[u8]) -> bool {
        let mut pv = !0u64;
        let mut mv = 0u64;
        let mut score = self.len;
        for &b in haystack {
            let eq = self.peq[b as usize];
            let xv = eq | mv;
            let xh = (((eq & pv).wrapping_add(pv)) ^ pv) | eq;
            let mut ph = mv | !(xh | pv);
            let mut mh = pv & xh;
            if (ph & self.high_bit) != 0 {
                score += 1;
            } else if (mh & self.high_bit) != 0 {
                score -= 1;
            }
            ph <<= 1;
            mh <<= 1;
            pv = mh | !(xv | ph);
            mv = ph & xv;
            if score <= 1 {
                return true;
            }
        }
        false
    }
}

// NFKC and lowercase leave Greek final sigma distinct; FTS5 folds it to σ.
// Fold only when needed without changing stored spellings used for ranking.
pub(crate) fn fold_sigma(text: &str) -> Cow<'_, str> {
    if text.contains('ς') {
        Cow::Owned(text.replace('ς', "σ"))
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    use std::arch::aarch64::*;

    let nlen = needle.len();
    if nlen == 0 {
        return Some(0);
    }
    if nlen > haystack.len() {
        return None;
    }
    let last = haystack.len() - nlen;
    let first_byte = needle[0];
    let tail_byte = needle[nlen - 1];
    let ptr = haystack.as_ptr();
    let mut i = 0;

    if i + nlen + 15 <= haystack.len() {
        unsafe {
            let first = vdupq_n_u8(first_byte);
            let tail = vdupq_n_u8(tail_byte);
            while i + nlen + 15 <= haystack.len() {
                let a = vld1q_u8(ptr.add(i));
                let b = if nlen == 1 {
                    a
                } else {
                    vld1q_u8(ptr.add(i + nlen - 1))
                };
                let matched = vandq_u8(vceqq_u8(a, first), vceqq_u8(b, tail));
                let nibbles = vshrn_n_u16::<4>(vreinterpretq_u16_u8(matched));
                let mut mask = vget_lane_u64::<0>(vreinterpret_u64_u8(nibbles));
                while mask != 0 {
                    let bit = mask.trailing_zeros() as usize;
                    let p = i + (bit >> 2);
                    if nlen <= 2 || haystack[p + 1..p + nlen - 1] == needle[1..nlen - 1] {
                        return Some(p);
                    }
                    mask &= !(0xF_u64 << (bit & !3));
                }
                i += 16;
            }
        }
    }

    while i <= last {
        if haystack[i] == first_byte
            && haystack[i + nlen - 1] == tail_byte
            && (nlen <= 2 || haystack[i + 1..i + nlen - 1] == needle[1..nlen - 1])
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_bytes_avx2(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    use std::arch::x86_64::*;

    let nlen = needle.len();
    let last = haystack.len() - nlen;
    let first_byte = needle[0];
    let tail_byte = needle[nlen - 1];
    let ptr = haystack.as_ptr();
    let mut i = 0;

    if i + nlen + 31 <= haystack.len() {
        let first = _mm256_set1_epi8(first_byte as i8);
        let tail = _mm256_set1_epi8(tail_byte as i8);
        while i + nlen + 31 <= haystack.len() {
            // SAFETY: loop bound guarantees 32 readable bytes at both `i` and `i + nlen - 1`.
            let a = unsafe { _mm256_loadu_si256(ptr.add(i).cast()) };
            let b = if nlen == 1 {
                a
            } else {
                unsafe { _mm256_loadu_si256(ptr.add(i + nlen - 1).cast()) }
            };
            let matched = _mm256_and_si256(_mm256_cmpeq_epi8(a, first), _mm256_cmpeq_epi8(b, tail));
            let mut mask = _mm256_movemask_epi8(matched) as u32;
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                let p = i + bit;
                if nlen <= 2 || haystack[p + 1..p + nlen - 1] == needle[1..nlen - 1] {
                    return Some(p);
                }
                mask &= mask - 1;
            }
            i += 32;
        }
    }

    while i <= last {
        if haystack[i] == first_byte
            && haystack[i + nlen - 1] == tail_byte
            && (nlen <= 2 || haystack[i + 1..i + nlen - 1] == needle[1..nlen - 1])
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn find_bytes_sse2(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    use std::arch::x86_64::*;

    let nlen = needle.len();
    let last = haystack.len() - nlen;
    let first_byte = needle[0];
    let tail_byte = needle[nlen - 1];
    let ptr = haystack.as_ptr();
    let mut i = 0;

    if i + nlen + 15 <= haystack.len() {
        let first = _mm_set1_epi8(first_byte as i8);
        let tail = _mm_set1_epi8(tail_byte as i8);
        while i + nlen + 15 <= haystack.len() {
            // SAFETY: loop bound guarantees 16 readable bytes at both `i` and `i + nlen - 1`.
            let a = unsafe { _mm_loadu_si128(ptr.add(i).cast()) };
            let b = if nlen == 1 {
                a
            } else {
                unsafe { _mm_loadu_si128(ptr.add(i + nlen - 1).cast()) }
            };
            let matched = _mm_and_si128(_mm_cmpeq_epi8(a, first), _mm_cmpeq_epi8(b, tail));
            let mut mask = _mm_movemask_epi8(matched) as u32;
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                let p = i + bit;
                if nlen <= 2 || haystack[p + 1..p + nlen - 1] == needle[1..nlen - 1] {
                    return Some(p);
                }
                mask &= mask - 1;
            }
            i += 16;
        }
    }

    while i <= last {
        if haystack[i] == first_byte
            && haystack[i + nlen - 1] == tail_byte
            && (nlen <= 2 || haystack[i + 1..i + nlen - 1] == needle[1..nlen - 1])
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[cfg(target_arch = "x86_64")]
#[inline]
pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    if needle.len() > haystack.len() {
        return None;
    }
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: runtime feature check confirmed AVX2 support.
        unsafe { find_bytes_avx2(haystack, needle) }
    } else {
        // SAFETY: SSE2 is guaranteed on all x86_64 targets.
        unsafe { find_bytes_sse2(haystack, needle) }
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[inline]
pub(crate) fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[inline]
fn scan_raw_pool_chunk(
    slice: &[u8],
    ends: &[u32],
    local_start: usize,
    local_end: usize,
    row_offset: usize,
    needle: &[u8],
    on_hit: &mut impl FnMut(usize),
) {
    if local_start >= local_end || needle.is_empty() {
        return;
    }
    let end_pos = ends[local_end - 1] as usize;
    let mut row = local_start;
    let mut pos = if local_start == 0 {
        0
    } else {
        ends[local_start - 1] as usize
    };
    while row < local_end && pos + needle.len() <= end_pos {
        let Some(rel) = find_bytes(&slice[pos..end_pos], needle) else {
            break;
        };
        let hit = pos + rel;
        while ends[row] as usize <= hit {
            row += 1;
        }
        let row_end_byte = ends[row] as usize;
        if hit + needle.len() <= row_end_byte {
            on_hit(row_offset + row);
        }
        // Any later hit inside row < row_end_byte either belongs to the same matched row
        // or exceeds row_end_byte, so jumping to row + 1 preserves every valid match.
        row += 1;
        pos = row_end_byte;
    }
}

#[inline]
pub(crate) fn scan_pool_chunk(
    pool: &Pool,
    row_start: usize,
    row_end: usize,
    needle: &[u8],
    mut on_hit: impl FnMut(usize),
) {
    if row_start >= row_end || needle.is_empty() {
        return;
    }
    let base_n = pool.base_row_count();
    if row_start < base_n
        && let (Some(base_bytes), Some(base_ends)) = (&pool.base_bytes, &pool.base_ends)
    {
        scan_raw_pool_chunk(
            base_bytes.as_str().as_bytes(),
            base_ends.as_slice(),
            row_start,
            row_end.min(base_n),
            0,
            needle,
            &mut on_hit,
        );
    }
    if row_end > base_n {
        scan_raw_pool_chunk(
            pool.bytes.as_bytes(),
            &pool.ends,
            row_start.saturating_sub(base_n),
            row_end - base_n,
            base_n,
            needle,
            &mut on_hit,
        );
    }
}

pub(crate) const SIZE_UNKNOWN: u16 = u16::MAX;

/// Encodes non-negative file byte lengths into a monotonic 16-bit floating-point
/// code (exact for 0..=2047 B, <0.1% quantization error up to 16 EiB, 2 bytes/row).
#[inline]
pub(crate) fn encode_size_u16(bytes: i64) -> u16 {
    if bytes < 0 {
        return SIZE_UNKNOWN;
    }
    let b = bytes as u64;
    if b < 1024 {
        return b as u16;
    }
    let msb = 63 - b.leading_zeros();
    let shift = msb - 10;
    let exp = (shift + 1).min(62);
    let mant = ((b >> shift) & 0x3FF) as u16;
    ((exp as u16) << 10) | mant
}

/// Decodes a 16-bit size code into its approximate byte length (bucket lower bound).
#[inline]
pub(crate) fn decode_size_u16(code: u16) -> Option<u64> {
    if code == SIZE_UNKNOWN {
        return None;
    }
    if code < 1024 {
        return Some(u64::from(code));
    }
    let exp = u32::from(code >> 10);
    let shift = exp - 1;
    let sig = u64::from(1024 | (code & 0x3FF));
    Some(sig.checked_shl(shift).unwrap_or(u64::MAX))
}

pub(super) enum DeltaOutcome {
    UpToDate,
    Patched { needs_compact: bool },
    NeedsFullReload,
}

struct StagedRow {
    path: String,
    display: String,
    directory: bool,
    availability: u8,
    name: String,
    full: String,
    initials: String,
    folded: String,
    mtime: i64,
    size_bytes: i64,
}

fn strip_windows_verbatim_prefix(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    if bytes.len() >= 6
        && (bytes[0] == b'\\' || bytes[0] == b'/')
        && (bytes[1] == b'\\' || bytes[1] == b'/')
        && bytes[2] == b'?'
        && (bytes[3] == b'\\' || bytes[3] == b'/')
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
    {
        &raw[4..]
    } else {
        raw
    }
}

fn windows_drive_letter_str(raw: &str) -> Option<u8> {
    let trimmed = strip_windows_verbatim_prefix(raw.trim());
    let bytes = trimmed.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        .then(|| bytes[0].to_ascii_uppercase())
}

fn is_windows_drive_root_str(raw: &str) -> bool {
    let trimmed = strip_windows_verbatim_prefix(raw.trim());
    let bytes = trimmed.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2..].iter().all(|&b| b == b'\\' || b == b'/')
}

fn normalize_windows_path_for_prefix(raw: &str) -> String {
    strip_windows_verbatim_prefix(raw.trim())
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn windows_path_under_prefix(parent: &str, prefix: &str) -> bool {
    let p = normalize_windows_path_for_prefix(parent);
    let a = normalize_windows_path_for_prefix(prefix);
    !a.is_empty()
        && (p == a
            || p.strip_prefix(&a)
                .is_some_and(|rest| rest.starts_with('\\')))
}

fn is_windows_system_or_program_path(raw: &str) -> bool {
    let trimmed = strip_windows_verbatim_prefix(raw.trim());
    let bytes = trimmed.as_bytes();
    if !(bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':') {
        return false;
    }
    let rest = trimmed[2..].trim_start_matches(['\\', '/']);
    let Some(first_seg) = rest.split(['\\', '/']).next().filter(|s| !s.is_empty()) else {
        return false;
    };
    const SYSTEM_OR_PROGRAM_DIRS: &[&str] = &[
        "program files",
        "program files (x86)",
        "windows",
        "programdata",
        "recovery",
        "perflogs",
        "$recycle.bin",
        "system volume information",
    ];
    SYSTEM_OR_PROGRAM_DIRS
        .iter()
        .any(|dir| first_seg.eq_ignore_ascii_case(dir))
}

fn is_user_area_parent(
    parent: &str,
    parent_path: &Path,
    home: Option<&Path>,
    scope: Option<&Scope>,
) -> bool {
    if home.is_some_and(|h| {
        parent_path.starts_with(h) || crate::platform::strip_prefix_folded(parent_path, h).is_some()
    }) {
        return true;
    }
    if windows_drive_letter_str(parent).is_some() {
        if is_windows_system_or_program_path(parent)
            || is_installed_app_dir(parent_path, home)
            || crate::system_path(parent_path)
        {
            return false;
        }
        let home_drive = home
            .and_then(|h| h.to_str())
            .and_then(windows_drive_letter_str)
            .unwrap_or(b'C');
        if let Some(scope) = scope {
            return scope
                .roots
                .iter()
                .chain(&scope.allow)
                .chain(scope.content_roots.iter().flatten())
                .any(|anchor| {
                    let Some(anchor_str) = anchor.to_str() else {
                        return false;
                    };
                    if is_windows_drive_root_str(anchor_str)
                        && windows_drive_letter_str(anchor_str) == Some(home_drive)
                    {
                        return false;
                    }
                    if is_windows_system_or_program_path(anchor_str)
                        || is_installed_app_dir(anchor, home)
                    {
                        return false;
                    }
                    windows_path_under_prefix(parent, anchor_str)
                });
        }
    }
    false
}

fn compute_parent_flags(parent: &str, home: Option<&Path>, scope: Option<&Scope>) -> u8 {
    let parent_path = Path::new(parent);
    (if is_user_area_parent(parent, parent_path, home, scope) {
        USER_AREA
    } else {
        0
    }) | (if is_installed_app_dir(parent_path, home) {
        INSTALLED_APP
    } else {
        0
    }) | (if path_has_noise_or_backup_segment(parent_path)
        || scope.map_or_else(
            || crate::sensitive_path(parent_path),
            |s| s.is_sensitive_excluded(parent_path),
        )
        || scope.map_or_else(
            || {
                crate::system_path(parent_path)
                    && crate::scope_paths::curated_app_match(parent_path)
                        != Some(crate::scope_paths::CuratedMatch::Allowed)
            },
            |s| s.is_system_excluded(parent_path),
        ) {
        NOISE
    } else {
        0
    })
}

#[allow(clippy::too_many_arguments)]
fn compute_item_flags(
    pflags: u8,
    parent: &str,
    path: &str,
    display: &str,
    name: &str,
    directory: bool,
    availability: u8,
    item_kind: Kind,
    has_extra: bool,
    scope: Option<&Scope>,
) -> u8 {
    let mut flags = pflags | availability;
    if directory {
        flags |= DIRECTORY;
        if crate::index::opaque_package(Path::new(display)) {
            flags |= PACKAGE;
        }
    }
    if flags & USER_AREA != 0
        && (crate::development_noise_name(display)
            || crate::backup_or_archive_segment(display)
            || scope.map_or_else(
                || crate::sensitive_path(Path::new(display)),
                |s| s.is_sensitive_excluded(Path::new(path)),
            ))
    {
        flags |= NOISE;
    }
    if has_extra {
        flags |= HAS_EXTRA;
    }
    #[cfg(windows)]
    if item_kind != Kind::App
        || (flags & INSTALLED_APP != 0
            && is_windows_start_menu_dir(parent)
            && (directory || strip_windows_app_suffix(name).is_none()))
    {
        flags &= !INSTALLED_APP;
    }
    #[cfg(not(windows))]
    {
        let _ = (parent, name);
        if item_kind != Kind::App {
            flags &= !INSTALLED_APP;
        }
    }
    flags
}

fn compute_scope_hash(raw: Option<&str>) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let tag = if raw.is_some() { 1_u8 } else { 0_u8 };
    h ^= u64::from(tag);
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    if let Some(s) = raw {
        for &b in s.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    h
}

fn compute_home_hash(home: Option<&Path>) -> u64 {
    compute_scope_hash(home.and_then(|p| p.to_str()))
}

fn read_scope_raw_and_hash(conn: &Connection) -> Result<(Option<String>, u64)> {
    let raw: Option<String> = conn
        .prepare_cached("SELECT value FROM info WHERE key='scope'")?
        .query_row([], |row| row.get(0))
        .optional()?;
    let hash = compute_scope_hash(raw.as_deref());
    Ok((raw, hash))
}

fn parse_saved_index_scope(raw: Option<&str>) -> Option<Scope> {
    raw.and_then(|scope| serde_json::from_str::<Scope>(scope).ok())
        .filter(|scope| {
            !scope.roots.is_empty()
                && scope
                    .roots
                    .iter()
                    .chain(&scope.allow)
                    .chain(&scope.deny)
                    .all(|path| {
                        path.is_absolute()
                            && !path
                                .components()
                                .any(|part| part == std::path::Component::ParentDir)
                    })
        })
}

pub(crate) fn soa_cache_path_for(db: &Path) -> Option<PathBuf> {
    let raw = db.to_str()?;
    if raw.is_empty() || raw == ":memory:" {
        return None;
    }
    let mut os = db.as_os_str().to_os_string();
    os.push("-names.soa");
    Some(PathBuf::from(os))
}

fn pad_to_8(out: &mut Vec<u8>) {
    let rem = out.len() & 7;
    if rem != 0 {
        out.resize(out.len() + (8 - rem), 0);
    }
}

fn write_slice_bytes<T: Copy>(out: &mut Vec<u8>, slice: &[T]) {
    pad_to_8(out);
    if !slice.is_empty() {
        let byte_len = std::mem::size_of_val(slice);
        // SAFETY: `T` is a plain little-endian primitive or `#[repr(u8)]` enum with no padding.
        let raw = unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), byte_len) };
        out.extend_from_slice(raw);
    }
}

#[cfg(target_endian = "little")]
fn serialize_soa_cache(index: &NameIndex, generation: i64) -> Option<Vec<u8>> {
    debug_assert_eq!(index.tombstone_count, 0);
    let num_rows = u32::try_from(index.flags.len()).ok()?;
    let num_parents = u32::try_from(index.parent_flags.len()).ok()?;
    let names_bytes_len = u32::try_from(index.names.bytes.len()).ok()?;
    let extras_bytes_len = u32::try_from(index.extras.bytes.len()).ok()?;
    let parent_paths_bytes_len = u32::try_from(index.parent_paths.bytes.len()).ok()?;
    let parent_folded_bytes_len = u32::try_from(index.parent_folded.bytes.len()).ok()?;

    let mut payload = Vec::with_capacity(index.capacity_bytes().min(64 * 1024 * 1024));
    write_slice_bytes(&mut payload, index.base_sqlite_ids.contiguous_slice());
    write_slice_bytes(&mut payload, index.word_masks.contiguous_slice());
    write_slice_bytes(&mut payload, index.parent_ids.contiguous_slice());
    write_slice_bytes(&mut payload, index.mtime.contiguous_slice());
    write_slice_bytes(&mut payload, &index.names.ends);
    write_slice_bytes(&mut payload, &index.extras.ends);
    write_slice_bytes(&mut payload, &index.parent_paths.ends);
    write_slice_bytes(&mut payload, &index.parent_folded.ends);
    write_slice_bytes(&mut payload, index.size_codes.contiguous_slice());
    write_slice_bytes(&mut payload, index.flags.contiguous_slice());
    write_slice_bytes(&mut payload, index.kinds.contiguous_slice());
    write_slice_bytes(&mut payload, index.parent_flags.contiguous_slice());
    write_slice_bytes(&mut payload, index.names.bytes.as_bytes());
    write_slice_bytes(&mut payload, index.extras.bytes.as_bytes());
    write_slice_bytes(&mut payload, index.parent_paths.bytes.as_bytes());
    write_slice_bytes(&mut payload, index.parent_folded.bytes.as_bytes());

    let mut flags_bits = 0u32;
    if index.has_mtime {
        flags_bits |= SOA_FLAG_HAS_MTIME;
    }
    if index.has_item_size {
        flags_bits |= SOA_FLAG_HAS_ITEM_SIZE;
    }
    let latest_delta_seq = match index.loaded_delta_seq {
        Some(seq) => {
            flags_bits |= SOA_FLAG_HAS_DELTA_SEQ;
            seq
        }
        None => 0,
    };
    let home_hash = compute_home_hash(index.home.as_deref());

    let mut header = [0_u8; SOA_HEADER_BYTES];
    header[0..8].copy_from_slice(SOA_MAGIC);
    header[8..12].copy_from_slice(&SOA_FORMAT_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&flags_bits.to_le_bytes());
    header[16..24].copy_from_slice(&generation.to_le_bytes());
    header[24..32].copy_from_slice(&latest_delta_seq.to_le_bytes());
    header[32..40].copy_from_slice(&index.scope_hash.to_le_bytes());
    header[40..48].copy_from_slice(&home_hash.to_le_bytes());
    header[48..52].copy_from_slice(&num_rows.to_le_bytes());
    header[52..56].copy_from_slice(&num_parents.to_le_bytes());
    header[56..60].copy_from_slice(&names_bytes_len.to_le_bytes());
    header[60..64].copy_from_slice(&extras_bytes_len.to_le_bytes());
    header[64..68].copy_from_slice(&parent_paths_bytes_len.to_le_bytes());
    header[68..72].copy_from_slice(&parent_folded_bytes_len.to_le_bytes());
    header[72..80].copy_from_slice(&(payload.len() as u64).to_le_bytes());
    let crc = crc32_two(&header[0..80], &payload);
    header[80..84].copy_from_slice(&crc.to_le_bytes());

    let mut out = Vec::with_capacity(SOA_HEADER_BYTES + payload.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&payload);
    Some(out)
}

#[cfg(not(target_endian = "little"))]
fn serialize_soa_cache(_index: &NameIndex, _generation: i64) -> Option<Vec<u8>> {
    None
}

fn validate_pool_ends(ends: &[u32], text: &str) -> bool {
    let bytes_len = text.len();
    let mut prev = 0usize;
    for &raw_end in ends {
        let end = raw_end as usize;
        if end < prev || end > bytes_len || !text.is_char_boundary(end) {
            return false;
        }
        prev = end;
    }
    true
}

#[cfg(target_endian = "little")]
#[allow(clippy::too_many_arguments)]
fn open_mmap_soa_base(
    path: &Path,
    home: Option<&Path>,
    scope: Option<Scope>,
    expected_scope_hash: u64,
    expected_has_mtime: bool,
    expected_has_item_size: bool,
    current_generation: i64,
    budget: usize,
) -> Option<(i64, NameIndex)> {
    let region = MmapRegion::open_readonly(path, budget)?;
    let bytes = region.as_bytes();
    if bytes.len() < SOA_HEADER_BYTES || &bytes[0..8] != SOA_MAGIC {
        return None;
    }
    let read_u32 =
        |off: usize| -> u32 { u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) };
    let read_u64 =
        |off: usize| -> u64 { u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap()) };
    let read_i64 =
        |off: usize| -> i64 { i64::from_le_bytes(bytes[off..off + 8].try_into().unwrap()) };

    let format_ver = read_u32(8);
    if format_ver != SOA_FORMAT_VERSION {
        return None;
    }
    let flags_bits = read_u32(12);
    let has_mtime = (flags_bits & SOA_FLAG_HAS_MTIME) != 0;
    let has_item_size = (flags_bits & SOA_FLAG_HAS_ITEM_SIZE) != 0;
    let has_delta_seq = (flags_bits & SOA_FLAG_HAS_DELTA_SEQ) != 0;
    if has_mtime != expected_has_mtime || has_item_size != expected_has_item_size {
        return None;
    }
    let cached_gen = read_i64(16);
    if cached_gen > current_generation {
        return None;
    }
    let loaded_delta_seq = has_delta_seq.then(|| read_i64(24));
    let scope_hash = read_u64(32);
    if scope_hash != expected_scope_hash {
        return None;
    }
    let home_hash = read_u64(40);
    if home_hash != compute_home_hash(home) {
        return None;
    }
    let num_rows = read_u32(48) as usize;
    let num_parents = read_u32(52) as usize;
    let names_bytes_len = read_u32(56) as usize;
    let extras_bytes_len = read_u32(60) as usize;
    let parent_paths_bytes_len = read_u32(64) as usize;
    let parent_folded_bytes_len = read_u32(68) as usize;
    let payload_len = usize::try_from(read_u64(72)).ok()?;
    let expected_crc = read_u32(80);

    let payload = bytes.get(SOA_HEADER_BYTES..)?;
    if payload.len() != payload_len {
        return None;
    }
    if crc32_two(&bytes[0..80], payload) != expected_crc {
        return None;
    }

    let mut off = SOA_HEADER_BYTES;
    let next_slice = |cursor: &mut usize, count: usize, elem_size: usize| -> Option<usize> {
        let aligned = align8(*cursor)?;
        let len_bytes = count.checked_mul(elem_size)?;
        let end = aligned.checked_add(len_bytes)?;
        if end > bytes.len() {
            return None;
        }
        *cursor = end;
        Some(aligned)
    };

    let base_sqlite_ids_off = next_slice(&mut off, num_rows, size_of::<i64>())?;
    let word_masks_off = next_slice(&mut off, num_rows, size_of::<u64>())?;
    let parent_ids_off = next_slice(&mut off, num_rows, size_of::<u32>())?;
    let mtime_off = next_slice(&mut off, num_rows, size_of::<u32>())?;
    let names_ends_off = next_slice(&mut off, num_rows, size_of::<u32>())?;
    let extras_ends_off = next_slice(&mut off, num_rows, size_of::<u32>())?;
    let parent_paths_ends_off = next_slice(&mut off, num_parents, size_of::<u32>())?;
    let parent_folded_ends_off = next_slice(&mut off, num_parents, size_of::<u32>())?;
    let size_codes_off = next_slice(&mut off, num_rows, size_of::<u16>())?;
    let flags_off = next_slice(&mut off, num_rows, size_of::<u8>())?;
    let kinds_off = next_slice(&mut off, num_rows, size_of::<u8>())?;
    let parent_flags_off = next_slice(&mut off, num_parents, size_of::<u8>())?;
    let names_bytes_off = next_slice(&mut off, names_bytes_len, 1)?;
    let extras_bytes_off = next_slice(&mut off, extras_bytes_len, 1)?;
    let parent_paths_bytes_off = next_slice(&mut off, parent_paths_bytes_len, 1)?;
    let parent_folded_bytes_off = next_slice(&mut off, parent_folded_bytes_len, 1)?;
    if off != bytes.len() {
        return None;
    }

    // Validate `Kind` discriminants before constructing `MmapSlice<Kind>`.
    let kind_raw = &bytes[kinds_off..kinds_off + num_rows];
    if kind_raw.iter().any(|&b| b > Kind::Other as u8) {
        return None;
    }

    // SAFETY: All integer/u8 primitives accept any bit pattern; `Kind` discriminants
    // were validated <= `Kind::Other as u8` above; alignment & bounds are checked in `from_region`.
    let base_sqlite_ids =
        unsafe { MmapSlice::<i64>::from_region(&region, base_sqlite_ids_off, num_rows)? };
    let word_masks = unsafe { MmapSlice::<u64>::from_region(&region, word_masks_off, num_rows)? };
    let parent_ids = unsafe { MmapSlice::<u32>::from_region(&region, parent_ids_off, num_rows)? };
    let mtime = unsafe { MmapSlice::<u32>::from_region(&region, mtime_off, num_rows)? };
    let names_ends = unsafe { MmapSlice::<u32>::from_region(&region, names_ends_off, num_rows)? };
    let extras_ends = unsafe { MmapSlice::<u32>::from_region(&region, extras_ends_off, num_rows)? };
    let parent_paths_ends =
        unsafe { MmapSlice::<u32>::from_region(&region, parent_paths_ends_off, num_parents)? };
    let parent_folded_ends =
        unsafe { MmapSlice::<u32>::from_region(&region, parent_folded_ends_off, num_parents)? };
    let size_codes = unsafe { MmapSlice::<u16>::from_region(&region, size_codes_off, num_rows)? };
    let flags = unsafe { MmapSlice::<u8>::from_region(&region, flags_off, num_rows)? };
    let kinds = unsafe { MmapSlice::<Kind>::from_region(&region, kinds_off, num_rows)? };
    let parent_flags =
        unsafe { MmapSlice::<u8>::from_region(&region, parent_flags_off, num_parents)? };

    let names_bytes = MmapStr::from_region(&region, names_bytes_off, names_bytes_len)?;
    let extras_bytes = MmapStr::from_region(&region, extras_bytes_off, extras_bytes_len)?;
    let parent_paths_bytes =
        MmapStr::from_region(&region, parent_paths_bytes_off, parent_paths_bytes_len)?;
    let parent_folded_bytes =
        MmapStr::from_region(&region, parent_folded_bytes_off, parent_folded_bytes_len)?;

    // Structural invariants: strictly sorted SQLite IDs, valid parent indices, monotonic UTF-8 pool ends.
    if base_sqlite_ids.as_slice().windows(2).any(|w| w[0] >= w[1]) {
        return None;
    }
    if parent_ids
        .as_slice()
        .iter()
        .any(|&pid| (pid as usize) >= num_parents)
    {
        return None;
    }
    if !validate_pool_ends(names_ends.as_slice(), names_bytes.as_str())
        || !validate_pool_ends(extras_ends.as_slice(), extras_bytes.as_str())
        || !validate_pool_ends(parent_paths_ends.as_slice(), parent_paths_bytes.as_str())
        || !validate_pool_ends(parent_folded_ends.as_slice(), parent_folded_bytes.as_str())
    {
        return None;
    }

    let names = Pool::from_mmap(names_bytes, names_ends);
    let extras = Pool::from_mmap(extras_bytes, extras_ends);
    let parent_paths = Pool::from_mmap(parent_paths_bytes, parent_paths_ends);
    let parent_folded = Pool::from_mmap(parent_folded_bytes, parent_folded_ends);

    // Every row marked HAS_EXTRA must contain two NUL delimiters inside `extras`.
    for (id, &flag) in flags.as_slice().iter().enumerate() {
        if flag & HAS_EXTRA != 0 {
            let extra = extras.get(id);
            let (_, rest) = extra.split_once('\0')?;
            rest.split_once('\0')?;
        }
    }

    let index = NameIndex {
        names,
        extras,
        parent_ids: Col::from_mmap(parent_ids),
        flags: Col::from_mmap(flags),
        kinds: Col::from_mmap(kinds),
        mtime: Col::from_mmap(mtime),
        size_codes: Col::from_mmap(size_codes),
        parent_paths,
        parent_folded,
        parent_flags: Col::from_mmap(parent_flags),
        word_masks: Col::from_mmap(word_masks),
        tombstones: Vec::new(),
        tombstone_count: 0,
        base_sqlite_ids: Col::from_mmap(base_sqlite_ids),
        tail_id_map: HashMap::new(),
        parent_hash_first: HashMap::new(),
        parent_hash_overflow: Vec::new(),
        loaded_delta_seq,
        scope,
        scope_hash,
        home: home.map(Path::to_path_buf),
        has_mtime,
        has_item_size,
        budget,
    };
    if index.capacity_bytes() > budget {
        return None;
    }
    Some((cached_gen, index))
}

#[cfg(not(target_endian = "little"))]
#[allow(clippy::too_many_arguments)]
fn open_mmap_soa_base(
    _path: &Path,
    _home: Option<&Path>,
    _scope: Option<Scope>,
    _expected_scope_hash: u64,
    _expected_has_mtime: bool,
    _expected_has_item_size: bool,
    _current_generation: i64,
    _budget: usize,
) -> Option<(i64, NameIndex)> {
    None
}

#[derive(Default)]
pub(crate) struct NameIndex {
    pub(crate) names: Pool,
    // Sparse data in a byte pool: original display (when it differs), full
    // pinyin, initials. Rows without any of these have an empty slice.
    pub(crate) extras: Pool,
    pub(crate) parent_ids: Col<u32>,
    pub(crate) flags: Col<u8>,
    pub(crate) kinds: Col<Kind>,
    pub(crate) mtime: Col<u32>,
    pub(crate) size_codes: Col<u16>,
    pub(crate) parent_paths: Pool,
    pub(crate) parent_folded: Pool,
    pub(crate) parent_flags: Col<u8>,
    pub(crate) word_masks: Col<u64>,
    tombstones: Vec<u64>,
    tombstone_count: usize,
    base_sqlite_ids: Col<i64>,
    tail_id_map: HashMap<i64, u32>,
    parent_hash_first: HashMap<u64, u32>,
    parent_hash_overflow: Vec<(u64, u32)>,
    loaded_delta_seq: Option<i64>,
    scope: Option<Scope>,
    scope_hash: u64,
    home: Option<PathBuf>,
    has_mtime: bool,
    has_item_size: bool,
    budget: usize,
}

struct Word<'a> {
    text: &'a str,
    legacy: Option<pinyin::LegacyReading>,
    fts_text: Option<Cow<'a, str>>,
}

impl Word<'_> {
    fn matches_fts(&self, value: &str) -> bool {
        self.fts_text
            .as_deref()
            .is_some_and(|text| find_bytes(fold_sigma(value).as_bytes(), text.as_bytes()).is_some())
    }

    fn matches_path(&self, parent: &str, name: &str) -> bool {
        contains_path(parent, name, self.text)
            || self
                .fts_text
                .as_deref()
                .is_some_and(|text| contains_path(&fold_sigma(parent), &fold_sigma(name), text))
    }
}

const MATCHED_NAME: u8 = 0;
const MATCHED_PINYIN: u8 = 1;
const MATCHED_PATH: u8 = 2;

#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum RankScore {
    Relevance(bool, u8, u8, u16, bool, bool, Reverse<u32>, u8, usize),
    Explicit {
        is_weak_path: bool,
        missing_primary: bool,
        primary_key: u32,
        secondary_key: u32,
        display_chars: usize,
    },
}

// Path-only separation, worst tier, best filename tier, and total tier come first
// in relevance mode; explicit time/size sorts use `RankScore::Explicit` with
// direct-before-weak-path separation and strict `NULLS LAST` ordering.
struct Ranked<'a> {
    score: RankScore,
    matched_by: u8,
    parent: &'a str,
    display: &'a str,
    id: usize,
}

impl Ranked<'_> {
    #[inline]
    fn is_weak_path(&self) -> bool {
        match self.score {
            RankScore::Relevance(path_only, ..) => path_only,
            RankScore::Explicit { is_weak_path, .. } => is_weak_path,
        }
    }

    #[inline]
    fn relevance_all_name_tiers(&self) -> bool {
        matches!(self.score, RankScore::Relevance(false, worst, ..) if worst < 4)
    }
}

impl PartialEq for Ranked<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Ranked<'_> {}

impl Ord for Ranked<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .cmp(&other.score)
            .then_with(|| {
                if self.parent == other.parent {
                    self.display.cmp(other.display)
                } else {
                    self.parent
                        .bytes()
                        .chain(self.display.bytes())
                        .cmp(other.parent.bytes().chain(other.display.bytes()))
                }
            })
            .then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for Ranked<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl NameIndex {
    pub(crate) fn parent_folded_str(&self, parent_id: usize) -> &str {
        let folded = self.parent_folded.get(parent_id);
        if !folded.is_empty() {
            folded
        } else {
            self.parent_paths.get(parent_id)
        }
    }

    #[cfg(test)]
    pub(crate) fn is_mmap_backed(&self) -> bool {
        self.names.base_bytes.is_some()
    }

    #[inline]
    pub(crate) fn is_tombstoned(&self, id: usize) -> bool {
        let word = id >> 6;
        word < self.tombstones.len() && ((self.tombstones[word] >> (id & 63)) & 1) != 0
    }

    #[inline]
    fn mark_tombstone(&mut self, id: usize) {
        let word = id >> 6;
        if word >= self.tombstones.len() {
            self.tombstones.resize(word + 1, 0);
        }
        let bit = 1u64 << (id & 63);
        if self.tombstones[word] & bit == 0 {
            self.tombstones[word] |= bit;
            self.tombstone_count += 1;
        }
    }

    #[inline]
    fn lookup_sqlite_id(&self, sqlite_id: i64) -> Option<usize> {
        if let Some(&dense) = self.tail_id_map.get(&sqlite_id) {
            return Some(dense as usize);
        }
        self.base_sqlite_ids
            .contiguous_slice()
            .binary_search(&sqlite_id)
            .ok()
    }

    fn ensure_parent_hash_index(&mut self) {
        if !self.parent_hash_first.is_empty() || self.parent_flags.is_empty() {
            return;
        }
        let num_parents = self.parent_flags.len();
        self.parent_hash_first.reserve(num_parents);
        for pid in 0..num_parents {
            let h = fnv1a_64(self.parent_paths.get(pid).as_bytes());
            match self.parent_hash_first.entry(h) {
                Entry::Vacant(e) => {
                    e.insert(pid as u32);
                }
                Entry::Occupied(_) => {
                    self.parent_hash_overflow.push((h, pid as u32));
                }
            }
        }
    }

    fn find_parent(&self, parent: &str) -> Option<u32> {
        let h = fnv1a_64(parent.as_bytes());
        if let Some(&pid) = self.parent_hash_first.get(&h) {
            if self.parent_paths.get(pid as usize) == parent {
                return Some(pid);
            }
            for &(oh, opid) in &self.parent_hash_overflow {
                if oh == h && self.parent_paths.get(opid as usize) == parent {
                    return Some(opid);
                }
            }
        }
        None
    }

    fn register_parent(&mut self, parent: &str, pid: u32) {
        let h = fnv1a_64(parent.as_bytes());
        match self.parent_hash_first.entry(h) {
            Entry::Vacant(e) => {
                e.insert(pid);
            }
            Entry::Occupied(_) => {
                self.parent_hash_overflow.push((h, pid));
            }
        }
    }

    pub(crate) fn tombstone_count(&self) -> usize {
        self.tombstone_count
    }

    pub(crate) fn total_rows(&self) -> usize {
        self.flags.len()
    }

    pub(crate) fn delta_seq(&self) -> Option<i64> {
        self.loaded_delta_seq
    }

    pub(crate) fn scope_hash(&self) -> u64 {
        self.scope_hash
    }

    pub(crate) fn needs_compaction(&self) -> bool {
        let total = self.flags.len();
        if total == 0 {
            return false;
        }
        let base_rows = self.base_sqlite_ids.len();
        let tail_rows = total.saturating_sub(base_rows);
        self.tombstone_count.saturating_mul(100) > total.saturating_mul(COMPACT_TOMBSTONE_PERCENT)
            || (base_rows > 0
                && self.tombstone_count.saturating_mul(100)
                    > base_rows.saturating_mul(COMPACT_TOMBSTONE_PERCENT))
            || tail_rows > MAX_INCREMENTAL_DELTA_ROWS
    }

    /// Checks whether the persisted `scope` JSON in SQLite changed since this snapshot was
    /// loaded; if so, refreshes `self.scope` and recomputes all `NOISE` bits in place without
    /// requiring a restart or full SQLite reload.
    pub(crate) fn refresh_scope_if_changed(&mut self, conn: &Connection) -> Result<bool> {
        let (raw, new_hash) = read_scope_raw_and_hash(conn)?;
        if new_hash == self.scope_hash {
            return Ok(false);
        }
        self.scope = parse_saved_index_scope(raw.as_deref());
        self.scope_hash = new_hash;

        // Materialize copy-on-write flags columns if this index was zero-copy mmap-backed.
        let num_parents = self.parent_flags.len();
        {
            let pflags_vec = self.parent_flags.materialize_mut();
            for (pid, slot) in pflags_vec.iter_mut().enumerate().take(num_parents) {
                let parent = self.parent_paths.get(pid);
                *slot = compute_parent_flags(parent, self.home.as_deref(), self.scope.as_ref());
            }
        }

        let total_rows = self.flags.len();
        let has_tombstones = self.tombstone_count != 0;
        let mut path_buf = String::new();
        let mut flags_vec = std::mem::take(self.flags.materialize_mut());
        for (id, slot) in flags_vec.iter_mut().enumerate().take(total_rows) {
            if has_tombstones && self.is_tombstoned(id) {
                continue;
            }
            let pid = self.parent_ids[id] as usize;
            let pflags = self.parent_flags[pid];
            let mut f = (*slot & !(NOISE | USER_AREA)) | (pflags & USER_AREA);
            if pflags & NOISE != 0 {
                f |= NOISE;
            } else if f & USER_AREA != 0 {
                let name = self.names.get(id);
                let display = if f & HAS_EXTRA != 0 {
                    let extra = self.extras.get(id);
                    let (disp, _) = extra.split_once('\0').unwrap_or(("", ""));
                    if disp.is_empty() { name } else { disp }
                } else {
                    name
                };
                let is_item_noise = crate::development_noise_name(display)
                    || crate::backup_or_archive_segment(display)
                    || match self.scope.as_ref() {
                        None => crate::sensitive_path(Path::new(display)),
                        Some(scope) => {
                            let parent = self.parent_paths.get(pid);
                            path_buf.clear();
                            path_buf.push_str(parent);
                            path_buf.push_str(display);
                            scope.is_sensitive_excluded(Path::new(&path_buf))
                        }
                    };
                if is_item_noise {
                    f |= NOISE;
                }
            }
            *slot = f;
        }
        *self.flags.materialize_mut() = flags_vec;
        Ok(true)
    }

    pub(crate) fn load(
        db: &Path,
        cancel: &AtomicBool,
        budget: usize,
    ) -> Result<Option<(i64, Self)>> {
        Self::load_inner(db, cancel, budget, false)
    }

    pub(super) fn load_compacted(
        db: &Path,
        cancel: &AtomicBool,
        budget: usize,
    ) -> Result<Option<(i64, Self)>> {
        Self::load_inner(db, cancel, budget, true)
    }

    fn load_inner(
        db: &Path,
        cancel: &AtomicBool,
        budget: usize,
        force_rebuild: bool,
    ) -> Result<Option<(i64, Self)>> {
        let home =
            crate::platform::home_env().and_then(|home| crate::absolute(Path::new(&home)).ok());
        let conn = open_read(db)?;
        let tx = conn.unchecked_transaction()?;
        let (scope_raw, scope_hash) = read_scope_raw_and_hash(&tx)?;
        let scope = parse_saved_index_scope(scope_raw.as_deref());
        let Some(generation) = super::name_generation(&tx)? else {
            return Ok(None);
        };
        let loaded_delta_seq = super::latest_delta_seq(&tx)?;
        #[cfg(test)]
        super::maybe_pause_load_for_test(db);
        if cancel.load(Relaxed) {
            return Ok(None);
        }
        let effective_budget = budget.min(u32::MAX as usize);
        let has_mtime = super::has_mtime(&tx)?;
        let has_item_size = super::has_item_size(&tx)?;

        // Cold-start fast path: attempt zero-copy read-only `mmap` of `<db>-names.soa`,
        // overlaying any pending `item_delta` changes in RAM without rescanning SQLite.
        let cache_path = soa_cache_path_for(db);
        if !force_rebuild
            && let Some(ref soa_path) = cache_path
            && let Some((cached_gen, mut cached_index)) = open_mmap_soa_base(
                soa_path,
                home.as_deref(),
                scope.clone(),
                scope_hash,
                has_mtime,
                has_item_size,
                generation,
                effective_budget,
            )
        {
            if cached_gen == generation && cached_index.loaded_delta_seq == loaded_delta_seq {
                return Ok(Some((generation, cached_index)));
            }
            if cached_index.loaded_delta_seq.is_some()
                && loaded_delta_seq.is_some()
                && matches!(
                    cached_index.apply_deltas(&tx)?,
                    DeltaOutcome::UpToDate
                        | DeltaOutcome::Patched {
                            needs_compact: false
                        }
                )
                && !cached_index.needs_compaction()
            {
                return Ok(Some((generation, cached_index)));
            }
        }

        let mut index = Self {
            loaded_delta_seq,
            scope,
            scope_hash,
            home,
            has_mtime,
            has_item_size,
            budget: effective_budget,
            ..Self::default()
        };
        let mut used_bytes = 0usize;
        let mtime_col = if has_mtime { "i.mtime" } else { "0" };
        let (size_col, size_join) = if has_item_size {
            ("coalesce(s.bytes,-1)", "LEFT JOIN item_size s ON s.id=i.id")
        } else {
            ("-1", "")
        };
        let mut stmt = tx.prepare(&format!(
            "SELECT i.id,i.path,i.display,i.kind,i.availability,i.name,i.full,i.initials,i.searchable_path,{mtime_col},{size_col}
             FROM item i {size_join} WHERE i.availability<>'unverified' ORDER BY i.id"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if cancel.load(Relaxed) {
                return Ok(None);
            }
            let sqlite_id: i64 = row.get(0)?;
            let path = row.get_ref(1)?.as_str()?;
            let display = row.get_ref(2)?.as_str()?;
            let directory = row.get_ref(3)?.as_str()? == "directory";
            let availability = match row.get_ref(4)?.as_str()? {
                "local" => LOCAL,
                "provider_metadata_only" => PROVIDER,
                "placeholder" => PLACEHOLDER,
                _ => return Ok(None),
            };
            let name = row.get_ref(5)?.as_str()?;
            let full = row.get_ref(6)?.as_str()?;
            let initials = row.get_ref(7)?.as_str()?;
            let folded = row.get_ref(8)?.as_str()?;
            let mtime: i64 = row.get(9)?;
            let size_bytes: i64 = row.get(10)?;
            // In a Lumen catalog the two spellings share a parent boundary.
            // Fall back for unfamiliar rows instead of changing their paths.
            let (Some(parent), Some(folded_parent)) =
                (path.strip_suffix(display), folded.strip_suffix(name))
            else {
                return Ok(None);
            };
            if [path, display, name, full, initials, folded]
                .iter()
                .any(|s| s.contains('\0'))
            {
                return Ok(None);
            }
            let existing_parent = index.find_parent(parent);
            if let Some(parent_id) = existing_parent
                && index.parent_folded_str(parent_id as usize) != folded_parent
            {
                return Ok(None);
            }
            let new_parent_bytes = if existing_parent.is_none() {
                if u32::try_from(index.parent_flags.len()).is_err() {
                    return Ok(None);
                }
                let folded_len = if folded_parent != parent {
                    folded_parent.len()
                } else {
                    0
                };
                let Some(parent_bytes) = parent
                    .len()
                    .checked_add(folded_len)
                    .and_then(|n| n.checked_add(size_of::<u32>() * 2 + size_of::<u8>()))
                else {
                    return Ok(None);
                };
                parent_bytes
            } else {
                0
            };
            let has_extra = !(name == display && full.is_empty() && initials.is_empty());
            let extras_bytes = if has_extra {
                let disp_len = if name != display { display.len() } else { 0 };
                let Some(n) = disp_len
                    .checked_add(full.len())
                    .and_then(|n| n.checked_add(initials.len()))
                    .and_then(|n| n.checked_add(2))
                else {
                    return Ok(None);
                };
                n
            } else {
                0
            };
            let fixed_row_bytes = size_of::<u32>() * 4
                + size_of::<u64>()
                + size_of::<i64>()
                + size_of::<u16>()
                + size_of::<u8>()
                + size_of::<Kind>();
            let Some(next_used) = used_bytes
                .checked_add(new_parent_bytes)
                .and_then(|n| n.checked_add(name.len()))
                .and_then(|n| n.checked_add(extras_bytes))
                .and_then(|n| n.checked_add(fixed_row_bytes))
            else {
                return Ok(None);
            };
            if next_used > effective_budget {
                return Ok(None);
            }
            let parent_id = if let Some(parent_id) = existing_parent {
                parent_id
            } else {
                let pflags =
                    compute_parent_flags(parent, index.home.as_deref(), index.scope.as_ref());
                let id = index.parent_flags.len() as u32;
                if !index.parent_paths.try_push(&[parent], effective_budget) {
                    return Ok(None);
                }
                let folded_pieces: &[&str] = if folded_parent != parent {
                    &[folded_parent]
                } else {
                    &[]
                };
                if !index
                    .parent_folded
                    .try_push(folded_pieces, effective_budget)
                {
                    return Ok(None);
                }
                index.parent_flags.push_build(pflags);
                index.register_parent(parent, id);
                id
            };
            let pflags = index.parent_flags[parent_id as usize];
            if !index.names.try_push(&[name], effective_budget) {
                return Ok(None);
            }
            if !has_extra {
                if !index.extras.try_push(&[], effective_budget) {
                    return Ok(None);
                }
            } else if !index.extras.try_push(
                &[
                    if name != display { display } else { "" },
                    "\0",
                    full,
                    "\0",
                    initials,
                ],
                effective_budget,
            ) {
                return Ok(None);
            }
            used_bytes = next_used;
            let item_kind = Kind::classify(name, directory);
            let flags = compute_item_flags(
                pflags,
                parent,
                path,
                display,
                name,
                directory,
                availability,
                item_kind,
                has_extra,
                index.scope.as_ref(),
            );
            let word_mask = if display.is_ascii() && name.len() == display.len() {
                compute_word_mask(display)
            } else {
                0
            };
            index.parent_ids.push_build(parent_id);
            index.flags.push_build(flags);
            index.kinds.push_build(item_kind);
            index
                .mtime
                .push_build(mtime.clamp(0, i64::from(u32::MAX)) as u32);
            index.size_codes.push_build(encode_size_u16(size_bytes));
            index.word_masks.push_build(word_mask);
            index.base_sqlite_ids.push_build(sqlite_id);
            if index.capacity_bytes() > effective_budget {
                return Ok(None);
            }
        }
        index.names.shrink_to_fit();
        index.extras.shrink_to_fit();
        index.parent_ids.shrink_to_fit();
        index.flags.shrink_to_fit();
        index.kinds.shrink_to_fit();
        index.mtime.shrink_to_fit();
        index.size_codes.shrink_to_fit();
        index.word_masks.shrink_to_fit();
        index.base_sqlite_ids.shrink_to_fit();
        index.parent_paths.shrink_to_fit();
        index.parent_folded.shrink_to_fit();
        index.parent_flags.shrink_to_fit();
        index.parent_hash_first.shrink_to_fit();
        index.parent_hash_overflow.shrink_to_fit();

        // Persist private 0o600 aligned flat cache `<db>-names.soa` for instant mmap cold start.
        if let Some(ref soa_path) = cache_path
            && let Some(bytes) = serialize_soa_cache(&index, generation)
        {
            let _ = crate::vector::write_private_sidecar(soa_path, &bytes);
        }
        Ok(Some((generation, index)))
    }

    /// Incrementally patches `self` from `item_delta` rows since `self.loaded_delta_seq`.
    /// Validates every fetched row and budget constraint before mutating any column so
    /// failure leaves the warm snapshot intact and cleanly requests a full reload.
    pub(super) fn apply_deltas(&mut self, conn: &Connection) -> Result<DeltaOutcome> {
        self.refresh_scope_if_changed(conn)?;
        let Some(since_seq) = self.loaded_delta_seq else {
            return Ok(DeltaOutcome::NeedsFullReload);
        };
        if since_seq < super::delta_floor(conn)? {
            return Ok(DeltaOutcome::NeedsFullReload);
        }
        let mut delta_stmt = conn.prepare_cached(
            "SELECT seq, item_id FROM item_delta WHERE seq > ?1 ORDER BY seq LIMIT ?2",
        )?;
        let limit = (MAX_INCREMENTAL_DELTA_ROWS + 1) as i64;
        let mut rows = delta_stmt.query(rusqlite::params![since_seq, limit])?;
        let mut max_seq = since_seq;
        let mut count = 0usize;
        let mut item_ids = Vec::new();
        while let Some(row) = rows.next()? {
            count += 1;
            if count > MAX_INCREMENTAL_DELTA_ROWS {
                return Ok(DeltaOutcome::NeedsFullReload);
            }
            max_seq = row.get(0)?;
            item_ids.push(row.get::<_, i64>(1)?);
        }
        drop(rows);
        if count == 0 {
            return Ok(DeltaOutcome::UpToDate);
        }
        self.ensure_parent_hash_index();
        item_ids.sort_unstable();
        item_ids.dedup();

        let sql = match (self.has_mtime, self.has_item_size) {
            (true, true) => {
                "SELECT i.path,i.display,i.kind,i.availability,i.name,i.full,i.initials,i.searchable_path,i.mtime,coalesce(s.bytes,-1)
                 FROM item i LEFT JOIN item_size s ON s.id=i.id
                 WHERE i.id=?1 AND i.availability<>'unverified'"
            }
            (true, false) => {
                "SELECT i.path,i.display,i.kind,i.availability,i.name,i.full,i.initials,i.searchable_path,i.mtime,-1
                 FROM item i WHERE i.id=?1 AND i.availability<>'unverified'"
            }
            (false, true) => {
                "SELECT i.path,i.display,i.kind,i.availability,i.name,i.full,i.initials,i.searchable_path,0,coalesce(s.bytes,-1)
                 FROM item i LEFT JOIN item_size s ON s.id=i.id
                 WHERE i.id=?1 AND i.availability<>'unverified'"
            }
            (false, false) => {
                "SELECT i.path,i.display,i.kind,i.availability,i.name,i.full,i.initials,i.searchable_path,0,-1
                 FROM item i WHERE i.id=?1 AND i.availability<>'unverified'"
            }
        };
        let mut fetch_stmt = conn.prepare_cached(sql)?;
        let mut staged = Vec::<(i64, Option<StagedRow>)>::with_capacity(item_ids.len());
        let mut extra_bytes = 0usize;
        let mut new_parents_seen = HashMap::<String, String>::new();

        for sqlite_id in item_ids {
            let fetched: Option<StagedRow> = fetch_stmt
                .query_row([sqlite_id], |row| {
                    let availability = match row.get_ref(3)?.as_str()? {
                        "local" => LOCAL,
                        "provider_metadata_only" => PROVIDER,
                        "placeholder" => PLACEHOLDER,
                        _ => u8::MAX,
                    };
                    Ok(StagedRow {
                        path: row.get(0)?,
                        display: row.get(1)?,
                        directory: row.get_ref(2)?.as_str()? == "directory",
                        availability,
                        name: row.get(4)?,
                        full: row.get(5)?,
                        initials: row.get(6)?,
                        folded: row.get(7)?,
                        mtime: row.get(8)?,
                        size_bytes: row.get(9)?,
                    })
                })
                .optional()?;
            if let Some(ref r) = fetched {
                if r.availability == u8::MAX {
                    return Ok(DeltaOutcome::NeedsFullReload);
                }
                let (Some(parent), Some(folded_parent)) = (
                    r.path.strip_suffix(r.display.as_str()),
                    r.folded.strip_suffix(r.name.as_str()),
                ) else {
                    return Ok(DeltaOutcome::NeedsFullReload);
                };
                if [
                    r.path.as_str(),
                    r.display.as_str(),
                    r.name.as_str(),
                    r.full.as_str(),
                    r.initials.as_str(),
                    r.folded.as_str(),
                ]
                .iter()
                .any(|s| s.contains('\0'))
                {
                    return Ok(DeltaOutcome::NeedsFullReload);
                }
                if let Some(parent_id) = self.find_parent(parent) {
                    if self.parent_folded_str(parent_id as usize) != folded_parent {
                        return Ok(DeltaOutcome::NeedsFullReload);
                    }
                } else if let Some(seen_folded) = new_parents_seen.get(parent) {
                    if seen_folded != folded_parent {
                        return Ok(DeltaOutcome::NeedsFullReload);
                    }
                } else {
                    let total_parents = self.parent_flags.len() + new_parents_seen.len();
                    if u32::try_from(total_parents).is_err() {
                        return Ok(DeltaOutcome::NeedsFullReload);
                    }
                    let folded_len = if folded_parent != parent {
                        folded_parent.len()
                    } else {
                        0
                    };
                    extra_bytes = extra_bytes
                        .saturating_add(parent.len())
                        .saturating_add(folded_len)
                        .saturating_add(size_of::<u32>() * 2 + size_of::<u8>());
                    new_parents_seen.insert(parent.to_owned(), folded_parent.to_owned());
                }
                let has_extra =
                    !(r.name == r.display && r.full.is_empty() && r.initials.is_empty());
                let row_extra = if has_extra {
                    let disp_len = if r.name != r.display {
                        r.display.len()
                    } else {
                        0
                    };
                    disp_len + r.full.len() + r.initials.len() + 2
                } else {
                    0
                };
                let fixed_row = size_of::<u32>() * 4
                    + size_of::<u64>()
                    + size_of::<u16>()
                    + size_of::<u8>()
                    + size_of::<Kind>()
                    + size_of::<i64>()
                    + size_of::<u32>();
                extra_bytes = extra_bytes
                    .saturating_add(r.name.len())
                    .saturating_add(row_extra)
                    .saturating_add(fixed_row);
            }
            staged.push((sqlite_id, fetched));
        }

        if self.flags.len().saturating_add(staged.len()) >= u32::MAX as usize
            || self.capacity_bytes().saturating_add(extra_bytes) > self.budget
        {
            return Ok(DeltaOutcome::NeedsFullReload);
        }

        // Apply staged mutations atomically.
        for (sqlite_id, row_opt) in staged {
            if let Some(old_dense) = self.lookup_sqlite_id(sqlite_id) {
                self.mark_tombstone(old_dense);
            }
            let Some(r) = row_opt else {
                self.tail_id_map.remove(&sqlite_id);
                continue;
            };
            let parent = r
                .path
                .strip_suffix(r.display.as_str())
                .expect("validated parent suffix");
            let folded_parent = r
                .folded
                .strip_suffix(r.name.as_str())
                .expect("validated folded parent suffix");
            let parent_id = if let Some(pid) = self.find_parent(parent) {
                pid
            } else {
                let pflags =
                    compute_parent_flags(parent, self.home.as_deref(), self.scope.as_ref());
                let pid = self.parent_flags.len() as u32;
                if !self.parent_paths.try_push_tail(&[parent], self.budget) {
                    return Ok(DeltaOutcome::NeedsFullReload);
                }
                let folded_pieces: &[&str] = if folded_parent != parent {
                    &[folded_parent]
                } else {
                    &[]
                };
                if !self.parent_folded.try_push_tail(folded_pieces, self.budget) {
                    return Ok(DeltaOutcome::NeedsFullReload);
                }
                self.parent_flags.push_tail(pflags);
                self.register_parent(parent, pid);
                pid
            };
            let pflags = self.parent_flags[parent_id as usize];
            let has_extra = !(r.name == r.display && r.full.is_empty() && r.initials.is_empty());
            if !self.names.try_push_tail(&[&r.name], self.budget) {
                return Ok(DeltaOutcome::NeedsFullReload);
            }
            if !has_extra {
                if !self.extras.try_push_tail(&[], self.budget) {
                    return Ok(DeltaOutcome::NeedsFullReload);
                }
            } else if !self.extras.try_push_tail(
                &[
                    if r.name != r.display {
                        r.display.as_str()
                    } else {
                        ""
                    },
                    "\0",
                    r.full.as_str(),
                    "\0",
                    r.initials.as_str(),
                ],
                self.budget,
            ) {
                return Ok(DeltaOutcome::NeedsFullReload);
            }
            let item_kind = Kind::classify(&r.name, r.directory);
            let flags = compute_item_flags(
                pflags,
                parent,
                &r.path,
                &r.display,
                &r.name,
                r.directory,
                r.availability,
                item_kind,
                has_extra,
                self.scope.as_ref(),
            );
            let word_mask = if r.display.is_ascii() && r.name.len() == r.display.len() {
                compute_word_mask(&r.display)
            } else {
                0
            };
            let new_dense = self.flags.len() as u32;
            self.parent_ids.push_tail(parent_id);
            self.flags.push_tail(flags);
            self.kinds.push_tail(item_kind);
            self.mtime
                .push_tail(r.mtime.clamp(0, i64::from(u32::MAX)) as u32);
            self.size_codes.push_tail(encode_size_u16(r.size_bytes));
            self.word_masks.push_tail(word_mask);
            self.tail_id_map.insert(sqlite_id, new_dense);
        }
        self.loaded_delta_seq = Some(max_seq);
        Ok(DeltaOutcome::Patched {
            needs_compact: self.needs_compaction(),
        })
    }

    pub(super) fn capacity_bytes(&self) -> usize {
        self.names.capacity_bytes()
            + self.extras.capacity_bytes()
            + self.parent_ids.capacity_bytes()
            + self.flags.capacity_bytes()
            + self.kinds.capacity_bytes()
            + self.mtime.capacity_bytes()
            + self.size_codes.capacity_bytes()
            + self.word_masks.capacity_bytes()
            + capacity_bytes(&self.tombstones)
            + self.base_sqlite_ids.capacity_bytes()
            + self.tail_id_map.capacity() * (size_of::<i64>() + size_of::<u32>() + 1)
            + self.parent_paths.capacity_bytes()
            + self.parent_folded.capacity_bytes()
            + self.parent_flags.capacity_bytes()
            + self.parent_hash_first.capacity() * (size_of::<u64>() + size_of::<u32>() + 1)
            + capacity_bytes(&self.parent_hash_overflow)
    }

    pub(crate) fn extras(&self, id: usize) -> (&str, &str, &str) {
        if self.flags[id] & HAS_EXTRA == 0 {
            return ("", "", "");
        }
        let value = self.extras.get(id);
        let (display, keys) = value.split_once('\0').unwrap();
        let (full, initials) = keys.split_once('\0').unwrap();
        (display, full, initials)
    }

    fn name_tier(&self, id: usize, word: &Word<'_>) -> Option<u8> {
        let name = self.names.get(id);
        let text = word.text;
        if name == text
            || (self.flags[id] & INSTALLED_APP != 0
                && strip_installed_app_suffix(name) == Some(text))
        {
            return Some(0);
        }
        if name.starts_with(text) {
            return Some(1);
        }
        if find_bytes(name.as_bytes(), text.as_bytes()).is_some() {
            return Some(2);
        }
        if self.flags[id] & HAS_EXTRA != 0 {
            let (_, full, initials) = self.extras(id);
            let tbytes = text.as_bytes();
            if find_bytes(full.as_bytes(), tbytes).is_some()
                || find_bytes(initials.as_bytes(), tbytes).is_some()
                || word.legacy.as_ref().is_some_and(|legacy| {
                    let key = if legacy.initials { initials } else { full };
                    find_bytes(key.as_bytes(), legacy.key.as_bytes()).is_some()
                        && legacy
                            .phrases
                            .iter()
                            .all(|phrase| find_bytes(name.as_bytes(), phrase.as_bytes()).is_some())
                })
            {
                return Some(3);
            }
            if word.matches_fts(name) || word.matches_fts(full) || word.matches_fts(initials) {
                return Some(4);
            }
            return None;
        }
        word.matches_fts(name).then_some(4)
    }

    fn finish_hits(&self, heap: BinaryHeap<Ranked<'_>>) -> Vec<Hit> {
        heap.into_sorted_vec()
            .into_iter()
            .map(|row| {
                let flags = self.flags[row.id];
                let is_dir = flags & DIRECTORY != 0;
                let mtime = self.mtime[row.id];
                let path = [row.parent, row.display].concat();
                Hit {
                    path,
                    name: row.display.to_owned(),
                    kind: if is_dir { "directory" } else { "file" }.to_owned(),
                    availability: match flags & (PROVIDER | PLACEHOLDER) {
                        PROVIDER => "provider_metadata_only",
                        PLACEHOLDER => "placeholder",
                        _ => "local",
                    }
                    .to_owned(),
                    matched_by: match row.matched_by {
                        MATCHED_PATH => "path",
                        MATCHED_PINYIN => "pinyin",
                        _ => "name",
                    }
                    .to_owned(),
                    snippet: None,
                    document_stamp: None,
                    pdf_page: None,
                    score: None,
                    mtime: (mtime > 0).then_some(i64::from(mtime)),
                    size_bytes: (!is_dir)
                        .then(|| decode_size_u16(self.size_codes[row.id]))
                        .flatten(),
                }
            })
            .collect()
    }

    fn consider<'a>(
        &'a self,
        heap: &mut BinaryHeap<Ranked<'a>>,
        ctx: &QueryContext<'_, '_>,
        id: usize,
        seed_tier: Option<(usize, u8)>,
    ) {
        if self.tombstone_count != 0 && self.is_tombstoned(id) {
            return;
        }
        let flags = self.flags[id];
        let kind = self.kinds[id];
        let name = self.names.get(id);
        let parent_id = self.parent_ids[id] as usize;
        let parent_folded = self.parent_folded_str(parent_id);
        if let Some(t) = ctx.terms {
            if t.kind.is_some_and(|wanted| wanted != kind)
                || t.suffix.as_ref().is_some_and(|suffix| {
                    flags & DIRECTORY != 0 || name.len() <= suffix.len() || !name.ends_with(suffix)
                })
                || t.modified.is_some_and(|range| {
                    self.mtime[id] == 0 || !range.matches(i64::from(self.mtime[id]))
                })
                || t.size.is_some_and(|range| {
                    flags & DIRECTORY != 0
                        || decode_size_u16(self.size_codes[id])
                            .is_none_or(|bytes| !range.matches(bytes))
                })
            {
                return;
            }
            if let Some(states) = ctx.path_state {
                match states[parent_id] {
                    0 => return,
                    1 if !t
                        .paths
                        .iter()
                        .all(|path| matches_prefix(parent_folded, name, path)) =>
                    {
                        return;
                    }
                    _ => {}
                }
            }
        }
        let mut worst = 0;
        let mut best = if ctx.words.is_empty() { 0 } else { u8::MAX };
        let mut sum = 0;
        for (i, word) in ctx.words.iter().enumerate() {
            let (tier, leaf_tier) = if let Some((seed, tier)) = seed_tier
                && seed == i
            {
                (tier, tier)
            } else if let Some(tier) = self.name_tier(id, word) {
                (tier, tier)
            } else if let Some((pt, lt)) = slash_path_leaf_tier(parent_folded, name, word.text) {
                (pt, lt)
            } else if word.matches_path(parent_folded, name) {
                (4, 4)
            } else {
                return;
            };
            worst = worst.max(tier);
            best = best.min(leaf_tier);
            sum += u16::from(tier);
        }
        let matched_by = if worst >= TIER_ACRONYM {
            MATCHED_NAME
        } else if best >= 4 {
            MATCHED_PATH
        } else if worst == 3 || best == 3 {
            MATCHED_PINYIN
        } else {
            MATCHED_NAME
        };
        let mtime = self.mtime[id];
        let score = if ctx.sort.is_explicit() {
            let is_weak_path = best >= 4;
            let (missing_primary, primary_key, secondary_key) = match ctx.sort {
                lumen_domain::SearchSort::TimeDesc => {
                    let missing = mtime == 0;
                    (missing, if missing { 0 } else { u32::MAX - mtime }, 0)
                }
                lumen_domain::SearchSort::TimeAsc => {
                    let missing = mtime == 0;
                    (missing, if missing { 0 } else { mtime }, 0)
                }
                lumen_domain::SearchSort::SizeDesc => {
                    let size_code = self.size_codes[id];
                    let missing = (flags & DIRECTORY != 0) || size_code == SIZE_UNKNOWN;
                    let pk = if missing {
                        0
                    } else {
                        u32::from(u16::MAX - size_code)
                    };
                    let sk = if mtime == 0 {
                        u32::MAX
                    } else {
                        u32::MAX - mtime
                    };
                    (missing, pk, sk)
                }
                lumen_domain::SearchSort::SizeAsc => {
                    let size_code = self.size_codes[id];
                    let missing = (flags & DIRECTORY != 0) || size_code == SIZE_UNKNOWN;
                    let pk = if missing { 0 } else { u32::from(size_code) };
                    let sk = if mtime == 0 {
                        u32::MAX
                    } else {
                        u32::MAX - mtime
                    };
                    (missing, pk, sk)
                }
                lumen_domain::SearchSort::Relevance => unreachable!(),
            };
            if heap.peek().is_some_and(|top| {
                heap.len() == ctx.limit
                    && matches!(
                        top.score,
                        RankScore::Explicit {
                            is_weak_path: tw,
                            missing_primary: tm,
                            primary_key: tp,
                            secondary_key: ts,
                            ..
                        } if (is_weak_path, missing_primary, primary_key, secondary_key)
                            > (tw, tm, tp, ts)
                    )
            }) {
                return;
            }
            let (display, _, _) = self.extras(id);
            let display = if display.is_empty() { name } else { display };
            let ranked = Ranked {
                score: RankScore::Explicit {
                    is_weak_path,
                    missing_primary,
                    primary_key,
                    secondary_key,
                    display_chars: display.chars().count(),
                },
                matched_by,
                parent: self.parent_paths.get(parent_id),
                display,
                id,
            };
            if heap.len() < ctx.limit {
                heap.push(ranked);
            } else if let Some(mut top) = heap.peek_mut()
                && ranked < *top
            {
                *top = ranked;
            }
            return;
        } else {
            let prefix = rank_prefix(worst, best, sum, flags, mtime, kind);
            if heap.peek().is_some_and(|top| {
                heap.len() == ctx.limit
                    && matches!(
                        top.score,
                        RankScore::Relevance(t0, t1, t2, t3, t4, t5, t6, t7, _)
                            if prefix > (t0, t1, t2, t3, t4, t5, t6, t7)
                    )
            }) {
                return;
            }
            prefix
        };
        let (display, _, _) = self.extras(id);
        let display = if display.is_empty() { name } else { display };
        let ranked = Ranked {
            score: RankScore::Relevance(
                score.0,
                score.1,
                score.2,
                score.3,
                score.4,
                score.5,
                score.6,
                score.7,
                display.chars().count(),
            ),
            matched_by,
            parent: self.parent_paths.get(parent_id),
            display,
            id,
        };
        if heap.len() < ctx.limit {
            heap.push(ranked);
        } else if let Some(mut top) = heap.peek_mut()
            && ranked < *top
        {
            *top = ranked;
        }
    }

    #[cfg(test)]
    pub(crate) fn search(&self, query: &str, terms: Option<&Terms>, limit: usize) -> Vec<Hit> {
        self.search_impl(query, terms, limit, false)
    }

    pub(crate) fn search_with_fuzzy(
        &self,
        query: &str,
        terms: Option<&Terms>,
        limit: usize,
    ) -> Vec<Hit> {
        self.search_impl(query, terms, limit, true)
    }

    fn search_impl(
        &self,
        query: &str,
        terms: Option<&Terms>,
        limit: usize,
        allow_fuzzy: bool,
    ) -> Vec<Hit> {
        if terms.is_some_and(|t| t.conflicting || t.is_empty()) || self.flags.is_empty() {
            return Vec::new();
        }
        let words = terms.map_or_else(
            || vec![query],
            |t| t.words.iter().map(String::as_str).collect(),
        );
        let words: Vec<_> = words
            .into_iter()
            .map(|text| Word {
                text,
                legacy: pinyin::legacy(text),
                // Only an unstructured trigram query accepts fold-only hits.
                fts_text: (terms.is_none()
                    && text.contains(['σ', 'ς'])
                    && text.chars().count() >= 3)
                    .then(|| fold_sigma(text)),
            })
            .collect();
        let num_parents = self.parent_flags.len();
        let path_state: Option<Vec<u8>> = terms.and_then(|t| {
            (!t.paths.is_empty()).then(|| {
                (0..num_parents)
                    .map(|p| {
                        let parent = self.parent_folded_str(p);
                        if t.paths
                            .iter()
                            .all(|prefix| strip_path_prefix(prefix, parent).is_none())
                        {
                            // Neither prefix starts with parent -> check parent-only condition once.
                            if t.paths.iter().all(|prefix| {
                                strip_path_prefix(parent, prefix.as_str()).is_some_and(|tail| {
                                    ends_with_path_sep(prefix) || starts_with_path_sep(tail)
                                })
                            }) {
                                2
                            } else {
                                0
                            }
                        } else {
                            1
                        }
                    })
                    .collect()
            })
        });
        let primary_idx = words
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                !w.text.is_empty() && !w.text.contains(['/', '\\']) && w.fts_text.is_none()
            })
            .max_by_key(|(_, w)| (w.text.len(), usize::from(w.legacy.is_none())))
            .map(|(i, _)| i);

        let n = self.flags.len();
        let workers = if n >= 65_536 {
            std::thread::available_parallelism()
                .map_or(1, |p| p.get())
                .min(6)
        } else {
            1
        };
        let sort = terms.map_or(lumen_domain::SearchSort::Relevance, |t| t.sort);
        let allow_fuzzy = allow_fuzzy && !sort.is_explicit();
        let ctx = QueryContext {
            words: &words,
            terms,
            path_state: path_state.as_deref(),
            limit,
            sort,
        };
        let has_tombstones = self.tombstone_count != 0;

        let mut merged = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
        if let Some(p_idx) = primary_idx {
            let primary = &words[p_idx];
            let needle = primary.text.as_bytes();
            run_chunks(workers, n, limit, &mut merged, |start, end| {
                let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                scan_pool_chunk(&self.names, start, end, needle, |id| {
                    if has_tombstones && self.is_tombstoned(id) {
                        return;
                    }
                    let name = self.names.get(id);
                    let tier = if name == primary.text
                        || (self.flags[id] & INSTALLED_APP != 0
                            && strip_installed_app_suffix(name) == Some(primary.text))
                    {
                        0
                    } else if name.starts_with(primary.text) {
                        1
                    } else {
                        2
                    };
                    self.consider(&mut heap, &ctx, id, Some((p_idx, tier)));
                });
                scan_pool_chunk(&self.extras, start, end, needle, |id| {
                    if (has_tombstones && self.is_tombstoned(id))
                        || self.flags[id] & HAS_EXTRA == 0
                        || find_bytes(self.names.get(id).as_bytes(), needle).is_some()
                    {
                        return;
                    }
                    self.consider(&mut heap, &ctx, id, None);
                });
                if let Some(legacy) = &primary.legacy {
                    let legacy_bytes = legacy.key.as_bytes();
                    scan_pool_chunk(&self.extras, start, end, legacy_bytes, |id| {
                        if (has_tombstones && self.is_tombstoned(id))
                            || self.flags[id] & HAS_EXTRA == 0
                            || find_bytes(self.names.get(id).as_bytes(), needle).is_some()
                            || find_bytes(self.extras.get(id).as_bytes(), needle).is_some()
                        {
                            return;
                        }
                        self.consider(&mut heap, &ctx, id, None);
                    });
                }
                heap
            });

            // Tier-4 parent-path fallback only needed if fewer than `limit` direct matches were found
            // (or in explicit multi-word sort where a parent+leaf match can outrank existing direct hits).
            let skip_tier4 = merged.len() == limit
                && merged.peek().is_some_and(|top| {
                    if sort.is_explicit() {
                        words.len() <= 1 && !top.is_weak_path()
                    } else {
                        top.relevance_all_name_tiers()
                    }
                });
            if !skip_tier4 {
                let parent_word_hit: Vec<bool> = (0..num_parents)
                    .map(|p| find_bytes(self.parent_folded_str(p).as_bytes(), needle).is_some())
                    .collect();
                let parent_hits = &parent_word_hit;
                run_chunks(workers, n, limit, &mut merged, |start, end| {
                    let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                    for id in start..end {
                        if (!has_tombstones || !self.is_tombstoned(id))
                            && parent_hits[self.parent_ids[id] as usize]
                            && self.name_tier(id, primary).is_none()
                        {
                            self.consider(&mut heap, &ctx, id, Some((p_idx, 4)));
                        }
                    }
                    heap
                });
            }

            // Tier-5 acronym/word-boundary subsequence and Tier-6 Myers 1-edit typo fallback.
            // Strictly ranked below tiers 0..=4 and completely skipped whenever `merged` is full,
            // an explicit sort is active, or a Pinyin reading already matched.
            let has_pinyin_hit = merged.iter().any(|r| r.matched_by == MATCHED_PINYIN);
            if allow_fuzzy
                && merged.len() < limit
                && !has_pinyin_hit
                && !terms.is_some_and(Terms::is_quoted)
            {
                let acronym_eligible = is_acronym_eligible(primary.text);
                if acronym_eligible {
                    run_chunks(workers, n, limit, &mut merged, |start, end| {
                        let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                        for id in start..end {
                            if has_tombstones && self.is_tombstoned(id) {
                                continue;
                            }
                            let mask = self.word_masks[id];
                            if mask.count_ones() < 2 {
                                continue;
                            }
                            let name = self.names.get(id);
                            if !matches_word_subsequence(name.as_bytes(), mask, needle) {
                                continue;
                            }
                            let parent_folded =
                                self.parent_folded_str(self.parent_ids[id] as usize);
                            if self.name_tier(id, primary).is_some()
                                || primary.matches_path(parent_folded, name)
                            {
                                continue;
                            }
                            self.consider(&mut heap, &ctx, id, Some((p_idx, TIER_ACRONYM)));
                        }
                        heap
                    });
                }

                if merged.len() < limit && is_typo_eligible(primary.text) {
                    let myers = MyersPattern::new(needle);
                    let mid = needle.len() / 2;
                    let left = &needle[..mid];
                    let right = &needle[mid..];
                    run_chunks(workers, n, limit, &mut merged, |start, end| {
                        let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                        let mut eval_candidate = |id: usize, check_left_dup: bool| {
                            if has_tombstones && self.is_tombstoned(id) {
                                return;
                            }
                            let name = self.names.get(id);
                            let nbytes = name.as_bytes();
                            if !name.is_ascii()
                                || nbytes.len() + 1 < needle.len()
                                || (check_left_dup && find_bytes(nbytes, left).is_some())
                                || !myers.matches_edit_le1(nbytes)
                            {
                                return;
                            }
                            let parent_folded =
                                self.parent_folded_str(self.parent_ids[id] as usize);
                            if self.name_tier(id, primary).is_some()
                                || primary.matches_path(parent_folded, name)
                                || (acronym_eligible
                                    && matches_word_subsequence(
                                        nbytes,
                                        self.word_masks[id],
                                        needle,
                                    ))
                            {
                                return;
                            }
                            self.consider(&mut heap, &ctx, id, Some((p_idx, TIER_TYPO)));
                        };
                        scan_pool_chunk(&self.names, start, end, left, |id| {
                            eval_candidate(id, false);
                        });
                        scan_pool_chunk(&self.names, start, end, right, |id| {
                            eval_candidate(id, true);
                        });
                        heap
                    });
                }
            }
        } else {
            run_chunks(workers, n, limit, &mut merged, |start, end| {
                let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                for id in start..end {
                    if !has_tombstones || !self.is_tombstoned(id) {
                        self.consider(&mut heap, &ctx, id, None);
                    }
                }
                heap
            });
        }
        self.finish_hits(merged)
    }

    /// Returns up to `limit` most recently modified local user-area files directly from RAM.
    pub(crate) fn recent_files(&self, limit: usize) -> Vec<Hit> {
        if limit == 0 || self.flags.is_empty() {
            return Vec::new();
        }
        let has_tombstones = self.tombstone_count != 0;
        let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
        for id in 0..self.flags.len() {
            if has_tombstones && self.is_tombstoned(id) {
                continue;
            }
            let flags = self.flags[id];
            if flags & (DIRECTORY | NOISE | PLACEHOLDER | PROVIDER) != 0 {
                continue;
            }
            let mtime = self.mtime[id];
            if mtime == 0 {
                continue;
            }
            let prefix = rank_prefix(0, 0, 0, flags, mtime, self.kinds[id]);
            if heap.peek().is_some_and(|top| {
                heap.len() == limit
                    && matches!(
                        top.score,
                        RankScore::Relevance(t0, t1, t2, t3, t4, t5, t6, t7, _)
                            if prefix > (t0, t1, t2, t3, t4, t5, t6, t7)
                    )
            }) {
                continue;
            }
            let name = self.names.get(id);
            let (display, _, _) = self.extras(id);
            let display = if display.is_empty() { name } else { display };
            let ranked = Ranked {
                score: RankScore::Relevance(
                    prefix.0,
                    prefix.1,
                    prefix.2,
                    prefix.3,
                    prefix.4,
                    prefix.5,
                    prefix.6,
                    prefix.7,
                    display.chars().count(),
                ),
                matched_by: MATCHED_NAME,
                parent: self.parent_paths.get(self.parent_ids[id] as usize),
                display,
                id,
            };
            if heap.len() < limit {
                heap.push(ranked);
            } else if let Some(mut top) = heap.peek_mut()
                && ranked < *top
            {
                *top = ranked;
            }
        }
        self.finish_hits(heap)
    }
}

struct QueryContext<'a, 'q> {
    words: &'a [Word<'q>],
    terms: Option<&'a Terms>,
    path_state: Option<&'a [u8]>,
    limit: usize,
    sort: lumen_domain::SearchSort,
}

fn merge_heap<'a>(dst: &mut BinaryHeap<Ranked<'a>>, src: BinaryHeap<Ranked<'a>>, limit: usize) {
    for item in src {
        if dst.len() < limit {
            dst.push(item);
        } else if let Some(mut top) = dst.peek_mut()
            && item < *top
        {
            *top = item;
        }
    }
}

#[derive(Clone, Copy)]
struct ChunkJob {
    func: unsafe fn(*const (), usize, usize, *mut ()),
    env: *const (),
    start: usize,
    end: usize,
    out: *mut (),
}

// SAFETY: `ChunkJob` pointers refer to caller-owned `Sync` closures and disjoint
// per-worker output slots that remain pinned until `remaining == 0`.
unsafe impl Send for ChunkJob {}

struct PoolShared {
    generation: u64,
    jobs: Vec<Option<ChunkJob>>,
    remaining: usize,
    panicked: bool,
}

struct SearchPool {
    dispatch_lock: Mutex<()>,
    shared: Arc<(Mutex<PoolShared>, Condvar, Condvar)>,
    bg_workers: usize,
}

impl SearchPool {
    fn global() -> &'static Self {
        static POOL: OnceLock<SearchPool> = OnceLock::new();
        POOL.get_or_init(Self::new)
    }

    fn new() -> Self {
        let bg_workers =
            thread::available_parallelism().map_or(0, |p| p.get().min(6).saturating_sub(1));
        let shared = Arc::new((
            Mutex::new(PoolShared {
                generation: 0,
                jobs: vec![None; bg_workers],
                remaining: 0,
                panicked: false,
            }),
            Condvar::new(),
            Condvar::new(),
        ));
        let mut spawned = 0usize;
        for worker_idx in 0..bg_workers {
            let shared_ref = Arc::clone(&shared);
            let res = thread::Builder::new()
                .name(format!("lumen-soa-{worker_idx}"))
                .spawn(move || {
                    let (lock, job_cv, done_cv) = &*shared_ref;
                    let mut seen_gen = 0u64;
                    loop {
                        let job = {
                            let mut guard = match lock.lock() {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            while guard.generation == seen_gen {
                                guard = match job_cv.wait(guard) {
                                    Ok(g) => g,
                                    Err(poisoned) => poisoned.into_inner(),
                                };
                            }
                            seen_gen = guard.generation;
                            guard.jobs[worker_idx].take()
                        };
                        if let Some(job) = job {
                            let failed = panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                                (job.func)(job.env, job.start, job.end, job.out);
                            }))
                            .is_err();
                            let mut guard = match lock.lock() {
                                Ok(g) => g,
                                Err(poisoned) => poisoned.into_inner(),
                            };
                            if failed {
                                guard.panicked = true;
                            }
                            guard.remaining = guard.remaining.saturating_sub(1);
                            if guard.remaining == 0 {
                                done_cv.notify_one();
                            }
                        }
                    }
                });
            if res.is_ok() {
                spawned += 1;
            } else {
                break;
            }
        }
        Self {
            dispatch_lock: Mutex::new(()),
            shared,
            bg_workers: spawned,
        }
    }

    fn run<'a, F>(
        &self,
        workers: usize,
        n: usize,
        limit: usize,
        merged: &mut BinaryHeap<Ranked<'a>>,
        work: F,
    ) where
        F: Fn(usize, usize) -> BinaryHeap<Ranked<'a>> + Sync,
    {
        if workers <= 1 || self.bg_workers == 0 || n == 0 {
            merge_heap(merged, work(0, n), limit);
            return;
        }
        let Ok(_dispatch) = self.dispatch_lock.try_lock() else {
            merge_heap(merged, work(0, n), limit);
            return;
        };
        let total_workers = workers.min(self.bg_workers + 1);
        let chunk_size = n.div_ceil(total_workers);
        let bg_count = total_workers - 1;
        let mut outputs: Vec<Option<BinaryHeap<Ranked<'a>>>> =
            (0..bg_count).map(|_| None).collect();

        unsafe fn invoke<'a, F>(env: *const (), start: usize, end: usize, out: *mut ())
        where
            F: Fn(usize, usize) -> BinaryHeap<Ranked<'a>> + Sync,
        {
            // SAFETY: `env` points to caller's `&F` and `out` to a disjoint `outputs[w]` slot,
            // both valid for the entire duration until `remaining == 0`.
            let f = unsafe { &*(env as *const F) };
            let slot = unsafe { &mut *(out as *mut Option<BinaryHeap<Ranked<'a>>>) };
            *slot = Some(f(start, end));
        }

        let env_ptr = (&raw const work).cast::<()>();
        let (lock, job_cv, done_cv) = &*self.shared;
        let mut active_bg = 0usize;
        {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.jobs.fill(None);
            for (w, slot) in outputs.iter_mut().enumerate() {
                let start = (w + 1) * chunk_size;
                let end = ((w + 2) * chunk_size).min(n);
                if start < end {
                    guard.jobs[w] = Some(ChunkJob {
                        func: invoke::<'a, F>,
                        env: env_ptr,
                        start,
                        end,
                        out: (slot as *mut Option<BinaryHeap<Ranked<'a>>>).cast::<()>(),
                    });
                    active_bg += 1;
                }
            }
            guard.remaining = active_bg;
            guard.panicked = false;
            if active_bg > 0 {
                guard.generation = guard.generation.wrapping_add(1);
                job_cv.notify_all();
            }
        }

        let local_end = chunk_size.min(n);
        let local_res = panic::catch_unwind(AssertUnwindSafe(|| work(0, local_end)));

        let bg_panicked = if active_bg > 0 {
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            while guard.remaining > 0 {
                guard = match done_cv.wait(guard) {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
            guard.jobs.fill(None);
            guard.panicked
        } else {
            false
        };

        match local_res {
            Ok(local_heap) => {
                if bg_panicked {
                    panic!("lumen-soa worker panicked");
                }
                merge_heap(merged, local_heap, limit);
                for heap in outputs.into_iter().flatten() {
                    merge_heap(merged, heap, limit);
                }
            }
            Err(payload) => panic::resume_unwind(payload),
        }
    }
}

fn run_chunks<'a>(
    workers: usize,
    n: usize,
    limit: usize,
    merged: &mut BinaryHeap<Ranked<'a>>,
    work: impl Fn(usize, usize) -> BinaryHeap<Ranked<'a>> + Sync,
) {
    if workers <= 1 {
        merge_heap(merged, work(0, n), limit);
        return;
    }
    SearchPool::global().run(workers, n, limit, merged, work);
}

#[inline]
fn path_bytes_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(&x, &y)| x == y || (matches!(x, b'/' | b'\\') && matches!(y, b'/' | b'\\')))
}

#[inline]
fn strip_path_prefix_with_sep<'a>(
    haystack: &'a str,
    prefix: &str,
    windows_sep: bool,
) -> Option<&'a str> {
    if windows_sep {
        if haystack.len() >= prefix.len()
            && haystack.is_char_boundary(prefix.len())
            && path_bytes_eq(&haystack.as_bytes()[..prefix.len()], prefix.as_bytes())
        {
            Some(&haystack[prefix.len()..])
        } else {
            None
        }
    } else {
        haystack.strip_prefix(prefix)
    }
}

#[inline]
fn strip_path_prefix<'a>(haystack: &'a str, prefix: &str) -> Option<&'a str> {
    strip_path_prefix_with_sep(haystack, prefix, cfg!(windows))
}

#[inline]
fn ends_with_path_sep_for(text: &str, windows_sep: bool) -> bool {
    if windows_sep {
        text.ends_with(['/', '\\'])
    } else {
        text.ends_with('/')
    }
}

#[inline]
fn ends_with_path_sep(text: &str) -> bool {
    ends_with_path_sep_for(text, cfg!(windows))
}

#[inline]
fn starts_with_path_sep_for(text: &str, windows_sep: bool) -> bool {
    if windows_sep {
        text.starts_with(['/', '\\'])
    } else {
        text.starts_with('/')
    }
}

#[inline]
fn starts_with_path_sep(text: &str) -> bool {
    starts_with_path_sep_for(text, cfg!(windows))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn matches_prefix_with_sep(
    parent: &str,
    name: &str,
    prefix: &str,
    windows_sep: bool,
) -> bool {
    if let Some(rest) = strip_path_prefix_with_sep(prefix, parent, windows_sep) {
        strip_path_prefix_with_sep(name, rest, windows_sep).is_some_and(|tail| {
            tail.is_empty()
                || ends_with_path_sep_for(prefix, windows_sep)
                || starts_with_path_sep_for(tail, windows_sep)
        })
    } else {
        strip_path_prefix_with_sep(parent, prefix, windows_sep).is_some_and(|tail| {
            ends_with_path_sep_for(prefix, windows_sep)
                || starts_with_path_sep_for(tail, windows_sep)
        })
    }
}

pub(crate) fn matches_prefix(parent: &str, name: &str, prefix: &str) -> bool {
    matches_prefix_with_sep(parent, name, prefix, cfg!(windows))
}

pub(crate) fn contains_path_with_sep(
    parent: &str,
    name: &str,
    word: &str,
    windows_sep: bool,
) -> bool {
    if parent.contains(word) {
        return true;
    }
    if windows_sep {
        if word.contains(['/', '\\']) {
            let wbytes = word.as_bytes();
            let pbytes = parent.as_bytes();
            if pbytes.len() >= wbytes.len()
                && pbytes
                    .windows(wbytes.len())
                    .any(|w| path_bytes_eq(w, wbytes))
            {
                return true;
            }
            return word.match_indices(['/', '\\']).any(|(i, _)| {
                pbytes.len() > i
                    && path_bytes_eq(&pbytes[pbytes.len() - (i + 1)..], &wbytes[..=i])
                    && strip_path_prefix_with_sep(name, &word[i + 1..], true).is_some()
            });
        }
        false
    } else {
        word.match_indices('/')
            .any(|(i, _)| parent.ends_with(&word[..=i]) && name.starts_with(&word[i + 1..]))
    }
}

pub(crate) fn contains_path(parent: &str, name: &str, word: &str) -> bool {
    contains_path_with_sep(parent, name, word, cfg!(windows))
}

fn parent_ends_with_dir(parent: &str, dir_part: &str, windows_sep: bool) -> bool {
    let trimmed = dir_part.trim_end_matches(|c| c == '/' || (windows_sep && c == '\\'));
    if trimmed.is_empty() {
        return true;
    }
    let parent_trimmed = parent.trim_end_matches(|c| c == '/' || (windows_sep && c == '\\'));
    let pbytes = parent_trimmed.as_bytes();
    let dbytes = trimmed.as_bytes();
    if pbytes.len() < dbytes.len() {
        return false;
    }
    let start = pbytes.len() - dbytes.len();
    let matched = if windows_sep {
        path_bytes_eq(&pbytes[start..], dbytes)
    } else {
        &pbytes[start..] == dbytes
    };
    if !matched {
        return false;
    }
    start == 0 || matches!(pbytes[start - 1], b'/' | b'\\')
}

/// Evaluates slash-separated path queries (e.g. `assets/readme/social-preview.png`)
/// returning `(path_tier, leaf_tier)` when the trailing directory suffix matches
/// `parent` and the trailing basename segment matches `name`.
pub(crate) fn slash_path_leaf_tier_with_sep(
    parent: &str,
    name: &str,
    word: &str,
    windows_sep: bool,
) -> Option<(u8, u8)> {
    let sep_idx = word.rfind(|c| c == '/' || (windows_sep && c == '\\'))?;
    let dir_part = &word[..sep_idx];
    let leaf_part = &word[sep_idx + 1..];
    if leaf_part.is_empty() {
        return None;
    }
    let leaf_tier = if name == leaf_part {
        0
    } else if name.starts_with(leaf_part) {
        1
    } else if find_bytes(name.as_bytes(), leaf_part.as_bytes()).is_some() {
        2
    } else {
        return None;
    };
    if parent_ends_with_dir(parent, dir_part, windows_sep) {
        return Some((2, leaf_tier));
    }
    None
}

pub(crate) fn slash_path_leaf_tier(parent: &str, name: &str, word: &str) -> Option<(u8, u8)> {
    slash_path_leaf_tier_with_sep(parent, name, word, cfg!(windows))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn search_full_scan(
        index: &NameIndex,
        query: &str,
        terms: Option<&Terms>,
        limit: usize,
    ) -> Vec<Hit> {
        if terms.is_some_and(|t| t.conflicting || t.is_empty()) {
            return Vec::new();
        }
        let words = terms.map_or_else(
            || vec![query],
            |t| t.words.iter().map(String::as_str).collect(),
        );
        let words: Vec<_> = words
            .into_iter()
            .map(|text| Word {
                text,
                legacy: pinyin::legacy(text),
                fts_text: (terms.is_none()
                    && text.contains(['σ', 'ς'])
                    && text.chars().count() >= 3)
                    .then(|| fold_sigma(text)),
            })
            .collect();
        let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
        for id in 0..index.flags.len() {
            let flags = index.flags[id];
            let kind = index.kinds[id];
            let name = index.names.get(id);
            let parent_id = index.parent_ids[id] as usize;
            let parent_folded = index.parent_folded_str(parent_id);
            if terms.is_some_and(|t| {
                t.kind.is_some_and(|wanted| wanted != kind)
                    || t.suffix.as_ref().is_some_and(|suffix| {
                        flags & DIRECTORY != 0
                            || name.len() <= suffix.len()
                            || !name.ends_with(suffix)
                    })
                    || !t
                        .paths
                        .iter()
                        .all(|path| matches_prefix(parent_folded, name, path))
            }) {
                continue;
            }
            let mut worst = 0;
            let mut best = if words.is_empty() { 0 } else { u8::MAX };
            let mut sum = 0;
            let mut matched = true;
            for word in &words {
                let Some((tier, leaf_tier)) = index
                    .name_tier(id, word)
                    .map(|t| (t, t))
                    .or_else(|| slash_path_leaf_tier(parent_folded, name, word.text))
                    .or_else(|| word.matches_path(parent_folded, name).then_some((4, 4)))
                else {
                    matched = false;
                    break;
                };
                worst = worst.max(tier);
                best = best.min(leaf_tier);
                sum += u16::from(tier);
            }
            if !matched {
                continue;
            }
            let (display, _, _) = index.extras(id);
            let display = if display.is_empty() { name } else { display };
            let prefix = rank_prefix(worst, best, sum, flags, index.mtime[id], kind);
            let matched_by = if worst >= TIER_ACRONYM {
                MATCHED_NAME
            } else if best >= 4 {
                MATCHED_PATH
            } else if worst == 3 || best == 3 {
                MATCHED_PINYIN
            } else {
                MATCHED_NAME
            };
            let ranked = Ranked {
                score: RankScore::Relevance(
                    prefix.0,
                    prefix.1,
                    prefix.2,
                    prefix.3,
                    prefix.4,
                    prefix.5,
                    prefix.6,
                    prefix.7,
                    display.chars().count(),
                ),
                matched_by,
                parent: index.parent_paths.get(parent_id),
                display,
                id,
            };
            if heap.len() < limit {
                heap.push(ranked);
            } else if let Some(mut top) = heap.peek_mut()
                && ranked < *top
            {
                *top = ranked;
            }
        }
        index.finish_hits(heap)
    }

    #[test]
    fn short_one_and_two_char_queries_match_full_scan_for_ascii_utf8_and_han() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-soa-short-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let home = crate::absolute(Path::new(&crate::platform::home_env().unwrap())).unwrap();
        let desktop = |rel: &str| {
            let mut p = home.join("Desktop");
            for seg in rel.split('/') {
                p.push(seg);
            }
            p
        };
        let rows = [
            (desktop("s"), "file", "", "", 10),
            (desktop("sample.txt"), "file", "", "", 50),
            (desktop("notes.txt"), "file", "", "", 40),
            (desktop("ab"), "directory", "", "", 20),
            (desktop("ab-draft.pdf"), "file", "", "", 80),
            (desktop("cab.md"), "file", "", "", 70),
            (desktop("ab/deep.txt"), "file", "", "", 90),
            (desktop("微信.app"), "directory", "weixin", "wx", 100),
            (
                desktop("测试微信记录.md"),
                "file",
                "ceshiweixinjilu",
                "cswxjl",
                60,
            ),
            (desktop("微光.png"), "file", "weiguang", "wg", 55),
            (desktop("微信/chat.txt"), "file", "", "", 30),
            (desktop("élan.txt"), "file", "", "", 25),
            (desktop("café.md"), "file", "", "", 35),
            (desktop("α-notes.txt"), "file", "", "", 45),
            (desktop("厦门指南.pdf"), "file", "shamen", "sm", 65),
            (PathBuf::from("/alpha/zx/leaf.txt"), "file", "", "", 95),
            (PathBuf::from("/a/anchor.txt"), "file", "", "", 15),
        ];
        for (path, kind, full, initials, mtime) in rows {
            let path_str = path.to_str().unwrap();
            let display = path.file_name().unwrap().to_str().unwrap();
            writer
                .execute(
                    "INSERT INTO item VALUES(NULL,?1,?2,?3,'local',?4,?5,?6,?7,?8)",
                    rusqlite::params![
                        path_str,
                        display,
                        kind,
                        crate::norm(display),
                        full,
                        initials,
                        crate::norm(path_str),
                        mtime,
                    ],
                )
                .unwrap();
        }
        drop(writer);
        let (_, index) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        let summarize = |hits: Vec<Hit>| {
            hits.into_iter()
                .map(|h| (h.path, h.name, h.kind, h.availability, h.matched_by))
                .collect::<Vec<_>>()
        };

        for query in [
            "s",
            "a",
            "z",
            "ab",
            "zx",
            "xm",
            "é",
            "α",
            "微",
            "微信",
            "\"a/\"",
            "\"/a\"",
            "s kind:doc",
            "ab ext:pdf",
            "s a",
            "微信 a",
            "~/desktop/ s",
            "q",
        ] {
            let normalized = crate::norm(query.trim());
            let terms = Terms::parse(&normalized);
            for limit in [1, 2, 5, 20] {
                let actual = summarize(index.search(&normalized, terms.as_ref(), limit));
                if query == "~/desktop/ s" {
                    assert!(
                        actual
                            .iter()
                            .any(|(path, ..)| path == desktop("s").to_str().unwrap()),
                        "expected ~/desktop/ s to match Desktop/s, got {actual:?}"
                    );
                }
                let expected =
                    summarize(search_full_scan(&index, &normalized, terms.as_ref(), limit));
                assert_eq!(
                    actual, expected,
                    "mismatch for query={query:?} limit={limit}"
                );
            }
        }
        assert!(path_bytes_eq(
            br"c:\users\alice/desktop\",
            b"c:\\users\\alice\\desktop\\"
        ));
        assert!(!path_bytes_eq(
            br"c:\users\alice\desktop",
            br"c:\users\alice\desk"
        ));
        // Verify NEON/scalar byte scanner across alignment and multi-byte boundaries, plus multi-threaded SoA parity.
        assert_eq!(find_bytes(b"hello", b""), Some(0));
        assert_eq!(find_bytes(b"", b"a"), None);
        assert_eq!(find_bytes(b"a", b"a"), Some(0));
        assert_eq!(find_bytes(b"ab", b"ba"), None);
        assert_eq!(find_bytes(b"0123456789abcdefXneedle", b"X"), Some(16));
        assert_eq!(
            find_bytes(b"0123456789abcdef0123456789abcdef_needle", b"needle"),
            Some(33)
        );
        assert_eq!(find_bytes(b"0123456789abcdef_end", b"end"), Some(17));
        assert_eq!(
            find_bytes("这是中文方案文件名".as_bytes(), "方案".as_bytes()),
            Some(12)
        );
        assert_eq!(
            find_bytes(b"0123456789abcdef_almost_but_not", b"absent"),
            None
        );
        // Verify all offsets across 16-byte (NEON/SSE2) and 32-byte (AVX2) SIMD lanes.
        for len in 1..=96 {
            let mut buf = vec![b'a'; len];
            for needle_len in [1usize, 2, 3, 7, 16, 32] {
                if needle_len > len {
                    continue;
                }
                for pos in [0, (len / 3).min(len - needle_len), len - needle_len] {
                    buf.fill(b'a');
                    for (j, slot) in buf[pos..pos + needle_len].iter_mut().enumerate() {
                        *slot = b'b' + (j as u8 % 20);
                    }
                    let needle = buf[pos..pos + needle_len].to_vec();
                    let expected = buf.windows(needle_len).position(|w| w == needle.as_slice());
                    assert_eq!(
                        find_bytes(&buf, &needle),
                        expected,
                        "len={len} needle_len={needle_len} pos={pos}"
                    );
                }
            }
        }
        const GIB: u64 = 1024 * 1024 * 1024;
        assert_eq!(index_budget_for_memory(8 * GIB), LOW_RAM_INDEX_BYTES);
        assert_eq!(index_budget_for_memory(16 * GIB), MAX_INDEX_BYTES);
        assert_eq!(index_budget_for_memory(64 * GIB), HIGH_RAM_INDEX_BYTES);

        let large_db = dir.join("large.sqlite");
        let (large_writer, _) = crate::open_write(&large_db, false).unwrap();
        large_writer
            .execute_batch(
                "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<70000)
                 INSERT INTO item SELECT n, printf('/scope/dir-%03d/file-%05d.md', n%200, n),
                 printf('file-%05d.md', n), 'file', 'local', printf('file-%05d.md', n), '', '',
                 printf('/scope/dir-%03d/file-%05d.md', n%200, n), n FROM seq;
                 INSERT INTO item VALUES(70001, '/scope/方案目录/临床研究方案.pdf', '临床研究方案.pdf',
                 'file', 'local', '临床研究方案.pdf', 'linchuangyanjiufanganpdf', 'lcyjfapdf',
                 '/scope/方案目录/临床研究方案.pdf', 999999);
                 INSERT INTO item VALUES(70002, '/scope/scheme/report.docx', 'report.docx',
                 'file', 'local', 'report.docx', '', '', '/scope/scheme/report.docx', 888888);",
            )
            .unwrap();
        drop(large_writer);
        let (_, large_index) = NameIndex::load(&large_db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        for q in [
            "file-69999",
            "方案",
            "lcyjfapdf",
            "dir-042/file",
            "clinical_miss",
        ] {
            let norm_q = crate::norm(q);
            let t = Terms::parse(&norm_q);
            assert_eq!(
                summarize(large_index.search(&norm_q, t.as_ref(), 20)),
                summarize(search_full_scan(&large_index, &norm_q, t.as_ref(), 20)),
                "parallel parity mismatch for {q:?}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn installed_apps_outrank_home_staging_and_live_files_outrank_backups() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-soa-rank-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let home = crate::absolute(Path::new(&crate::platform::home_env().unwrap())).unwrap();
        let under_home = |rel: &str| {
            let mut p = home.clone();
            for seg in rel.split('/') {
                p.push(seg);
            }
            p
        };
        let rows = [
            (
                PathBuf::from("/Applications/Blender.app"),
                "directory",
                "",
                "",
                500,
            ),
            (
                under_home("LocalAI/data/update-manager/staging/hermes/blender"),
                "directory",
                "",
                "",
                900,
            ),
            (
                under_home("LocalAI/library/obsidian-vault/项目笔记"),
                "directory",
                "xiangmubiji",
                "xmbj",
                600,
            ),
            (
                under_home("LocalAI/backups/retention/daily/20261126/项目笔记"),
                "directory",
                "xiangmubiji",
                "xmbj",
                950,
            ),
        ];
        for (path, kind, full, initials, mtime) in rows {
            let path_str = path.to_str().unwrap();
            let display = path.file_name().unwrap().to_str().unwrap();
            writer
                .execute(
                    "INSERT INTO item VALUES(NULL,?1,?2,?3,'local',?4,?5,?6,?7,?8)",
                    rusqlite::params![
                        path_str,
                        display,
                        kind,
                        crate::norm(display),
                        full,
                        initials,
                        crate::norm(path_str),
                        mtime,
                    ],
                )
                .unwrap();
        }
        drop(writer);
        let (_, index) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        let app_hits = index.search("blender", None, 5);
        assert_eq!(app_hits[0].path, "/Applications/Blender.app");
        let note_hits = index.search("项目笔记", None, 5);
        assert!(
            note_hits[0]
                .path
                .replace('\\', "/")
                .ends_with("obsidian-vault/项目笔记"),
            "expected live vault entry first, got {:?}",
            note_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        let scope = crate::Scope {
            roots: vec![home.clone()],
            documents: true,
            content_roots: Some(vec![under_home(".orca/bots")]),
            ..crate::Scope::default()
        };
        let (writer, _) = crate::open_write(&db, false).unwrap();
        writer
            .execute(
                "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();
        for (path, mtime) in [
            (under_home(".orca/bots/deliverables/report.md"), 600_i64),
            (under_home("backups/report.md"), 950_i64),
            (
                under_home(
                    "Library/Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files/wxid_123/msg/file/wechat-report.md",
                ),
                500_i64,
            ),
            (under_home("backups/wechat-report.md"), 950_i64),
        ] {
            let path_str = path.to_str().unwrap();
            let display = path.file_name().unwrap().to_str().unwrap();
            writer
                .execute(
                    "INSERT INTO item VALUES(NULL,?1,?2,'file','local',?3,'','',?4,?5)",
                    rusqlite::params![
                        path_str,
                        display,
                        crate::norm(display),
                        crate::norm(path_str),
                        mtime,
                    ],
                )
                .unwrap();
        }
        drop(writer);
        let (_, scoped_index) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        let report_hits = scoped_index.search("report.md", None, 5);
        assert!(
            report_hits[0]
                .path
                .replace('\\', "/")
                .ends_with(".orca/bots/deliverables/report.md"),
            "expected opted-in hidden folder item not to be demoted as noise, got {:?}",
            report_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        let wechat_hits = scoped_index.search("wechat-report.md", None, 5);
        assert!(
            wechat_hits[0]
                .path
                .replace('\\', "/")
                .ends_with("xwechat_files/wxid_123/msg/file/wechat-report.md"),
            "expected curated WeChat file not to be demoted as noise, got {:?}",
            wechat_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inv23_pool_try_push_and_load_reject_overflow_before_mutation() {
        let mut pool = Pool::default();
        assert!(pool.try_push(&["alpha"], 10));
        assert_eq!(pool.bytes, "alpha");
        assert_eq!(pool.ends, [5]);
        let cap_before = pool.bytes.capacity();

        // Exceeding budget rejects cleanly before mutating bytes or ends.
        assert!(!pool.try_push(&["be", "ta!!"], 10));
        assert_eq!(pool.bytes, "alpha");
        assert_eq!(pool.ends, [5]);
        assert_eq!(pool.bytes.capacity(), cap_before);

        // Even when caller passes usize::MAX budget, cap (u32::MAX in prod) bounds the pool.
        assert!(!pool.try_push_capped(&["123", "456"], usize::MAX, 10));
        assert_eq!(pool.bytes, "alpha");
        assert_eq!(pool.ends, [5]);
        assert!(pool.try_push_capped(&["12345"], usize::MAX, 10));
        assert_eq!(pool.get(0), "alpha");
        assert_eq!(pool.get(1), "12345");

        // Single giant row exceeding budget fails pre-push in NameIndex::load without corruption.
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-soa-inv23-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let big = "x".repeat(4096);
        writer
            .execute(
                "INSERT INTO item VALUES(1,?1,?2,'file','local',?2,'','',?1,10)",
                rusqlite::params![format!("/scope/{big}"), big],
            )
            .unwrap();
        drop(writer);
        assert!(
            NameIndex::load(&db, &AtomicBool::new(false), 128)
                .unwrap()
                .is_none()
        );
        assert!(
            NameIndex::load(&db, &AtomicBool::new(false), usize::MAX)
                .unwrap()
                .is_some()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inv20_windows_path_separators_match_ram_soa() {
        assert!(contains_path_with_sep(
            r"c:\work\nested\",
            "report.txt",
            "nested/report",
            true
        ));
        assert!(contains_path_with_sep(
            "c:/work/nested/",
            "report.txt",
            r"nested\report",
            true
        ));
        assert!(!contains_path_with_sep(
            "/work/nested/",
            "report.txt",
            r"nested\report",
            false
        ));
        assert!(matches_prefix_with_sep(
            r"c:\work\nested\",
            "report.txt",
            "c:/work/nested",
            true
        ));
        assert!(!matches_prefix_with_sep(
            r"c:\work\nested-other\",
            "report.txt",
            "c:/work/nested",
            true
        ));
    }

    #[test]
    fn windows_start_menu_dir_and_suffix_helpers_work_across_platforms() {
        assert!(is_windows_start_menu_dir(
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\"
        ));
        assert!(is_windows_start_menu_dir(
            r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Accessories\"
        ));
        assert!(is_windows_start_menu_dir(
            "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/"
        ));
        assert!(!is_windows_start_menu_dir(
            r"C:\ProgramData\Microsoft\Windows\Start Menu\"
        ));
        assert!(!is_windows_start_menu_dir(r"C:\Program Files\Blender\"));

        assert_eq!(strip_windows_app_suffix("blender.lnk"), Some("blender"));
        assert_eq!(strip_windows_app_suffix("MyTool.APPREF-MS"), Some("MyTool"));
        assert_eq!(strip_windows_app_suffix("setup.exe"), None);
        assert_eq!(strip_windows_app_suffix(".lnk"), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_start_menu_shortcuts_outrank_staging_and_ignore_non_shortcuts() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-soa-win-apps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let scope = crate::Scope {
            roots: vec![crate::default_volume_root()],
            ..crate::Scope::default()
        };
        writer
            .execute(
                "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
                [serde_json::to_string(&scope).unwrap()],
            )
            .unwrap();
        let home = crate::absolute(Path::new(&crate::platform::home_env().unwrap())).unwrap();
        let rows = [
            (
                PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Blender.lnk"),
                "file",
                500_i64,
            ),
            (
                home.join(
                    r"AppData\Roaming\Microsoft\Windows\Start Menu\Programs\MyTool.appref-ms",
                ),
                "file",
                400_i64,
            ),
            (
                PathBuf::from(r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Accessories"),
                "directory",
                900_i64,
            ),
            (home.join(r"LocalAI\accessories"), "directory", 100_i64),
            (home.join(r"LocalAI\staging\blender"), "directory", 950_i64),
            (home.join(r"LocalAI\staging\mytool"), "directory", 950_i64),
        ];
        for (path, kind, mtime) in rows {
            let path_str = path.to_str().unwrap();
            let display = path.file_name().unwrap().to_str().unwrap();
            writer
                .execute(
                    "INSERT INTO item VALUES(NULL,?1,?2,?3,'local',?4,'','',?5,?6)",
                    rusqlite::params![
                        path_str,
                        display,
                        kind,
                        crate::norm(display),
                        crate::norm(path_str),
                        mtime,
                    ],
                )
                .unwrap();
        }
        drop(writer);
        let (_, index) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        let blender_hits = index.search("blender", None, 5);
        assert_eq!(
            blender_hits[0].path,
            r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs\Blender.lnk"
        );
        let tool_hits = index.search("mytool", None, 5);
        assert!(
            tool_hits[0]
                .path
                .ends_with(r"Start Menu\Programs\MyTool.appref-ms"),
            "expected ClickOnce app shortcut first, got {:?}",
            tool_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );
        let app_terms = Terms::parse("kind:app blender");
        let kind_hits = index.search("kind:app blender", app_terms.as_ref(), 5);
        assert_eq!(kind_hits.len(), 1);
        assert_eq!(kind_hits[0].name, "Blender.lnk");
        let acc_hits = index.search("accessories", None, 5);
        assert!(
            acc_hits[0].path.ends_with(r"LocalAI\accessories"),
            "Start Menu subfolder must not receive INSTALLED_APP boost: {:?}",
            acc_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_term_and_slash_path_filename_matches_outrank_path_only_and_sort_by_mtime() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-soa-slash-rank-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let rows = [
            (
                "/Users/demo/worktrees/Lumen/older_branch/assets/readme/social-preview.png",
                "social-preview.png",
                "file",
                1_700_000_100_i64,
            ),
            (
                "/Users/demo/worktrees/Lumen/active_branch/assets/readme/social-preview.png",
                "social-preview.png",
                "file",
                1_700_000_900_i64,
            ),
            (
                "/Users/demo/worktrees/Lumen/active_branch/assets/readme/social-preview.png.bak",
                "social-preview.png.bak",
                "file",
                1_700_000_950_i64,
            ),
            (
                "/Users/demo/worktrees/Lumen/Cargo.toml",
                "Cargo.toml",
                "file",
                1_700_000_999_i64,
            ),
        ];
        for (path, display, kind, mtime) in rows {
            writer
                .execute(
                    "INSERT INTO item VALUES(NULL,?1,?2,?3,'local',?4,'','',?5,?6)",
                    rusqlite::params![
                        path,
                        display,
                        kind,
                        crate::norm(display),
                        crate::norm(path),
                        mtime
                    ],
                )
                .unwrap();
        }
        drop(writer);
        let (_, soa) = NameIndex::load(&db, &AtomicBool::new(false), 64 << 20)
            .unwrap()
            .unwrap();

        let multi_q = crate::norm("lumen social-preview.png");
        let multi_terms = Terms::parse(&multi_q).unwrap();
        let multi_hits = soa.search(&multi_q, Some(&multi_terms), 10);
        assert_eq!(multi_hits.len(), 3);
        assert_eq!(multi_hits[0].matched_by, "name");
        assert!(
            multi_hits[0]
                .path
                .contains("active_branch/assets/readme/social-preview.png")
                && multi_hits[0].name == "social-preview.png"
        );
        assert!(
            multi_hits[1]
                .path
                .contains("older_branch/assets/readme/social-preview.png")
        );
        assert_eq!(multi_hits[2].name, "social-preview.png.bak");

        let slash_q = crate::norm("assets/readme/social-preview.png");
        let slash_hits = soa.search(&slash_q, Terms::parse(&slash_q).as_ref(), 10);
        assert_eq!(slash_hits.len(), 3);
        assert_eq!(slash_hits[0].matched_by, "name");
        assert!(
            slash_hits[0]
                .path
                .contains("active_branch/assets/readme/social-preview.png")
                && slash_hits[0].name == "social-preview.png"
        );

        let slash_sub_q = crate::norm("assets/readme/preview.png");
        let slash_sub_hits = soa.search(&slash_sub_q, Terms::parse(&slash_sub_q).as_ref(), 10);
        assert_eq!(slash_sub_hits.len(), 3);
        assert_eq!(slash_sub_hits[0].matched_by, "name");
        assert!(
            slash_sub_hits[0]
                .path
                .contains("active_branch/assets/readme/social-preview.png")
        );

        // Pure parent-only match (`lumen` -> `Lumen/Cargo.toml`) stays classified as weak `path`.
        let pure_path = soa.search("lumen", None, 10);
        let cargo = pure_path.iter().find(|h| h.name == "Cargo.toml").unwrap();
        assert_eq!(cargo.matched_by, "path");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn word_mask_acronym_and_myers_bitparallel_match_dp_oracle() {
        // Word-boundary bitmask checks across camelCase, snake_case, kebab-case, space, dot.
        let nf_mask = compute_word_mask("NameFast.rs");
        assert!(matches_word_subsequence(b"namefast.rs", nf_mask, b"nf"));
        assert!(matches_word_subsequence(b"namefast.rs", nf_mask, b"nfr"));
        assert!(matches_word_subsequence(b"namefast.rs", nf_mask, b"namf"));
        assert!(!matches_word_subsequence(b"namefast.rs", nf_mask, b"na"));

        let lfa_mask = compute_word_mask("LauncherFileActions.swift");
        assert!(matches_word_subsequence(
            b"launcherfileactions.swift",
            lfa_mask,
            b"lfa"
        ));
        assert!(matches_word_subsequence(
            b"launcherfileactions.swift",
            lfa_mask,
            b"fa"
        ));
        assert!(!matches_word_subsequence(
            b"launcherfileactions.swift",
            lfa_mask,
            b"xyz"
        ));

        let snake_mask = compute_word_mask("name_soa.rs");
        assert!(matches_word_subsequence(b"name_soa.rs", snake_mask, b"ns"));
        let kebab_mask = compute_word_mask("burst-coalescer.rs");
        assert!(matches_word_subsequence(
            b"burst-coalescer.rs",
            kebab_mask,
            b"bc"
        ));
        let xml_mask = compute_word_mask("XMLParser.rs");
        assert!(matches_word_subsequence(b"xmlparser.rs", xml_mask, b"xp"));

        // Exact semi-global Levenshtein DP oracle for verifying MyersPattern::matches_edit_le1.
        fn oracle_semi_global_le1(haystack: &[u8], pattern: &[u8]) -> bool {
            let m = pattern.len();
            let mut prev: Vec<usize> = (0..=m).collect();
            let mut curr = vec![0usize; m + 1];
            for &hb in haystack {
                curr[0] = 0;
                for i in 1..=m {
                    let cost = usize::from(pattern[i - 1] != hb);
                    curr[i] = (prev[i] + 1).min(curr[i - 1] + 1).min(prev[i - 1] + cost);
                }
                if curr[m] <= 1 {
                    return true;
                }
                std::mem::swap(&mut prev, &mut curr);
            }
            false
        }

        let patterns = [
            "docment",
            "document",
            "report",
            "launcher",
            "coalescer",
            "alpha",
            "abcdef",
        ];
        let haystacks = [
            "document.pdf",
            "my_document_v2.pdf",
            "documnt.txt",
            "documemt.rs",
            "documen.md",
            "documment.md",
            "totally_unrelated.bin",
            "repot.pdf",
            "reprot.pdf",
            "launcer_actions.swift",
            "burst_coaleser.rs",
            "alpa",
            "abxdef",
            "abxyef",
            "",
        ];
        for pat in patterns {
            let myers = MyersPattern::new(pat.as_bytes());
            for hay in haystacks {
                assert_eq!(
                    myers.matches_edit_le1(hay.as_bytes()),
                    oracle_semi_global_le1(hay.as_bytes(), pat.as_bytes()),
                    "Myers vs DP mismatch for pat={pat:?} hay={hay:?}"
                );
            }
        }
        assert!(MyersPattern::new(b"docment").matches_edit_le1(b"document.pdf"));
    }

    #[test]
    fn soa_mmap_cache_cold_start_delta_overlay_crc_corruption_and_live_scope_refresh() {
        // Verify standard IEEE CRC32 test vector.
        assert_eq!(crc32_two(b"1234", b"56789"), 0xCBF4_3926);

        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-soa-mmap-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let home = crate::absolute(Path::new(&crate::platform::home_env().unwrap())).unwrap();
        let under_home = |rel: &str| {
            let mut p = home.clone();
            for seg in rel.split('/') {
                p.push(seg);
            }
            p
        };

        let (writer, _lease) = crate::open_write(&db, false).unwrap();
        let initial_scope = crate::Scope {
            roots: vec![home.clone()],
            documents: true,
            content_roots: None,
            ..crate::Scope::default()
        };
        writer
            .execute(
                "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
                [serde_json::to_string(&initial_scope).unwrap()],
            )
            .unwrap();

        let hidden_report = under_home(".my-hidden-vault/notes/quarterly-plan.md");
        let backup_report = under_home("backups/quarterly-plan.md");
        let plain_note = under_home("Documents/alpha-notes.md");
        let chinese_doc = under_home("Documents/临床方案.pdf");

        let insert_item = |conn: &Connection,
                           id: i64,
                           path: &Path,
                           full: &str,
                           init: &str,
                           mtime: i64| {
            let p_str = path.to_str().unwrap();
            let disp = path.file_name().unwrap().to_str().unwrap();
            conn.execute(
                "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,?3,'file','local',?4,?5,?6,?7,?8)",
                rusqlite::params![
                    id,
                    p_str,
                    disp,
                    crate::norm(disp),
                    full,
                    init,
                    crate::norm(p_str),
                    mtime
                ],
            )
            .unwrap();
        };

        // Insert 20 baseline items so small delta overlays stay well under 15% compaction threshold.
        for i in 1..=20_i64 {
            insert_item(
                &writer,
                i,
                &under_home(&format!("Documents/baseline_{i:02}.txt")),
                "",
                "",
                100 + i,
            );
        }
        insert_item(&writer, 101, &hidden_report, "", "", 700);
        insert_item(&writer, 102, &backup_report, "", "", 950);
        insert_item(&writer, 103, &plain_note, "", "", 500);
        insert_item(
            &writer,
            104,
            &chinese_doc,
            "linchuangfanganpdf",
            "lcfapdf",
            600,
        );

        // 1. Initial load builds from SQLite and writes private 0o600 `<db>-names.soa`.
        let soa_path = soa_cache_path_for(&db).unwrap();
        assert!(!soa_path.exists());
        let (gen1, idx1) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        assert!(!idx1.is_mmap_backed());
        assert!(soa_path.is_file(), "expected flat cache at {soa_path:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&soa_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode, 0o600,
                ".soa cache must have private 0o600 permissions"
            );
        }

        // Before whitelisting `.my-hidden-vault`, both `.my-hidden-vault` and `backups/` are NOISE, so higher mtime (backups=950) wins!
        let hits_before = idx1.search("quarterly-plan.md", None, 5);
        assert_eq!(hits_before[0].path, backup_report.to_str().unwrap());

        let summarize = |hits: Vec<Hit>| {
            hits.into_iter()
                .map(|h| (h.path, h.name, h.kind, h.availability, h.matched_by))
                .collect::<Vec<_>>()
        };

        // 2. Cold restart with identical generation hits zero-copy read-only `mmap` cache
        //    and returns bit-for-bit identical results to SQLite full scan.
        let (gen2, mut idx2) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(gen2, gen1);
        assert!(
            idx2.is_mmap_backed(),
            "cold restart must mmap <db>-names.soa"
        );
        for q in ["quarterly-plan.md", "alpha-notes", "lcfa", "baseline_10"] {
            assert_eq!(
                summarize(idx2.search(q, None, 10)),
                summarize(idx1.search(q, None, 10)),
                "mmap cache result diverged from SQLite build for query {q:?}"
            );
        }

        // 3. Runtime scope change (whitelisting `.my-hidden-vault`) refreshes NOISE flags live on the
        //    mmap-backed index (via CoW) WITHOUT restart, immediately promoting `.my-hidden-vault` ahead of `backups/`!
        let whitelisted_scope = crate::Scope {
            roots: vec![home.clone()],
            documents: true,
            content_roots: Some(vec![under_home(".my-hidden-vault")]),
            ..crate::Scope::default()
        };
        writer
            .execute(
                "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
                [serde_json::to_string(&whitelisted_scope).unwrap()],
            )
            .unwrap();
        let reader = open_read(&db).unwrap();
        assert!(
            idx2.refresh_scope_if_changed(&reader).unwrap(),
            "expected scope hash change to trigger live NOISE refresh"
        );
        assert!(
            !idx2.refresh_scope_if_changed(&reader).unwrap(),
            "unchanged scope hash must be a no-op"
        );
        let hits_after_live_refresh = idx2.search("quarterly-plan.md", None, 5);
        assert_eq!(
            hits_after_live_refresh[0].path,
            hidden_report.to_str().unwrap(),
            "whitelisted hidden dir must immediately lose NOISE demotion without restart"
        );

        // 4. Cold load after scope change detects `scope_hash` mismatch, rebuilds from SQLite,
        //    and overwrites `<db>-names.soa`; next cold load mmaps the refreshed cache!
        let (_, idx_rebuilt) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        assert!(
            !idx_rebuilt.is_mmap_backed(),
            "scope_hash mismatch must fall back to SQLite rebuild and overwrite .soa"
        );
        assert_eq!(
            idx_rebuilt.search("quarterly-plan.md", None, 5)[0].path,
            hidden_report.to_str().unwrap()
        );
        let (_, idx_mmap_new) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        assert!(idx_mmap_new.is_mmap_backed());

        // 5. Commit incremental deltas (1 insert + 1 delete) while app is "closed", then cold
        //    `NameIndex::load` must mmap the base `.soa` AND overlay `item_delta` + tombstones!
        let delta_file = under_home("Documents/delta-overlay.rs");
        insert_item(&writer, 200, &delta_file, "", "", 999);
        writer.execute("DELETE FROM item WHERE id=103", []).unwrap();
        let (_, idx_delta_cold) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        assert!(
            idx_delta_cold.is_mmap_backed(),
            "small delta since .soa snapshot must mmap base + overlay item_delta in RAM"
        );
        assert_eq!(idx_delta_cold.tombstone_count(), 1);
        assert_eq!(
            idx_delta_cold.search("delta-overlay", None, 5)[0].path,
            delta_file.to_str().unwrap()
        );
        assert!(
            idx_delta_cold.search("alpha-notes", None, 5).is_empty(),
            "deleted row must be tombstoned on top of mmap base"
        );
        // Parity check against forced full SQLite scan!
        let (_, idx_full_oracle) =
            NameIndex::load_compacted(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
                .unwrap()
                .unwrap();
        for q in [
            "delta-overlay",
            "alpha-notes",
            "quarterly-plan.md",
            "lcfa",
            "baseline_05",
        ] {
            assert_eq!(
                summarize(idx_delta_cold.search(q, None, 10)),
                summarize(idx_full_oracle.search(q, None, 10)),
                "mmap+delta result diverged from full SQLite scan for {q:?}"
            );
        }

        // 6. Tampering any byte in `<db>-names.soa` fails CRC32, safely rebuilds from SQLite,
        //    and overwrites with a valid new cache!
        let mut tampered = std::fs::read(&soa_path).unwrap();
        let mid = tampered.len() - 1;
        tampered[mid] ^= 0x5A;
        std::fs::write(&soa_path, &tampered).unwrap();
        let (_, idx_recovered) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        assert!(
            !idx_recovered.is_mmap_backed(),
            "CRC32 tamper must reject corrupt .soa and rebuild from SQLite"
        );
        assert_eq!(
            idx_recovered.search("delta-overlay", None, 5)[0].path,
            delta_file.to_str().unwrap()
        );
        // Subsequent cold load succeeds via the healed `.soa` cache!
        let (_, idx_healed) = NameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .unwrap();
        assert!(idx_healed.is_mmap_backed());

        drop((reader, writer, _lease));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_windows_non_system_drives_and_subfolders_get_user_area_without_elevating_system_dirs()
     {
        let home = Path::new(r"C:\Users\Alice");
        let scope_c_and_d = Scope {
            roots: vec![PathBuf::from(r"C:\"), PathBuf::from(r"D:\")],
            ..Scope::default()
        };

        let d_flags = compute_parent_flags(r"D:\Work\Reports", Some(home), Some(&scope_c_and_d));
        assert_ne!(
            d_flags & USER_AREA,
            0,
            "D:\\Work\\Reports must be USER_AREA"
        );
        assert_eq!(d_flags & NOISE, 0);
        assert!(
            !rank_prefix(1, 1, 2, d_flags, 100, Kind::Doc).4,
            "explicit D:\\ user files must not be deprioritized behind C:\\ / apps"
        );

        // System/program folders remain excluded from USER_AREA even under explicit volume roots.
        for excluded in [
            r"C:\Program Files\Demo",
            r"C:\Program Files (x86)\Demo",
            r"C:\Windows\System32",
            r"C:\ProgramData\Vendor",
            r"D:\$Recycle.Bin\S-1-5",
            r"D:\System Volume Information",
        ] {
            let flags = compute_parent_flags(excluded, Some(home), Some(&scope_c_and_d));
            assert_eq!(
                flags & USER_AREA,
                0,
                "{excluded} must never be promoted to USER_AREA"
            );
        }

        // Adding whole C:\ does not promote arbitrary unconfigured C:\ folders,
        // while an explicit C:\Work root does.
        assert_eq!(
            compute_parent_flags(r"C:\Random", Some(home), Some(&scope_c_and_d)) & USER_AREA,
            0
        );
        let scope_c_work = Scope {
            roots: vec![PathBuf::from(r"C:\Work")],
            ..Scope::default()
        };
        assert_ne!(
            compute_parent_flags(r"C:\Work\Notes", Some(home), Some(&scope_c_work)) & USER_AREA,
            0
        );
        // Boundary check: C:\Work2 must not match C:\Work.
        assert_eq!(
            compute_parent_flags(r"C:\Work2\Notes", Some(home), Some(&scope_c_work)) & USER_AREA,
            0
        );
    }

    #[test]
    fn explicit_sort_disables_fuzzy_and_keeps_direct_ahead_of_weak_path() -> Result<()> {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-soa-sort-fuzzy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false)?;
        let rows: &[(&str, &str, &str, i64, Option<i64>)] = &[
            (
                "/scope/quarterly_report.pdf",
                "quarterly_report.pdf",
                "file",
                1_700_000_100,
                Some(1000),
            ),
            (
                "/scope/report_small.txt",
                "report_small.txt",
                "file",
                1_700_000_200,
                Some(500),
            ),
            (
                "/scope/report/child_huge.bin",
                "child_huge.bin",
                "file",
                1_700_000_999,
                Some(50_000_000),
            ),
            (
                "/scope/calendar.txt",
                "calendar.txt",
                "file",
                1_700_000_500,
                Some(4096),
            ),
        ];
        for (idx, (path, display, kind, mtime, size)) in rows.iter().enumerate() {
            let id = (idx + 1) as i64;
            writer.execute(
                "INSERT INTO item VALUES(?1,?2,?3,?4,'local',?5,'','',?6,?7)",
                rusqlite::params![
                    id,
                    path,
                    display,
                    kind,
                    crate::norm(display),
                    crate::norm(path),
                    mtime
                ],
            )?;
            if let Some(bytes) = size {
                writer.execute(
                    "INSERT INTO item_size(id, bytes) VALUES(?1, ?2)",
                    rusqlite::params![id, bytes],
                )?;
            }
        }
        drop(writer);

        let (_, soa) = NameIndex::load(&db, &AtomicBool::new(false), 64 << 20)?.unwrap();

        // Typo query `"calender"` matches `calendar.txt` in relevance fuzzy mode,
        // but explicit sort MUST disable fuzzy typo fallback.
        let fuzzy_rel = soa.search_with_fuzzy("calender", None, 10);
        assert_eq!(fuzzy_rel.len(), 1);
        assert_eq!(fuzzy_rel[0].name, "calendar.txt");

        let sort_typo_q = crate::norm("calender sort:time");
        let sort_typo_terms = Terms::parse(&sort_typo_q).unwrap();
        let fuzzy_sorted = soa.search_with_fuzzy(&sort_typo_q, Some(&sort_typo_terms), 10);
        assert!(
            fuzzy_sorted.is_empty(),
            "explicit sort must disable fuzzy typo fallback"
        );

        // Direct matches MUST beat Tier-4 weak parent-path matches even when the weak-path child is huge & newest.
        let q_size = crate::norm("report sort:size");
        let t_size = Terms::parse(&q_size).unwrap();
        let hits = soa.search_with_fuzzy(&q_size, Some(&t_size), 10);
        let names: Vec<&str> = hits.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["quarterly_report.pdf", "report_small.txt", "child_huge.bin"]
        );
        assert_eq!(hits[0].matched_by, "name");
        assert_eq!(hits[1].matched_by, "name");
        assert_eq!(hits[2].matched_by, "path");
        assert_eq!(hits[0].mtime, Some(1_700_000_100));
        assert!(hits[0].size_bytes.is_some());

        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }
}
