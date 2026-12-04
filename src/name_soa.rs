//! Compact, immutable name-search snapshot. Row IDs are dense offsets into
//! columns, never SQLite row IDs. Only the winning rows allocate hit paths.
use crate::{
    Hit, Result, open_read, pinyin,
    query::{Kind, Terms},
};
use std::{
    borrow::Cow,
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, HashMap},
    mem::size_of,
    path::Path,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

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

#[derive(Default)]
pub(crate) struct Pool {
    pub(crate) bytes: String,
    pub(crate) ends: Vec<u32>,
}

impl Pool {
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
        if new_len > limit || self.ends.len() >= u32::MAX as usize {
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

    pub(crate) fn range(&self, id: usize) -> (usize, usize) {
        let start = if id == 0 {
            0
        } else {
            self.ends[id - 1] as usize
        };
        (start, self.ends[id] as usize)
    }

    pub(crate) fn get(&self, id: usize) -> &str {
        let (start, end) = self.range(id);
        &self.bytes[start..end]
    }

    fn capacity_bytes(&self) -> usize {
        self.bytes.capacity() + capacity_bytes(&self.ends)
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

fn capacity_bytes<T>(column: &Vec<T>) -> usize {
    column.capacity() * size_of::<T>()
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
    let slice = pool.bytes.as_bytes();
    let end_pos = pool.ends[row_end - 1] as usize;
    let mut row = row_start;
    let mut pos = if row_start == 0 {
        0
    } else {
        pool.ends[row_start - 1] as usize
    };
    while row < row_end && pos + needle.len() <= end_pos {
        let Some(rel) = find_bytes(&slice[pos..end_pos], needle) else {
            break;
        };
        let hit = pos + rel;
        while pool.ends[row] as usize <= hit {
            row += 1;
        }
        let row_end_byte = pool.ends[row] as usize;
        if hit + needle.len() <= row_end_byte {
            on_hit(row);
        }
        // Any later hit inside row < row_end_byte either belongs to the same matched row
        // or exceeds row_end_byte, so jumping to row + 1 preserves every valid match.
        row += 1;
        pos = row_end_byte;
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

#[derive(Default)]
pub(crate) struct NameIndex {
    pub(crate) names: Pool,
    // Sparse data in a byte pool: original display (when it differs), full
    // pinyin, initials. Rows without any of these have an empty slice.
    pub(crate) extras: Pool,
    pub(crate) parent_ids: Vec<u32>,
    pub(crate) flags: Vec<u8>,
    pub(crate) kinds: Vec<Kind>,
    pub(crate) mtime: Vec<u32>,
    pub(crate) size_codes: Vec<u16>,
    pub(crate) parent_paths: Pool,
    pub(crate) parent_folded: Pool,
    pub(crate) parent_flags: Vec<u8>,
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

// Path-only separation, worst tier, best filename tier, and total tier come first,
// keeping filename+path disambiguated matches ahead of pure parent-path filler,
// cleanliness, recency, and kind. Width and lexical path stabilize ties.
#[derive(Eq, PartialEq)]
struct Ranked<'a> {
    score: (bool, u8, u8, u16, bool, bool, Reverse<u32>, u8, usize),
    parent: &'a str,
    display: &'a str,
    id: usize,
}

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
        let (start, end) = self.parent_folded.range(parent_id);
        if end > start {
            &self.parent_folded.bytes[start..end]
        } else {
            self.parent_paths.get(parent_id)
        }
    }

    pub(crate) fn load(
        db: &Path,
        cancel: &AtomicBool,
        budget: usize,
    ) -> Result<Option<(i64, Self)>> {
        let home =
            crate::platform::home_env().and_then(|home| crate::absolute(Path::new(&home)).ok());
        let conn = open_read(db)?;
        let tx = conn.unchecked_transaction()?;
        let scope = crate::saved_index_scope(&tx)?;
        let Some(generation) = super::name_generation(&tx)? else {
            return Ok(None);
        };
        #[cfg(test)]
        super::maybe_pause_load_for_test(db);
        let effective_budget = budget.min(u32::MAX as usize);
        let mut index = Self::default();
        let mut intern = HashMap::<Box<str>, u32>::new();
        let mut used_bytes = 0usize;
        let mtime = if super::has_mtime(&tx)? {
            "i.mtime"
        } else {
            "0"
        };
        let (size_col, size_join) = if super::has_item_size(&tx)? {
            ("coalesce(s.bytes,-1)", "LEFT JOIN item_size s ON s.id=i.id")
        } else {
            ("-1", "")
        };
        let mut stmt = tx.prepare(&format!(
            "SELECT i.path,i.display,i.kind,i.availability,i.name,i.full,i.initials,i.searchable_path,{mtime},{size_col}
             FROM item i {size_join} WHERE i.availability<>'unverified' ORDER BY i.id"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            if cancel.load(Relaxed) {
                return Ok(None);
            }
            let path = row.get_ref(0)?.as_str()?;
            let display = row.get_ref(1)?.as_str()?;
            let directory = row.get_ref(2)?.as_str()? == "directory";
            let availability = match row.get_ref(3)?.as_str()? {
                "local" => LOCAL,
                "provider_metadata_only" => PROVIDER,
                "placeholder" => PLACEHOLDER,
                _ => return Ok(None),
            };
            let name = row.get_ref(4)?.as_str()?;
            let full = row.get_ref(5)?.as_str()?;
            let initials = row.get_ref(6)?.as_str()?;
            let folded = row.get_ref(7)?.as_str()?;
            let mtime: i64 = row.get(8)?;
            let size_bytes: i64 = row.get(9)?;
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
            let existing_parent = intern.get(parent).copied();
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
            let fixed_row_bytes =
                size_of::<u32>() * 4 + size_of::<u16>() + size_of::<u8>() + size_of::<Kind>();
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
                let parent_path = Path::new(parent);
                let flags = if home
                    .as_ref()
                    .is_some_and(|home| parent_path.starts_with(home))
                {
                    USER_AREA
                } else {
                    0
                } | if is_installed_app_dir(parent_path, home.as_deref()) {
                    INSTALLED_APP
                } else {
                    0
                } | if path_has_noise_or_backup_segment(parent_path)
                    || scope.as_ref().map_or_else(
                        || crate::sensitive_path(parent_path),
                        |scope| scope.is_sensitive_excluded(parent_path),
                    )
                    || scope.as_ref().map_or_else(
                        || {
                            crate::system_path(parent_path)
                                && crate::scope_paths::curated_app_match(parent_path)
                                    != Some(crate::scope_paths::CuratedMatch::Allowed)
                        },
                        |scope| scope.is_system_excluded(parent_path),
                    ) {
                    NOISE
                } else {
                    0
                };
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
                push(&mut index.parent_flags, flags);
                intern.insert(parent.into(), id);
                id
            };
            let pflags = index.parent_flags[parent_id as usize];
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
                    || scope.as_ref().map_or_else(
                        || crate::sensitive_path(Path::new(display)),
                        |scope| scope.is_sensitive_excluded(Path::new(path)),
                    ))
            {
                flags |= NOISE;
            }
            if !index.names.try_push(&[name], effective_budget) {
                return Ok(None);
            }
            if !has_extra {
                if !index.extras.try_push(&[], effective_budget) {
                    return Ok(None);
                }
            } else {
                flags |= HAS_EXTRA;
                if !index.extras.try_push(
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
            }
            used_bytes = next_used;
            let item_kind = Kind::classify(name, directory);
            #[cfg(windows)]
            if item_kind != Kind::App
                || (flags & INSTALLED_APP != 0
                    && is_windows_start_menu_dir(parent)
                    && (directory || strip_windows_app_suffix(name).is_none()))
            {
                flags &= !INSTALLED_APP;
            }
            #[cfg(not(windows))]
            if item_kind != Kind::App {
                flags &= !INSTALLED_APP;
            }
            push(&mut index.parent_ids, parent_id);
            push(&mut index.flags, flags);
            push(&mut index.kinds, item_kind);
            push(&mut index.mtime, mtime.clamp(0, i64::from(u32::MAX)) as u32);
            push(&mut index.size_codes, encode_size_u16(size_bytes));
            if index.capacity_bytes() > effective_budget {
                return Ok(None);
            }
        }
        drop(intern);
        index.names.shrink_to_fit();
        index.extras.shrink_to_fit();
        index.parent_ids.shrink_to_fit();
        index.flags.shrink_to_fit();
        index.kinds.shrink_to_fit();
        index.mtime.shrink_to_fit();
        index.size_codes.shrink_to_fit();
        index.parent_paths.shrink_to_fit();
        index.parent_folded.shrink_to_fit();
        index.parent_flags.shrink_to_fit();
        Ok(Some((generation, index)))
    }

    pub(super) fn capacity_bytes(&self) -> usize {
        self.names.capacity_bytes()
            + self.extras.capacity_bytes()
            + capacity_bytes(&self.parent_ids)
            + capacity_bytes(&self.flags)
            + capacity_bytes(&self.kinds)
            + capacity_bytes(&self.mtime)
            + capacity_bytes(&self.size_codes)
            + self.parent_paths.capacity_bytes()
            + self.parent_folded.capacity_bytes()
            + capacity_bytes(&self.parent_flags)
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

    fn finish_hits(heap: BinaryHeap<Ranked<'_>>, flags_col: &[u8]) -> Vec<Hit> {
        heap.into_sorted_vec()
            .into_iter()
            .map(|row| {
                let flags = flags_col[row.id];
                let path = [row.parent, row.display].concat();
                Hit {
                    path,
                    name: row.display.to_owned(),
                    kind: if flags & DIRECTORY != 0 {
                        "directory"
                    } else {
                        "file"
                    }
                    .to_owned(),
                    availability: match flags & (PROVIDER | PLACEHOLDER) {
                        PROVIDER => "provider_metadata_only",
                        PLACEHOLDER => "placeholder",
                        _ => "local",
                    }
                    .to_owned(),
                    matched_by: if row.score.0 {
                        "path"
                    } else if row.score.1 == 3 || row.score.2 == 3 {
                        "pinyin"
                    } else {
                        "name"
                    }
                    .to_owned(),
                    snippet: None,
                    document_stamp: None,
                    pdf_page: None,
                    score: None,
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
        let prefix = rank_prefix(worst, best, sum, flags, self.mtime[id], kind);
        if heap.peek().is_some_and(|top| {
            heap.len() == ctx.limit
                && prefix
                    > (
                        top.score.0,
                        top.score.1,
                        top.score.2,
                        top.score.3,
                        top.score.4,
                        top.score.5,
                        top.score.6,
                        top.score.7,
                    )
        }) {
            return;
        }
        let (display, _, _) = self.extras(id);
        let display = if display.is_empty() { name } else { display };
        let ranked = Ranked {
            score: (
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

    pub(crate) fn search(&self, query: &str, terms: Option<&Terms>, limit: usize) -> Vec<Hit> {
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
        let ctx = QueryContext {
            words: &words,
            terms,
            path_state: path_state.as_deref(),
            limit,
        };

        let mut merged = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
        if let Some(p_idx) = primary_idx {
            let primary = &words[p_idx];
            let needle = primary.text.as_bytes();
            run_chunks(workers, n, limit, &mut merged, |start, end| {
                let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                scan_pool_chunk(&self.names, start, end, needle, |id| {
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
                    if self.flags[id] & HAS_EXTRA == 0
                        || find_bytes(self.names.get(id).as_bytes(), needle).is_some()
                    {
                        return;
                    }
                    self.consider(&mut heap, &ctx, id, None);
                });
                if let Some(legacy) = &primary.legacy {
                    let legacy_bytes = legacy.key.as_bytes();
                    scan_pool_chunk(&self.extras, start, end, legacy_bytes, |id| {
                        if self.flags[id] & HAS_EXTRA == 0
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

            // Tier-4 parent-path fallback only needed if fewer than `limit` all-name matches were found.
            if !(merged.len() == limit
                && merged
                    .peek()
                    .is_some_and(|top| !top.score.0 && top.score.1 < 4))
            {
                let parent_word_hit: Vec<bool> = (0..num_parents)
                    .map(|p| find_bytes(self.parent_folded_str(p).as_bytes(), needle).is_some())
                    .collect();
                let parent_hits = &parent_word_hit;
                run_chunks(workers, n, limit, &mut merged, |start, end| {
                    let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                    for id in start..end {
                        if parent_hits[self.parent_ids[id] as usize]
                            && self.name_tier(id, primary).is_none()
                        {
                            self.consider(&mut heap, &ctx, id, Some((p_idx, 4)));
                        }
                    }
                    heap
                });
            }
        } else {
            run_chunks(workers, n, limit, &mut merged, |start, end| {
                let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
                for id in start..end {
                    self.consider(&mut heap, &ctx, id, None);
                }
                heap
            });
        }
        Self::finish_hits(merged, &self.flags)
    }

    /// Returns up to `limit` most recently modified local user-area files directly from RAM.
    pub(crate) fn recent_files(&self, limit: usize) -> Vec<Hit> {
        if limit == 0 || self.flags.is_empty() {
            return Vec::new();
        }
        let mut heap = BinaryHeap::<Ranked<'_>>::with_capacity(limit);
        for id in 0..self.flags.len() {
            let flags = self.flags[id];
            if flags & (DIRECTORY | NOISE | PLACEHOLDER) != 0 {
                continue;
            }
            let mtime = self.mtime[id];
            if mtime == 0 {
                continue;
            }
            let prefix = rank_prefix(0, 0, 0, flags, mtime, self.kinds[id]);
            if heap.peek().is_some_and(|top| {
                heap.len() == limit
                    && prefix
                        > (
                            top.score.0,
                            top.score.1,
                            top.score.2,
                            top.score.3,
                            top.score.4,
                            top.score.5,
                            top.score.6,
                            top.score.7,
                        )
            }) {
                continue;
            }
            let name = self.names.get(id);
            let (display, _, _) = self.extras(id);
            let display = if display.is_empty() { name } else { display };
            let ranked = Ranked {
                score: (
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
        Self::finish_hits(heap, &self.flags)
    }
}

struct QueryContext<'a, 'q> {
    words: &'a [Word<'q>],
    terms: Option<&'a Terms>,
    path_state: Option<&'a [u8]>,
    limit: usize,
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
    let chunk_size = n.div_ceil(workers);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for w in 0..workers {
            let start = w * chunk_size;
            let end = ((w + 1) * chunk_size).min(n);
            if start < end {
                let work = &work;
                handles.push(scope.spawn(move || work(start, end)));
            }
        }
        for handle in handles {
            merge_heap(merged, handle.join().unwrap(), limit);
        }
    });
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
            let ranked = Ranked {
                score: (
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
        NameIndex::finish_hits(heap, &index.flags)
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
}
