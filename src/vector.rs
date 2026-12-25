//! Packed IEEE-754 binary16 storage, with a reader for legacy binary32 blobs,
//! plus a two-stage quantized vector engine (1-bit sign + scalar i8 + coarse IVF),
//! monotonic incremental append, and private (`0o600`) binary sidecar caching.
use anyhow::{Result, bail};
use rusqlite::Connection;
use std::{
    fs,
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

/// Single-threaded SIMD below this vector count avoids worker wakeup/sync overhead.
pub(crate) const PARALLEL_SCORE_THRESHOLD: usize = 32_000;

#[derive(Clone, Copy)]
struct VecChunkJob {
    func: unsafe fn(*const (), usize, usize),
    env: *const (),
    start: usize,
    end: usize,
}

// SAFETY: `VecChunkJob` pointers refer to caller-owned `Sync` closures pinned on the
// calling stack until `remaining == 0`.
unsafe impl Send for VecChunkJob {}

struct VecPoolShared {
    generation: u64,
    jobs: Vec<Option<VecChunkJob>>,
    remaining: usize,
    panicked: bool,
}

/// Lightweight persistent worker pool for large SIMD vector scans (`>= 32_000` vectors)
/// and coarse IVF cluster assignment, eliminating per-query `std::thread::scope` OS thread spawns.
struct VectorPool {
    dispatch_lock: Mutex<()>,
    shared: Arc<(Mutex<VecPoolShared>, Condvar, Condvar)>,
    bg_workers: usize,
}

impl VectorPool {
    fn global() -> &'static Self {
        static POOL: OnceLock<VectorPool> = OnceLock::new();
        POOL.get_or_init(Self::new)
    }

    fn new() -> Self {
        let bg_workers =
            thread::available_parallelism().map_or(0, |p| p.get().clamp(1, 8).saturating_sub(1));
        let shared = Arc::new((
            Mutex::new(VecPoolShared {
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
                .name(format!("lumen-vec-{worker_idx}"))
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
                                (job.func)(job.env, job.start, job.end);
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

    fn run_ranges<F>(&self, total: usize, min_parallel: usize, work: F)
    where
        F: Fn(usize, usize) + Sync,
    {
        if total == 0 {
            return;
        }
        if total < min_parallel || self.bg_workers == 0 {
            work(0, total);
            return;
        }
        let Ok(_dispatch) = self.dispatch_lock.try_lock() else {
            work(0, total);
            return;
        };
        let total_workers = (self.bg_workers + 1).min(total);
        let chunk_size = total.div_ceil(total_workers);
        let bg_count = total_workers - 1;

        unsafe fn invoke<F: Fn(usize, usize) + Sync>(env: *const (), start: usize, end: usize) {
            // SAFETY: `env` points to caller's `&F`, valid until `remaining == 0`.
            let f = unsafe { &*(env as *const F) };
            f(start, end);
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
            for (w, slot) in guard.jobs.iter_mut().enumerate().take(bg_count) {
                let start = (w + 1) * chunk_size;
                let end = ((w + 2) * chunk_size).min(total);
                if start < end {
                    *slot = Some(VecChunkJob {
                        func: invoke::<F>,
                        env: env_ptr,
                        start,
                        end,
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

        let local_end = chunk_size.min(total);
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
            Ok(()) => {
                if bg_panicked {
                    panic!("lumen-vec worker panicked");
                }
            }
            Err(payload) => panic::resume_unwind(payload),
        }
    }
}

/// Raw base pointer wrapper for writing strictly disjoint `[start..end)` ranges from `VectorPool`.
struct DisjointMutPtr<T>(*mut T);

// SAFETY: Callers exclusively access non-overlapping `[start..end)` sub-ranges per worker.
unsafe impl<T: Send> Sync for DisjointMutPtr<T> {}

impl<T> DisjointMutPtr<T> {
    #[inline]
    unsafe fn with_range_mut(&self, start: usize, end: usize, f: impl FnOnce(&mut [T])) {
        let slice = unsafe { std::slice::from_raw_parts_mut(self.0.add(start), end - start) };
        f(slice);
    }
}

fn to_half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127;
    let fraction = bits & 0x7fffff;
    let magnitude = match exponent {
        128 if fraction != 0 => 0x7c00 | ((fraction >> 13) as u16).max(1),
        16..=128 => 0x7c00,
        -14..=15 => (((exponent + 15) as u16) << 10) + round_shift(fraction, 13),
        -25..=-15 => round_shift(fraction | 0x800000, (-exponent - 1) as u32),
        _ => 0,
    };
    sign | magnitude
}

fn round_shift(value: u32, shift: u32) -> u16 {
    // Round to nearest, breaking ties toward an even significand.
    ((value + (1 << (shift - 1)) - 1 + ((value >> shift) & 1)) >> shift) as u16
}

fn from_half(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let fraction = u32::from(bits & 0x03ff);
    let magnitude = match (bits >> 10) & 0x1f {
        0 if fraction == 0 => 0,
        0 => {
            let shift = fraction.leading_zeros() - 21;
            ((113 - shift) << 23) | (((fraction << shift) & 0x03ff) << 13)
        }
        31 => 0x7f800000 | (fraction << 13),
        exponent => ((u32::from(exponent) + 112) << 23) | (fraction << 13),
    };
    f32::from_bits(sign | magnitude)
}

pub(super) fn pack(values: &[f32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|&f| to_half(f).to_le_bytes())
        .collect()
}

fn unpack_into(bytes: &[u8], dims: usize, values: &mut Vec<u16>) -> bool {
    if Some(bytes.len()) == dims.checked_mul(2) {
        values.extend(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b)),
        );
    } else if Some(bytes.len()) == dims.checked_mul(4) {
        values.extend(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| to_half(f32::from_le_bytes(*b))),
        );
    } else {
        return false;
    }
    true
}

#[cfg(any(not(target_arch = "aarch64"), test))]
#[inline]
fn dot_f16_f32_scalar(row: &[u16], query: &[f32]) -> f32 {
    assert_eq!(row.len(), query.len());
    row.iter()
        .zip(query)
        .map(|(&bits, &q)| from_half(bits) * q)
        .sum()
}

#[cfg(target_arch = "aarch64")]
#[inline]
fn f16x8_to_f32x4x2(
    src: std::arch::aarch64::uint16x8_t,
) -> (
    std::arch::aarch64::float32x4_t,
    std::arch::aarch64::float32x4_t,
) {
    use std::arch::aarch64::float32x4_t;
    let lo: float32x4_t;
    let hi: float32x4_t;
    // SAFETY: `fcvtl` and `fcvtl2` are ARMv8 baseline NEON instructions that
    // operate purely on vector registers with no memory access or side effects.
    // `lo` uses `out` so it cannot alias `src` before `fcvtl2` reads `src.8h`.
    unsafe {
        core::arch::asm!(
            "fcvtl {lo:v}.4s, {src:v}.4h",
            "fcvtl2 {hi:v}.4s, {src:v}.8h",
            src = in(vreg) src,
            lo = out(vreg) lo,
            hi = lateout(vreg) hi,
            options(pure, nomem, nostack),
        );
    }
    (lo, hi)
}

#[cfg(target_arch = "aarch64")]
#[inline]
fn dot_f16_f32(row: &[u16], query: &[f32]) -> f32 {
    use std::arch::aarch64::{vaddq_f32, vaddvq_f32, vdupq_n_f32, vfmaq_f32, vld1q_f32, vld1q_u16};

    assert_eq!(row.len(), query.len());
    let (row_chunks, row_tail) = row.as_chunks::<16>();
    let (query_chunks, query_tail) = query.as_chunks::<16>();

    // SAFETY: `as_chunks::<16>` ensures each chunk contains 16 valid elements,
    // keeping all 8-u16 and 4-f32 NEON loads within slice bounds.
    let mut sum = unsafe {
        let mut acc0 = vdupq_n_f32(0.0);
        let mut acc1 = vdupq_n_f32(0.0);
        let mut acc2 = vdupq_n_f32(0.0);
        let mut acc3 = vdupq_n_f32(0.0);

        for (r, q) in row_chunks.iter().zip(query_chunks) {
            let rp = r.as_ptr();
            let qp = q.as_ptr();

            let h0 = vld1q_u16(rp);
            let h1 = vld1q_u16(rp.add(8));
            let (a0, a1) = f16x8_to_f32x4x2(h0);
            let (a2, a3) = f16x8_to_f32x4x2(h1);

            let q0 = vld1q_f32(qp);
            let q1 = vld1q_f32(qp.add(4));
            let q2 = vld1q_f32(qp.add(8));
            let q3 = vld1q_f32(qp.add(12));

            acc0 = vfmaq_f32(acc0, a0, q0);
            acc1 = vfmaq_f32(acc1, a1, q1);
            acc2 = vfmaq_f32(acc2, a2, q2);
            acc3 = vfmaq_f32(acc3, a3, q3);
        }

        let acc01 = vaddq_f32(acc0, acc1);
        let acc23 = vaddq_f32(acc2, acc3);
        vaddvq_f32(vaddq_f32(acc01, acc23))
    };

    for (&bits, &q) in row_tail.iter().zip(query_tail) {
        sum += from_half(bits) * q;
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,f16c,fma")]
unsafe fn dot_f16_f32_avx2_f16c_fma(row: &[u16], query: &[f32]) -> f32 {
    use std::arch::x86_64::*;

    let (row_chunks, row_tail) = row.as_chunks::<16>();
    let (query_chunks, query_tail) = query.as_chunks::<16>();
    let mut acc0 = _mm256_setzero_ps();
    let mut acc1 = _mm256_setzero_ps();

    for (r, q) in row_chunks.iter().zip(query_chunks) {
        let rp = r.as_ptr();
        let qp = q.as_ptr();
        // SAFETY: `as_chunks::<16>` guarantees 16 valid elements in both `r` and `q`.
        let h0 = unsafe { _mm_loadu_si128(rp.cast()) };
        let h1 = unsafe { _mm_loadu_si128(rp.add(8).cast()) };
        let a0 = _mm256_cvtph_ps(h0);
        let a1 = _mm256_cvtph_ps(h1);
        let q0 = unsafe { _mm256_loadu_ps(qp) };
        let q1 = unsafe { _mm256_loadu_ps(qp.add(8)) };
        acc0 = _mm256_fmadd_ps(a0, q0, acc0);
        acc1 = _mm256_fmadd_ps(a1, q1, acc1);
    }

    let sum256 = _mm256_add_ps(acc0, acc1);
    let hi128 = _mm256_extractf128_ps::<1>(sum256);
    let lo128 = _mm256_castps256_ps128(sum256);
    let sum128 = _mm_add_ps(lo128, hi128);
    let shuf = _mm_movehdup_ps(sum128);
    let sums = _mm_add_ps(sum128, shuf);
    let hi64 = _mm_movehl_ps(shuf, sums);
    let mut sum = _mm_cvtss_f32(_mm_add_ss(sums, hi64));

    for (&bits, &q) in row_tail.iter().zip(query_tail) {
        sum += from_half(bits) * q;
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx,f16c")]
unsafe fn dot_f16_f32_avx_f16c(row: &[u16], query: &[f32]) -> f32 {
    use std::arch::x86_64::*;

    let (row_chunks, row_tail) = row.as_chunks::<8>();
    let (query_chunks, query_tail) = query.as_chunks::<8>();
    let mut acc = _mm256_setzero_ps();

    for (r, q) in row_chunks.iter().zip(query_chunks) {
        // SAFETY: `as_chunks::<8>` guarantees 8 valid elements in both `r` and `q`.
        let h = unsafe { _mm_loadu_si128(r.as_ptr().cast()) };
        let a = _mm256_cvtph_ps(h);
        let qv = unsafe { _mm256_loadu_ps(q.as_ptr()) };
        acc = _mm256_add_ps(acc, _mm256_mul_ps(a, qv));
    }

    let hi128 = _mm256_extractf128_ps::<1>(acc);
    let lo128 = _mm256_castps256_ps128(acc);
    let sum128 = _mm_add_ps(lo128, hi128);
    let shuf = _mm_movehdup_ps(sum128);
    let sums = _mm_add_ps(sum128, shuf);
    let hi64 = _mm_movehl_ps(shuf, sums);
    let mut sum = _mm_cvtss_f32(_mm_add_ss(sums, hi64));

    for (&bits, &q) in row_tail.iter().zip(query_tail) {
        sum += from_half(bits) * q;
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[inline]
fn dot_f16_f32(row: &[u16], query: &[f32]) -> f32 {
    assert_eq!(row.len(), query.len());
    if std::arch::is_x86_feature_detected!("avx2")
        && std::arch::is_x86_feature_detected!("f16c")
        && std::arch::is_x86_feature_detected!("fma")
    {
        // SAFETY: runtime feature check confirmed AVX2 + F16C + FMA support.
        unsafe { dot_f16_f32_avx2_f16c_fma(row, query) }
    } else if std::arch::is_x86_feature_detected!("avx")
        && std::arch::is_x86_feature_detected!("f16c")
    {
        // SAFETY: runtime feature check confirmed AVX + F16C support.
        unsafe { dot_f16_f32_avx_f16c(row, query) }
    } else {
        dot_f16_f32_scalar(row, query)
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[inline]
fn dot_f16_f32(row: &[u16], query: &[f32]) -> f32 {
    dot_f16_f32_scalar(row, query)
}

pub(super) struct Matrix<T> {
    dims: usize,
    values: Vec<u16>,
    pub rows: Vec<T>,
}

impl<T> Matrix<T> {
    pub fn new(dims: usize) -> Self {
        Self {
            dims,
            values: Vec::new(),
            rows: Vec::new(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn approx_bytes(&self) -> usize {
        self.values.capacity() * std::mem::size_of::<u16>()
            + self.rows.capacity() * std::mem::size_of::<T>()
    }

    pub fn push(&mut self, row: T, bytes: &[u8]) -> bool {
        if !unpack_into(bytes, self.dims, &mut self.values) {
            return false;
        }
        self.rows.push(row);
        true
    }

    pub fn scores(&self, query: &[f32]) -> std::vec::IntoIter<f32> {
        assert_eq!(query.len(), self.dims);
        let n_rows = self.rows.len();
        if self.dims == 0 || n_rows == 0 {
            return vec![0.0_f32; n_rows].into_iter();
        }
        let mut out = vec![0.0_f32; n_rows];
        let dims = self.dims;
        let values = &self.values;
        let out_ptr = DisjointMutPtr(out.as_mut_ptr());
        VectorPool::global().run_ranges(n_rows, PARALLEL_SCORE_THRESHOLD, |start, end| {
            let src_slice = &values[start * dims..end * dims];
            // SAFETY: `VectorPool` assigns disjoint `[start..end)` sub-ranges to each worker.
            unsafe {
                out_ptr.with_range_mut(start, end, |dst_slice| {
                    for (row, dst) in src_slice.chunks_exact(dims).zip(dst_slice.iter_mut()) {
                        *dst = dot_f16_f32(row, query);
                    }
                });
            }
        });
        out.into_iter()
    }
}

#[cfg(test)]
struct CachedMatrix<T> {
    version: i64,
    matrix: Matrix<T>,
    last_used: std::time::Instant,
}

/// Owned by one search connection, with the model fixed by its loader. Read
/// data_version inside the ranking transaction before other catalog reads so
/// matrix rows, scope rules and hit metadata all belong to the same snapshot.
#[cfg(test)]
pub(super) struct MatrixCache<T>(Option<CachedMatrix<T>>);

#[cfg(test)]
impl<T> Default for MatrixCache<T> {
    fn default() -> Self {
        Self(None)
    }
}

#[cfg(test)]
impl<T> MatrixCache<T> {
    fn get_with_version(
        &mut self,
        snapshot: &Connection,
        version: i64,
        load: impl FnOnce(&Connection) -> Result<Matrix<T>>,
    ) -> Result<&Matrix<T>> {
        debug_assert!(!snapshot.is_autocommit());
        if self.0.as_ref().is_none_or(|saved| saved.version != version) {
            // Drop the old matrix before allocating its replacement.
            self.0 = None;
            self.0 = Some(CachedMatrix {
                version,
                matrix: load(snapshot)?,
                last_used: std::time::Instant::now(),
            });
        } else if let Some(saved) = self.0.as_mut() {
            saved.last_used = std::time::Instant::now();
        }
        Ok(&self.0.as_ref().expect("loaded matrix").matrix)
    }

    pub fn get_for_bucket(
        &mut self,
        snapshot: &Connection,
        bucket_key: &str,
        load: impl FnOnce(&Connection) -> Result<Matrix<T>>,
    ) -> Result<&Matrix<T>> {
        let version = crate::bucket_generation(snapshot, bucket_key)?;
        self.get_with_version(snapshot, version, load)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_loaded(&self) -> bool {
        self.0.is_some()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn approx_bytes(&self) -> usize {
        self.0
            .as_ref()
            .map_or(0, |saved| saved.matrix.approx_bytes())
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) -> bool {
        self.0.take().is_some()
    }

    pub fn evict_if_idle(&mut self, max_idle: std::time::Duration) -> bool {
        if self
            .0
            .as_ref()
            .is_some_and(|saved| saved.last_used.elapsed() >= max_idle)
        {
            self.0 = None;
            true
        } else {
            false
        }
    }
}

/// The gate is max(min_cosine, mean + z_threshold * stddev). Use population
/// variance over the finite candidates, before grouping by document or top-k.
pub(super) fn adaptive_floor(scores: &[f32], min_cosine: f32, z_threshold: f64) -> f64 {
    let (mut count, mut mean, mut m2) = (0_u32, 0.0_f64, 0.0_f64);
    for score in scores.iter().copied().filter(|n| n.is_finite()) {
        let score = f64::from(score);
        count += 1;
        let delta = score - mean;
        mean += delta / f64::from(count);
        m2 += delta * (score - mean);
    }
    let min_cosine = f64::from(min_cosine);
    if count >= 8 {
        let stddev = (m2 / f64::from(count)).sqrt();
        if stddev > 1e-6 {
            return min_cosine.max(mean + z_threshold * stddev);
        }
    }
    min_cosine
}

/// Exact dot product between a packed binary16 (or legacy binary32) SQLite BLOB
/// and a float32 query vector, using zero heap allocations for Stage-2 rescoring.
pub(crate) fn dot_blob_f32(bytes: &[u8], query: &[f32]) -> Option<f32> {
    let dims = query.len();
    if Some(bytes.len()) == dims.checked_mul(2) {
        let mut buf = [0_u16; 64];
        let mut sum = 0.0_f32;
        let mut offset = 0usize;
        for chunk in bytes.chunks(128) {
            let count = chunk.len() / 2;
            for (dst, pair) in buf[..count].iter_mut().zip(chunk.as_chunks::<2>().0) {
                *dst = u16::from_le_bytes(*pair);
            }
            sum += dot_f16_f32(&buf[..count], &query[offset..offset + count]);
            offset += count;
        }
        Some(sum)
    } else if Some(bytes.len()) == dims.checked_mul(4) {
        let sum = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .zip(query)
            .map(|(b, &q)| f32::from_le_bytes(*b) * q)
            .sum();
        Some(sum)
    } else {
        None
    }
}

/// Minimum row count at which coarse IVF centroid partitioning activates.
pub(crate) const IVF_MIN_ROWS: usize = 4096;

/// Bytes per quantized vector row in RAM:
/// `dims` bytes (`i8` scalar codes), `ceil(dims / 64) * 8` bytes (1-bit sign signature),
/// and 8 bytes (`f32` scale + `f32` L2 norm).
///
/// At 768 dims this is `768 + 96 + 8 = 872` bytes vs 1,536 bytes for `f16` (and 3,072 for `f32`).
pub(crate) const fn quantized_row_bytes(dims: usize) -> usize {
    dims + dims.div_ceil(64) * 8 + 8
}

/// FNV-1a 64-bit hash used for sidecar scope fingerprints and payload integrity checks.
pub(crate) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[inline]
pub(crate) fn dot_i8_i8_scalar(a: &[i8], b: &[i8]) -> i32 {
    assert_eq!(a.len(), b.len());
    let mut acc = 0_i32;
    for (&x, &y) in a.iter().zip(b) {
        acc += i32::from(x) * i32::from(y);
    }
    acc
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "dotprod")]
unsafe fn dot_i8_i8_neon_dotprod(a: &[i8], b: &[i8]) -> i32 {
    use std::arch::aarch64::{vaddq_s32, vaddvq_s32, vdupq_n_s32, vld1q_s8};

    let (a_chunks64, a_rem64) = a.as_chunks::<64>();
    let (b_chunks64, b_rem64) = b.as_chunks::<64>();
    let mut acc0 = vdupq_n_s32(0);
    let mut acc1 = vdupq_n_s32(0);
    let mut acc2 = vdupq_n_s32(0);
    let mut acc3 = vdupq_n_s32(0);

    for (ac, bc) in a_chunks64.iter().zip(b_chunks64) {
        let ap = ac.as_ptr();
        let bp = bc.as_ptr();
        // SAFETY: `as_chunks::<64>` guarantees 64 valid `i8` elements in both slices.
        unsafe {
            let a0 = vld1q_s8(ap);
            let b0 = vld1q_s8(bp);
            let a1 = vld1q_s8(ap.add(16));
            let b1 = vld1q_s8(bp.add(16));
            let a2 = vld1q_s8(ap.add(32));
            let b2 = vld1q_s8(bp.add(32));
            let a3 = vld1q_s8(ap.add(48));
            let b3 = vld1q_s8(bp.add(48));
            core::arch::asm!(
                "sdot {acc0:v}.4s, {a0:v}.16b, {b0:v}.16b",
                "sdot {acc1:v}.4s, {a1:v}.16b, {b1:v}.16b",
                "sdot {acc2:v}.4s, {a2:v}.16b, {b2:v}.16b",
                "sdot {acc3:v}.4s, {a3:v}.16b, {b3:v}.16b",
                acc0 = inout(vreg) acc0,
                acc1 = inout(vreg) acc1,
                acc2 = inout(vreg) acc2,
                acc3 = inout(vreg) acc3,
                a0 = in(vreg) a0,
                b0 = in(vreg) b0,
                a1 = in(vreg) a1,
                b1 = in(vreg) b1,
                a2 = in(vreg) a2,
                b2 = in(vreg) b2,
                a3 = in(vreg) a3,
                b3 = in(vreg) b3,
                options(pure, nomem, nostack),
            );
        }
    }

    let (a_chunks16, a_tail) = a_rem64.as_chunks::<16>();
    let (b_chunks16, b_tail) = b_rem64.as_chunks::<16>();
    for (ac, bc) in a_chunks16.iter().zip(b_chunks16) {
        // SAFETY: `as_chunks::<16>` guarantees 16 valid `i8` elements in both slices.
        unsafe {
            let va = vld1q_s8(ac.as_ptr());
            let vb = vld1q_s8(bc.as_ptr());
            core::arch::asm!(
                "sdot {acc:v}.4s, {a:v}.16b, {b:v}.16b",
                acc = inout(vreg) acc0,
                a = in(vreg) va,
                b = in(vreg) vb,
                options(pure, nomem, nostack),
            );
        }
    }

    let sum01 = vaddq_s32(acc0, acc1);
    let sum23 = vaddq_s32(acc2, acc3);
    let mut total = vaddvq_s32(vaddq_s32(sum01, sum23));
    if !a_tail.is_empty() {
        total += dot_i8_i8_scalar(a_tail, b_tail);
    }
    total
}

#[cfg(target_arch = "aarch64")]
#[inline]
fn dot_i8_i8_neon_base(a: &[i8], b: &[i8]) -> i32 {
    use std::arch::aarch64::{
        vaddq_s32, vaddvq_s32, vdupq_n_s32, vget_low_s8, vld1q_s8, vmull_high_s8, vmull_s8,
        vpadalq_s16,
    };

    let (a_chunks, a_tail) = a.as_chunks::<16>();
    let (b_chunks, b_tail) = b.as_chunks::<16>();
    // SAFETY: `as_chunks::<16>` ensures every chunk contains 16 valid `i8` elements.
    let mut total = unsafe {
        let mut acc0 = vdupq_n_s32(0);
        let mut acc1 = vdupq_n_s32(0);
        for (ac, bc) in a_chunks.iter().zip(b_chunks) {
            let va = vld1q_s8(ac.as_ptr());
            let vb = vld1q_s8(bc.as_ptr());
            let lo = vmull_s8(vget_low_s8(va), vget_low_s8(vb));
            let hi = vmull_high_s8(va, vb);
            acc0 = vpadalq_s16(acc0, lo);
            acc1 = vpadalq_s16(acc1, hi);
        }
        vaddvq_s32(vaddq_s32(acc0, acc1))
    };
    if !a_tail.is_empty() {
        total += dot_i8_i8_scalar(a_tail, b_tail);
    }
    total
}

#[cfg(target_arch = "aarch64")]
#[inline]
pub(crate) fn dot_i8_i8(a: &[i8], b: &[i8]) -> i32 {
    assert_eq!(a.len(), b.len());
    if std::arch::is_aarch64_feature_detected!("dotprod") {
        // SAFETY: runtime feature check confirmed ARMv8.2 DotProd (`sdot`) support.
        unsafe { dot_i8_i8_neon_dotprod(a, b) }
    } else {
        dot_i8_i8_neon_base(a, b)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn dot_i8_i8_avx2(a: &[i8], b: &[i8]) -> i32 {
    use std::arch::x86_64::*;

    let (a_chunks, a_tail) = a.as_chunks::<32>();
    let (b_chunks, b_tail) = b.as_chunks::<32>();
    let mut acc0 = _mm256_setzero_si256();
    let mut acc1 = _mm256_setzero_si256();
    for (ac, bc) in a_chunks.iter().zip(b_chunks) {
        let ap = ac.as_ptr();
        let bp = bc.as_ptr();
        // SAFETY: `as_chunks::<32>` guarantees 32 valid `i8` elements in both slices.
        unsafe {
            let a_lo = _mm256_cvtepi8_epi16(_mm_loadu_si128(ap.cast()));
            let b_lo = _mm256_cvtepi8_epi16(_mm_loadu_si128(bp.cast()));
            let a_hi = _mm256_cvtepi8_epi16(_mm_loadu_si128(ap.add(16).cast()));
            let b_hi = _mm256_cvtepi8_epi16(_mm_loadu_si128(bp.add(16).cast()));
            acc0 = _mm256_add_epi32(acc0, _mm256_madd_epi16(a_lo, b_lo));
            acc1 = _mm256_add_epi32(acc1, _mm256_madd_epi16(a_hi, b_hi));
        }
    }
    let sum256 = _mm256_add_epi32(acc0, acc1);
    let hi128 = _mm256_extracti128_si256::<1>(sum256);
    let lo128 = _mm256_castsi256_si128(sum256);
    let sum128 = _mm_add_epi32(lo128, hi128);
    let hi64 = _mm_unpackhi_epi64(sum128, sum128);
    let sum64 = _mm_add_epi32(sum128, hi64);
    let hi32 = _mm_shuffle_epi32::<0x01>(sum64);
    let mut total = _mm_cvtsi128_si32(_mm_add_epi32(sum64, hi32));
    if !a_tail.is_empty() {
        total += dot_i8_i8_scalar(a_tail, b_tail);
    }
    total
}

#[cfg(target_arch = "x86_64")]
#[inline]
pub(crate) fn dot_i8_i8(a: &[i8], b: &[i8]) -> i32 {
    assert_eq!(a.len(), b.len());
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: runtime feature check confirmed AVX2 support.
        unsafe { dot_i8_i8_avx2(a, b) }
    } else {
        dot_i8_i8_scalar(a, b)
    }
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[inline]
pub(crate) fn dot_i8_i8(a: &[i8], b: &[i8]) -> i32 {
    dot_i8_i8_scalar(a, b)
}

#[inline]
pub(crate) fn hamming_distance_u64(a: &[u64], b: &[u64]) -> u32 {
    debug_assert_eq!(a.len(), b.len());
    let mut dist = 0_u32;
    for (&x, &y) in a.iter().zip(b) {
        dist += (x ^ y).count_ones();
    }
    dist
}

fn quantize_f32_into(
    values: &[f32],
    signs_out: &mut Vec<u64>,
    codes_out: &mut Vec<i8>,
) -> (f32, f32) {
    let dims = values.len();
    let sign_words = dims.div_ceil(64);
    let mut max_abs = 0.0_f32;
    let mut norm_sq = 0.0_f32;
    for &v in values {
        if v.is_finite() {
            let av = v.abs();
            if av > max_abs {
                max_abs = av;
            }
            norm_sq += v * v;
        }
    }
    let scale = if max_abs > 0.0 { max_abs / 127.0 } else { 0.0 };
    let inv_scale = if scale > 0.0 { 1.0 / scale } else { 0.0 };
    let norm = norm_sq.sqrt();

    let sign_base = signs_out.len();
    signs_out.resize(sign_base + sign_words, 0);
    codes_out.reserve(dims);
    for (j, &v) in values.iter().enumerate() {
        let vf = if v.is_finite() { v } else { 0.0 };
        if vf >= 0.0 {
            signs_out[sign_base + (j >> 6)] |= 1_u64 << (j & 63);
        }
        let q = if scale > 0.0 {
            (vf * inv_scale).round().clamp(-127.0, 127.0) as i8
        } else {
            0
        };
        codes_out.push(q);
    }
    (scale, norm)
}

fn decode_blob_to_f32(bytes: &[u8], dims: usize, scratch: &mut Vec<f32>) -> bool {
    scratch.clear();
    if Some(bytes.len()) == dims.checked_mul(2) {
        scratch.extend(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| from_half(u16::from_le_bytes(*b))),
        );
        true
    } else if Some(bytes.len()) == dims.checked_mul(4) {
        scratch.extend(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b)),
        );
        true
    } else {
        false
    }
}

fn quantize_query_vec(query: &[f32]) -> (Vec<u64>, Vec<i8>, f32) {
    let mut q_signs = Vec::with_capacity(query.len().div_ceil(64));
    let mut q_codes = Vec::with_capacity(query.len());
    let (q_scale, _) = quantize_f32_into(query, &mut q_signs, &mut q_codes);
    (q_signs, q_codes, q_scale)
}

#[derive(Clone)]
struct CoarseIvf {
    dims: usize,
    n_clusters: usize,
    centroid_codes: Vec<i8>,
    centroid_scales: Vec<f32>,
    lists: Vec<Vec<u32>>,
    built_rows: usize,
}

impl CoarseIvf {
    fn approx_bytes(&self) -> usize {
        self.centroid_codes.capacity()
            + self.centroid_scales.capacity() * std::mem::size_of::<f32>()
            + self.lists.capacity() * std::mem::size_of::<Vec<u32>>()
            + self
                .lists
                .iter()
                .map(|l| l.capacity() * std::mem::size_of::<u32>())
                .sum::<usize>()
    }

    fn shrink_to_fit(&mut self) {
        self.centroid_codes.shrink_to_fit();
        self.centroid_scales.shrink_to_fit();
        for list in &mut self.lists {
            list.shrink_to_fit();
        }
        self.lists.shrink_to_fit();
    }

    fn nearest_cluster(&self, row_codes: &[i8]) -> usize {
        let mut best_c = 0usize;
        let mut best_score = f32::NEG_INFINITY;
        for c in 0..self.n_clusters {
            let centroid = &self.centroid_codes[c * self.dims..(c + 1) * self.dims];
            let score = dot_i8_i8(row_codes, centroid) as f32 * self.centroid_scales[c];
            if score > best_score {
                best_score = score;
                best_c = c;
            }
        }
        best_c
    }

    fn rank_clusters(&self, q_codes: &[i8], q_scale: f32) -> Vec<(usize, f32)> {
        let mut ranked: Vec<(usize, f32)> = (0..self.n_clusters)
            .map(|c| {
                let centroid = &self.centroid_codes[c * self.dims..(c + 1) * self.dims];
                let score =
                    dot_i8_i8(q_codes, centroid) as f32 * (q_scale * self.centroid_scales[c]);
                (c, score)
            })
            .collect();
        ranked.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        ranked
    }
}

/// Compact two-stage quantized vector matrix:
/// - 1-bit sign signature (`ceil(dims/64) * 8` bytes, 96 B at 768d)
/// - symmetric `i8` scalar codes (`dims` bytes, 768 B at 768d)
/// - per-row `f32` scale & L2 norm (8 B)
/// - monotonic `row_id` tracking for zero-reload incremental appends
/// - optional coarse IVF partitioning when `rows.len() >= IVF_MIN_ROWS` (4096)
pub(crate) struct QuantizedMatrix<T> {
    dims: usize,
    sign_words: usize,
    signs: Vec<u64>,
    codes: Vec<i8>,
    scales: Vec<f32>,
    norms: Vec<f32>,
    row_ids: Vec<i64>,
    pub rows: Vec<T>,
    max_row_id: i64,
    ivf: Option<CoarseIvf>,
    scratch: Vec<f32>,
}

impl<T> QuantizedMatrix<T> {
    pub fn new(dims: usize) -> Self {
        Self {
            dims,
            sign_words: dims.div_ceil(64),
            signs: Vec::new(),
            codes: Vec::new(),
            scales: Vec::new(),
            norms: Vec::new(),
            row_ids: Vec::new(),
            rows: Vec::new(),
            max_row_id: 0,
            ivf: None,
            scratch: Vec::with_capacity(dims),
        }
    }

    pub fn dims(&self) -> usize {
        self.dims
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn max_row_id(&self) -> i64 {
        self.max_row_id
    }

    pub fn ivf_cluster_count(&self) -> usize {
        self.ivf.as_ref().map_or(0, |ivf| ivf.n_clusters)
    }

    pub fn has_ivf(&self) -> bool {
        self.ivf.is_some() && self.rows.len() >= IVF_MIN_ROWS
    }

    /// Release unused `Vec` doubling slack after bulk SQLite loads.
    pub fn shrink_to_fit(&mut self) {
        self.signs.shrink_to_fit();
        self.codes.shrink_to_fit();
        self.scales.shrink_to_fit();
        self.norms.shrink_to_fit();
        self.row_ids.shrink_to_fit();
        self.rows.shrink_to_fit();
        self.scratch.clear();
        self.scratch.shrink_to_fit();
        if let Some(ref mut ivf) = self.ivf {
            ivf.shrink_to_fit();
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn approx_bytes(&self) -> usize {
        self.signs.capacity() * std::mem::size_of::<u64>()
            + self.codes.capacity() * std::mem::size_of::<i8>()
            + self.scales.capacity() * std::mem::size_of::<f32>()
            + self.norms.capacity() * std::mem::size_of::<f32>()
            + self.row_ids.capacity() * std::mem::size_of::<i64>()
            + self.rows.capacity() * std::mem::size_of::<T>()
            + self.ivf.as_ref().map_or(0, CoarseIvf::approx_bytes)
    }

    /// Vector payload footprint excluding row metadata `T` (for memory budget comparisons).
    #[allow(dead_code)]
    pub fn vector_payload_bytes(&self) -> usize {
        self.signs.len() * std::mem::size_of::<u64>()
            + self.codes.len() * std::mem::size_of::<i8>()
            + self.scales.len() * std::mem::size_of::<f32>()
            + self.norms.len() * std::mem::size_of::<f32>()
    }

    /// Push a row from a packed binary16 or legacy binary32 BLOB with an explicit monotonic `row_id`.
    pub fn push_with_id(&mut self, row_id: i64, row: T, bytes: &[u8]) -> bool {
        if !decode_blob_to_f32(bytes, self.dims, &mut self.scratch) {
            return false;
        }
        let (scale, norm) = quantize_f32_into(&self.scratch, &mut self.signs, &mut self.codes);
        self.scales.push(scale);
        self.norms.push(norm);
        self.row_ids.push(row_id);
        self.rows.push(row);
        if row_id > self.max_row_id {
            self.max_row_id = row_id;
        }
        let row_idx = self.rows.len() - 1;
        if let Some(ref mut ivf) = self.ivf {
            let row_codes = &self.codes[row_idx * self.dims..(row_idx + 1) * self.dims];
            let c = ivf.nearest_cluster(row_codes);
            if let Ok(idx_u32) = u32::try_from(row_idx) {
                ivf.lists[c].push(idx_u32);
            }
        }
        true
    }

    /// Push a row using an implicit monotonic `row_id` equal to `rows.len() + 1`.
    pub fn push(&mut self, row: T, bytes: &[u8]) -> bool {
        let next_id = self.max_row_id.max(self.rows.len() as i64) + 1;
        self.push_with_id(next_id, row, bytes)
    }

    /// Incrementally append a batch of `(row_id, row, blob)` entries without rebuilding
    /// existing quantized rows; incrementally updates IVF posting lists and only rebuilds IVF
    /// when crossing `IVF_MIN_ROWS` or doubling in size.
    pub fn append_rows<B: AsRef<[u8]>>(
        &mut self,
        entries: impl IntoIterator<Item = (i64, T, B)>,
    ) -> usize {
        let mut added = 0usize;
        for (row_id, row, blob) in entries {
            if self.push_with_id(row_id, row, blob.as_ref()) {
                added += 1;
            }
        }
        if added > 0 {
            let needs_build = match &self.ivf {
                None => self.rows.len() >= IVF_MIN_ROWS,
                Some(ivf) => self.rows.len() >= ivf.built_rows.saturating_mul(2),
            };
            if needs_build {
                self.build_ivf();
            }
        }
        added
    }

    /// Build or refresh coarse IVF centroid partitions when `rows.len() >= IVF_MIN_ROWS`.
    pub fn ensure_ivf(&mut self) {
        if self.dims == 0 || self.rows.len() < IVF_MIN_ROWS {
            self.ivf = None;
            return;
        }
        if self
            .ivf
            .as_ref()
            .is_some_and(|ivf| self.rows.len() < ivf.built_rows.saturating_mul(2))
        {
            return;
        }
        self.build_ivf();
    }

    fn build_ivf(&mut self) {
        let n_rows = self.rows.len();
        let dims = self.dims;
        if dims == 0 || n_rows < IVF_MIN_ROWS {
            self.ivf = None;
            return;
        }
        let n_clusters = ((n_rows as f64).sqrt().round() as usize).clamp(32, 256);
        let mut centroids = vec![0.0_f32; n_clusters * dims];
        // Deterministic strided centroid initialization.
        for c in 0..n_clusters {
            let row_idx = (c * n_rows) / n_clusters;
            let row_codes = &self.codes[row_idx * dims..(row_idx + 1) * dims];
            let scale = self.scales[row_idx];
            let norm = self.norms[row_idx];
            let inv_norm = if norm > 1e-12 { scale / norm } else { scale };
            let dst = &mut centroids[c * dims..(c + 1) * dims];
            for (d, &code) in dst.iter_mut().zip(row_codes) {
                *d = f32::from(code) * inv_norm;
            }
        }

        // Fast 3-iteration Lloyd's k-means over a deterministic strided sample.
        let sample_count = (n_clusters * 48).min(n_rows);
        let sample_step = (n_rows / sample_count).max(1);
        let mut c_codes = vec![0_i8; n_clusters * dims];
        let mut c_scales = vec![0.0_f32; n_clusters];
        let quantize_centroids =
            |centroids: &[f32], c_codes: &mut Vec<i8>, c_scales: &mut [f32]| {
                c_codes.clear();
                let mut dummy_signs = Vec::new();
                for c in 0..n_clusters {
                    dummy_signs.clear();
                    let slice = &centroids[c * dims..(c + 1) * dims];
                    let (sc, _) = quantize_f32_into(slice, &mut dummy_signs, c_codes);
                    c_scales[c] = sc;
                }
            };

        let mut sums = vec![0.0_f32; n_clusters * dims];
        let mut counts = vec![0_u32; n_clusters];
        for _ in 0..3 {
            quantize_centroids(&centroids, &mut c_codes, &mut c_scales);
            sums.fill(0.0);
            counts.fill(0);
            let mut row_idx = 0usize;
            while row_idx < n_rows {
                let row_codes = &self.codes[row_idx * dims..(row_idx + 1) * dims];
                let mut best_c = 0usize;
                let mut best_s = f32::NEG_INFINITY;
                for c in 0..n_clusters {
                    let cc = &c_codes[c * dims..(c + 1) * dims];
                    let s = dot_i8_i8(row_codes, cc) as f32 * c_scales[c];
                    if s > best_s {
                        best_s = s;
                        best_c = c;
                    }
                }
                counts[best_c] += 1;
                let scale = self.scales[row_idx];
                let dst = &mut sums[best_c * dims..(best_c + 1) * dims];
                for (d, &code) in dst.iter_mut().zip(row_codes) {
                    *d += f32::from(code) * scale;
                }
                row_idx += sample_step;
            }
            for c in 0..n_clusters {
                if counts[c] == 0 {
                    continue;
                }
                let src = &sums[c * dims..(c + 1) * dims];
                let norm = src.iter().map(|&v| v * v).sum::<f32>().sqrt();
                if norm > 1e-12 {
                    let inv = 1.0 / norm;
                    let dst = &mut centroids[c * dims..(c + 1) * dims];
                    for (d, &s) in dst.iter_mut().zip(src) {
                        *d = s * inv;
                    }
                }
            }
        }

        quantize_centroids(&centroids, &mut c_codes, &mut c_scales);

        // Assign all rows to nearest centroid (parallelized on persistent VectorPool when large).
        let mut assignments = vec![0_u16; n_rows];
        let codes_ref = &self.codes;
        let c_codes_ref = &c_codes;
        let c_scales_ref = &c_scales;
        let assign_ptr = DisjointMutPtr(assignments.as_mut_ptr());
        VectorPool::global().run_ranges(n_rows, 8192, |start, end| {
            // SAFETY: `VectorPool` assigns disjoint `[start..end)` sub-ranges to each worker.
            unsafe {
                assign_ptr.with_range_mut(start, end, |out_chunk| {
                    for (offset, dst) in out_chunk.iter_mut().enumerate() {
                        let row_idx = start + offset;
                        let row_codes = &codes_ref[row_idx * dims..(row_idx + 1) * dims];
                        let mut best_c = 0usize;
                        let mut best_s = f32::NEG_INFINITY;
                        for c in 0..n_clusters {
                            let cc = &c_codes_ref[c * dims..(c + 1) * dims];
                            let score = dot_i8_i8(row_codes, cc) as f32 * c_scales_ref[c];
                            if score > best_s {
                                best_s = score;
                                best_c = c;
                            }
                        }
                        *dst = best_c as u16;
                    }
                });
            }
        });

        let mut lists = vec![Vec::<u32>::new(); n_clusters];
        for (row_idx, &cluster) in assignments.iter().enumerate() {
            if let Ok(idx_u32) = u32::try_from(row_idx) {
                lists[usize::from(cluster)].push(idx_u32);
            }
        }

        self.ivf = Some(CoarseIvf {
            dims,
            n_clusters,
            centroid_codes: c_codes,
            centroid_scales: c_scales,
            lists,
            built_rows: n_rows,
        });
    }

    #[inline]
    fn score_row_i8(&self, row_idx: usize, q_codes: &[i8], q_scale: f32) -> f32 {
        let start = row_idx * self.dims;
        let row_codes = &self.codes[start..start + self.dims];
        dot_i8_i8(row_codes, q_codes) as f32 * (self.scales[row_idx] * q_scale)
    }

    /// Full-matrix Stage-1 Int8 SIMD scoring (single-threaded below 32,000 rows,
    /// persistent `VectorPool` above 32,000 rows).
    pub fn scores(&self, query: &[f32]) -> std::vec::IntoIter<f32> {
        assert_eq!(query.len(), self.dims);
        let n_rows = self.rows.len();
        if self.dims == 0 || n_rows == 0 {
            return vec![0.0_f32; n_rows].into_iter();
        }
        let (_, q_codes, q_scale) = quantize_query_vec(query);
        if q_scale == 0.0 {
            return vec![0.0_f32; n_rows].into_iter();
        }
        let mut out = vec![0.0_f32; n_rows];
        let dims = self.dims;
        let codes = &self.codes;
        let scales = &self.scales;
        let q_codes_ref = &q_codes;
        let out_ptr = DisjointMutPtr(out.as_mut_ptr());
        VectorPool::global().run_ranges(n_rows, PARALLEL_SCORE_THRESHOLD, |start, end| {
            let code_slice = &codes[start * dims..end * dims];
            let scale_slice = &scales[start..end];
            // SAFETY: `VectorPool` assigns disjoint `[start..end)` sub-ranges to each worker.
            unsafe {
                out_ptr.with_range_mut(start, end, |dst_slice| {
                    for ((row, &row_scale), dst) in code_slice
                        .chunks_exact(dims)
                        .zip(scale_slice)
                        .zip(dst_slice.iter_mut())
                    {
                        *dst = dot_i8_i8(row, q_codes_ref) as f32 * (row_scale * q_scale);
                    }
                });
            }
        });
        out.into_iter()
    }

    /// Score an arbitrary subset of row indices into `out` using Int8 SIMD, executing
    /// single-threaded below 32,000 vectors and dispatching via the persistent `VectorPool`
    /// above 32,000 vectors (zero per-query OS thread creation).
    pub fn scores_subset_into(&self, query: &[f32], indices: &[usize], out: &mut [f32]) {
        assert_eq!(query.len(), self.dims);
        assert_eq!(indices.len(), out.len());
        if self.dims == 0 || indices.is_empty() {
            out.fill(0.0);
            return;
        }
        let (_, q_codes, q_scale) = quantize_query_vec(query);
        if q_scale == 0.0 {
            out.fill(0.0);
            return;
        }
        let dims = self.dims;
        let codes = &self.codes;
        let scales = &self.scales;
        let q_codes_ref = &q_codes;
        let out_ptr = DisjointMutPtr(out.as_mut_ptr());
        VectorPool::global().run_ranges(indices.len(), PARALLEL_SCORE_THRESHOLD, |start, end| {
            // SAFETY: `VectorPool` assigns disjoint `[start..end)` sub-ranges to each worker.
            unsafe {
                out_ptr.with_range_mut(start, end, |dst_slice| {
                    for (&row_idx, dst) in indices[start..end].iter().zip(dst_slice.iter_mut()) {
                        let off = row_idx * dims;
                        let row_codes = &codes[off..off + dims];
                        *dst =
                            dot_i8_i8(row_codes, q_codes_ref) as f32 * (scales[row_idx] * q_scale);
                    }
                });
            }
        });
    }

    /// Deterministic strided Int8 SIMD sample of up to `max_samples` eligible rows for
    /// O(1) unbiased `adaptive_floor` estimation alongside `CoarseIvf` two-stage retrieval.
    pub fn sample_scores(
        &self,
        query: &[f32],
        max_samples: usize,
        mut include: impl FnMut(&T) -> bool,
    ) -> Vec<f32> {
        assert_eq!(query.len(), self.dims);
        let n_rows = self.rows.len();
        if self.dims == 0 || n_rows == 0 || max_samples == 0 {
            return Vec::new();
        }
        let (_, q_codes, q_scale) = quantize_query_vec(query);
        if q_scale == 0.0 {
            return vec![0.0_f32; n_rows.min(max_samples)];
        }
        let step = (n_rows / max_samples).max(1);
        let mut samples = Vec::with_capacity(n_rows.min(max_samples));
        let mut idx = 0usize;
        while idx < n_rows && samples.len() < max_samples {
            if include(&self.rows[idx]) {
                samples.push(self.score_row_i8(idx, &q_codes, q_scale));
            }
            idx += step;
        }
        samples
    }

    /// Stage-1 fast shortlist combining coarse IVF probing, 1-bit binary Hamming screening,
    /// and scalar Int8 SIMD scoring. Returns up to `shortlist_k` `(row_idx, approx_score)`
    /// sorted by score DESC.
    pub fn shortlist(&self, query: &[f32], shortlist_k: usize) -> Vec<(usize, f32)> {
        self.shortlist_filtered(query, shortlist_k, |_| true)
    }

    /// Filtered Stage-1 shortlist that skips ineligible rows (e.g. cloud placeholders)
    /// before consuming shortlist capacity slots.
    pub fn shortlist_filtered(
        &self,
        query: &[f32],
        shortlist_k: usize,
        mut include: impl FnMut(&T) -> bool,
    ) -> Vec<(usize, f32)> {
        assert_eq!(query.len(), self.dims);
        let n_rows = self.rows.len();
        if self.dims == 0 || n_rows == 0 || shortlist_k == 0 {
            return Vec::new();
        }
        let target_k = shortlist_k.min(n_rows);
        let (q_signs, q_codes, q_scale) = quantize_query_vec(query);
        if q_scale == 0.0 {
            return self
                .rows
                .iter()
                .enumerate()
                .filter(|(_, row)| include(row))
                .take(target_k)
                .map(|(i, _)| (i, 0.0))
                .collect();
        }

        if let Some(ivf) = &self.ivf
            && n_rows >= IVF_MIN_ROWS
        {
            let ranked_clusters = ivf.rank_clusters(&q_codes, q_scale);
            let n_probe = (ivf.n_clusters / 4).clamp(12, 48).min(ivf.n_clusters);
            let mut candidates: Vec<(usize, f32)> = Vec::with_capacity(target_k * 4);

            // 1. Direct Int8 SIMD scan over top probed IVF clusters.
            for &(cluster_id, _) in ranked_clusters.iter().take(n_probe) {
                for &idx_u32 in &ivf.lists[cluster_id] {
                    let row_idx = idx_u32 as usize;
                    if !include(&self.rows[row_idx]) {
                        continue;
                    }
                    let s = self.score_row_i8(row_idx, &q_codes, q_scale);
                    candidates.push((row_idx, s));
                }
            }

            // 2. Ultra-fast 1-bit binary Hamming residual screen on remaining clusters so even
            //    isotropic/unclustered nearest neighbors are never dropped.
            if n_probe < ivf.n_clusters {
                let binary_budget = (target_k * 12).max(512).min(n_rows);
                let mut bin_hits: Vec<(u32, usize)> = Vec::new();
                let mut max_kept_dist = u32::MAX;
                for &(cluster_id, _) in ranked_clusters.iter().skip(n_probe) {
                    for &idx_u32 in &ivf.lists[cluster_id] {
                        let row_idx = idx_u32 as usize;
                        if !include(&self.rows[row_idx]) {
                            continue;
                        }
                        let s_off = row_idx * self.sign_words;
                        let dist = hamming_distance_u64(
                            &self.signs[s_off..s_off + self.sign_words],
                            &q_signs,
                        );
                        if bin_hits.len() < binary_budget || dist <= max_kept_dist {
                            bin_hits.push((dist, row_idx));
                            if bin_hits.len() >= binary_budget * 2 {
                                bin_hits.select_nth_unstable_by_key(binary_budget - 1, |&(d, _)| d);
                                bin_hits.truncate(binary_budget);
                                max_kept_dist =
                                    bin_hits.iter().map(|&(d, _)| d).max().unwrap_or(u32::MAX);
                            }
                        }
                    }
                }
                if bin_hits.len() > binary_budget {
                    bin_hits.select_nth_unstable_by_key(binary_budget - 1, |&(d, _)| d);
                    bin_hits.truncate(binary_budget);
                }
                for &(_, row_idx) in &bin_hits {
                    let s = self.score_row_i8(row_idx, &q_codes, q_scale);
                    candidates.push((row_idx, s));
                }
            }

            if candidates.len() > target_k {
                candidates.select_nth_unstable_by(target_k - 1, |a, b| {
                    b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
                });
                candidates.truncate(target_k);
            }
            candidates.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            return candidates;
        }

        // Matrices below IVF threshold: full Int8 SIMD scan -> top-K selection.
        let mut all: Vec<(usize, f32)> = self
            .scores(query)
            .enumerate()
            .filter(|&(idx, _)| include(&self.rows[idx]))
            .collect();
        if all.len() > target_k {
            all.select_nth_unstable_by(target_k - 1, |a, b| {
                b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0))
            });
            all.truncate(target_k);
        }
        all.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all
    }

    /// Two-stage retrieval:
    /// - Stage 1: fast binary/IVF + Int8 SIMD shortlist of `shortlist_k` candidates
    /// - Stage 2: exact rescore via `rescore_exact(row_idx)` (e.g. exact f16/f32 dot product)
    pub fn two_stage_top_k(
        &self,
        query: &[f32],
        top_k: usize,
        shortlist_k: usize,
        mut rescore_exact: impl FnMut(usize) -> Option<f32>,
    ) -> Vec<(usize, f32)> {
        if top_k == 0 || self.rows.is_empty() {
            return Vec::new();
        }
        let stage1 = self.shortlist(query, shortlist_k.max(top_k));
        let mut rescored: Vec<(usize, f32)> = stage1
            .into_iter()
            .map(|(idx, approx)| (idx, rescore_exact(idx).unwrap_or(approx)))
            .collect();
        rescored.sort_unstable_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        rescored.truncate(top_k);
        rescored
    }
}

/// Binary serialization trait for row metadata persisted in the optional `<db>-vec-<model>.bin`
/// sidecar cache.
pub(crate) trait SidecarRow: Sized {
    fn write_sidecar(&self, out: &mut Vec<u8>);
    #[cfg_attr(not(test), allow(dead_code))]
    fn read_sidecar(cur: &mut &[u8]) -> Option<Self>;
    fn read_sidecar_stream<R: Read>(
        r: &mut R,
        scratch: &mut Vec<u8>,
        remaining: &mut usize,
    ) -> Option<Self>;
}

pub(crate) fn write_sidecar_str(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn read_sidecar_str(cur: &mut &[u8]) -> Option<Box<str>> {
    let len = read_u32_le(cur)? as usize;
    if cur.len() < len {
        return None;
    }
    let (head, tail) = cur.split_at(len);
    *cur = tail;
    std::str::from_utf8(head).ok().map(Into::into)
}

pub(crate) fn read_sidecar_str_stream<R: Read>(
    r: &mut R,
    scratch: &mut Vec<u8>,
    remaining: &mut usize,
) -> Option<Box<str>> {
    let len = read_u32_le_stream(r, remaining)? as usize;
    *remaining = remaining.checked_sub(len)?;
    scratch.resize(len, 0);
    r.read_exact(scratch).ok()?;
    std::str::from_utf8(scratch).ok().map(Into::into)
}

pub(crate) fn read_u32_le_stream<R: Read>(r: &mut R, remaining: &mut usize) -> Option<u32> {
    *remaining = remaining.checked_sub(4)?;
    let mut buf = [0_u8; 4];
    r.read_exact(&mut buf).ok()?;
    Some(u32::from_le_bytes(buf))
}

pub(crate) fn read_u64_le_stream<R: Read>(r: &mut R, remaining: &mut usize) -> Option<u64> {
    *remaining = remaining.checked_sub(8)?;
    let mut buf = [0_u8; 8];
    r.read_exact(&mut buf).ok()?;
    Some(u64::from_le_bytes(buf))
}

pub(crate) fn read_i64_le_stream<R: Read>(r: &mut R, remaining: &mut usize) -> Option<i64> {
    read_u64_le_stream(r, remaining).map(|v| v as i64)
}

pub(crate) fn read_f32_le_stream<R: Read>(r: &mut R, remaining: &mut usize) -> Option<f32> {
    read_u32_le_stream(r, remaining).map(f32::from_bits)
}

pub(crate) fn read_u32_le(cur: &mut &[u8]) -> Option<u32> {
    if cur.len() < 4 {
        return None;
    }
    let (head, tail) = cur.split_at(4);
    *cur = tail;
    Some(u32::from_le_bytes(head.try_into().ok()?))
}

pub(crate) fn read_u64_le(cur: &mut &[u8]) -> Option<u64> {
    if cur.len() < 8 {
        return None;
    }
    let (head, tail) = cur.split_at(8);
    *cur = tail;
    Some(u64::from_le_bytes(head.try_into().ok()?))
}

pub(crate) fn read_i64_le(cur: &mut &[u8]) -> Option<i64> {
    read_u64_le(cur).map(|v| v as i64)
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn read_f32_le(cur: &mut &[u8]) -> Option<f32> {
    read_u32_le(cur).map(f32::from_bits)
}

impl SidecarRow for i64 {
    fn write_sidecar(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.to_le_bytes());
    }
    fn read_sidecar(cur: &mut &[u8]) -> Option<Self> {
        read_i64_le(cur)
    }
    fn read_sidecar_stream<R: Read>(
        r: &mut R,
        _scratch: &mut Vec<u8>,
        remaining: &mut usize,
    ) -> Option<Self> {
        read_i64_le_stream(r, remaining)
    }
}

impl SidecarRow for usize {
    fn write_sidecar(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(*self as u64).to_le_bytes());
    }
    fn read_sidecar(cur: &mut &[u8]) -> Option<Self> {
        read_u64_le(cur).and_then(|v| usize::try_from(v).ok())
    }
    fn read_sidecar_stream<R: Read>(
        r: &mut R,
        _scratch: &mut Vec<u8>,
        remaining: &mut usize,
    ) -> Option<Self> {
        read_u64_le_stream(r, remaining).and_then(|v| usize::try_from(v).ok())
    }
}

/// Watermark tracking the SQLite snapshot state at the matrix's `max_row_id` so incremental
/// delta checks prove zero deletions or mutations occurred below the watermark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeltaWatermark {
    pub sql_count_le: i64,
    pub sql_sum_le: i64,
}

/// Outcome of an incremental delta check against SQLite.
pub(crate) enum DeltaOutcome {
    /// Delta succeeded in place (appended N new rows, 0 full reloads).
    Applied(usize),
    /// Deletions, scope changes, or in-place updates require a full SQLite reload.
    NeedFullReload,
}

const SIDECAR_MAGIC: &[u8; 8] = b"LUMNQVB1";
const SIDECAR_VERSION: u32 = 1;
const SIDECAR_HEADER_BYTES: usize = 8 + 4 + 4 + 8 + 8 + 8 + 8 + 8 + 8 + 8 + 8; // 80 bytes
const SIDECAR_IO_BUF_BYTES: usize = 64 * 1024;
const MAX_SIDECAR_BYTES: u64 = 1536 * 1024 * 1024;
static SIDECAR_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct Fnv1aHasher {
    hash: u64,
    len: u64,
}

impl Fnv1aHasher {
    fn new() -> Self {
        Self {
            hash: 0xcbf2_9ce4_8422_2325_u64,
            len: 0,
        }
    }

    #[inline]
    fn update(&mut self, bytes: &[u8]) {
        let mut h = self.hash;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        self.hash = h;
        self.len += bytes.len() as u64;
    }
}

struct HashingWriter<W> {
    inner: W,
    hasher: Fnv1aHasher,
}

impl<W> HashingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            hasher: Fnv1aHasher::new(),
        }
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

struct HashingReader<R> {
    inner: R,
    hasher: Fnv1aHasher,
}

impl<R> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Fnv1aHasher::new(),
        }
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_sidecar_header(
    dims: usize,
    version: i64,
    scope_hash: u64,
    n_rows: usize,
    max_row_id: i64,
    watermark: DeltaWatermark,
    payload_len: u64,
    checksum: u64,
) -> [u8; SIDECAR_HEADER_BYTES] {
    let mut hdr = [0_u8; SIDECAR_HEADER_BYTES];
    hdr[0..8].copy_from_slice(SIDECAR_MAGIC);
    hdr[8..12].copy_from_slice(&SIDECAR_VERSION.to_le_bytes());
    hdr[12..16].copy_from_slice(&(dims as u32).to_le_bytes());
    hdr[16..24].copy_from_slice(&version.to_le_bytes());
    hdr[24..32].copy_from_slice(&scope_hash.to_le_bytes());
    hdr[32..40].copy_from_slice(&(n_rows as u64).to_le_bytes());
    hdr[40..48].copy_from_slice(&max_row_id.to_le_bytes());
    hdr[48..56].copy_from_slice(&watermark.sql_count_le.to_le_bytes());
    hdr[56..64].copy_from_slice(&watermark.sql_sum_le.to_le_bytes());
    hdr[64..72].copy_from_slice(&payload_len.to_le_bytes());
    hdr[72..80].copy_from_slice(&checksum.to_le_bytes());
    hdr
}

#[inline]
fn i8_slice_as_bytes(slice: &[i8]) -> &[u8] {
    // SAFETY: `i8` and `u8` have identical size (1) and alignment (1), and every `i8` bit pattern
    // is a valid `u8` matching `(c as u8)`.
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<u8>(), slice.len()) }
}

#[inline]
fn i8_slice_as_bytes_mut(slice: &mut [i8]) -> &mut [u8] {
    // SAFETY: `i8` and `u8` have identical size (1) and alignment (1), and every `u8` bit pattern
    // is a valid `i8` matching `(b as i8)`.
    unsafe { std::slice::from_raw_parts_mut(slice.as_mut_ptr().cast::<u8>(), slice.len()) }
}

/// Build a safe private sidecar cache path `<db>-vec-<model>.bin` next to a disk SQLite database.
/// Returns `None` for in-memory databases or unresolvable paths.
pub(crate) fn sidecar_path_for(conn: &Connection, model_id: &str) -> Option<PathBuf> {
    let raw = conn.path()?;
    if raw.is_empty() || raw == ":memory:" {
        return None;
    }
    let db_path = Path::new(raw);
    let file_name = db_path.file_name()?.to_str()?;
    let hash = fnv1a_64(model_id.as_bytes());
    let mut slug: String = model_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(16)
        .collect();
    if slug.is_empty() {
        slug.push_str("model");
    }
    let sidecar_name = format!("{file_name}-vec-{slug}-{hash:016x}.bin");
    Some(db_path.with_file_name(sidecar_name))
}

#[cfg_attr(not(test), allow(dead_code))]
fn serialize_sidecar<T: SidecarRow>(
    matrix: &QuantizedMatrix<T>,
    version: i64,
    scope_hash: u64,
    watermark: DeltaWatermark,
) -> Vec<u8> {
    let n_rows = matrix.rows.len();
    let mut payload = Vec::with_capacity(
        n_rows
            .saturating_mul(quantized_row_bytes(matrix.dims) + 32)
            .min(64 * 1024 * 1024),
    );
    for &id in &matrix.row_ids {
        payload.extend_from_slice(&id.to_le_bytes());
    }
    for &w in &matrix.signs {
        payload.extend_from_slice(&w.to_le_bytes());
    }
    for &c in &matrix.codes {
        payload.push(c as u8);
    }
    for &s in &matrix.scales {
        payload.extend_from_slice(&s.to_le_bytes());
    }
    for &n in &matrix.norms {
        payload.extend_from_slice(&n.to_le_bytes());
    }
    for row in &matrix.rows {
        row.write_sidecar(&mut payload);
    }
    // Persist coarse IVF tables if present for zero-compute warm start.
    match &matrix.ivf {
        Some(ivf) => {
            payload.push(1);
            payload.extend_from_slice(&(ivf.n_clusters as u32).to_le_bytes());
            payload.extend_from_slice(&(ivf.built_rows as u64).to_le_bytes());
            for &c in &ivf.centroid_codes {
                payload.push(c as u8);
            }
            for &s in &ivf.centroid_scales {
                payload.extend_from_slice(&s.to_le_bytes());
            }
            for list in &ivf.lists {
                payload.extend_from_slice(&(list.len() as u32).to_le_bytes());
                for &idx in list {
                    payload.extend_from_slice(&idx.to_le_bytes());
                }
            }
        }
        None => payload.push(0),
    }

    let checksum = fnv1a_64(&payload);
    let mut out = Vec::with_capacity(SIDECAR_HEADER_BYTES + payload.len());
    out.extend_from_slice(SIDECAR_MAGIC);
    out.extend_from_slice(&SIDECAR_VERSION.to_le_bytes());
    out.extend_from_slice(&(matrix.dims as u32).to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&scope_hash.to_le_bytes());
    out.extend_from_slice(&(n_rows as u64).to_le_bytes());
    out.extend_from_slice(&matrix.max_row_id.to_le_bytes());
    out.extend_from_slice(&watermark.sql_count_le.to_le_bytes());
    out.extend_from_slice(&watermark.sql_sum_le.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&checksum.to_le_bytes());
    debug_assert_eq!(out.len(), SIDECAR_HEADER_BYTES);
    out.extend_from_slice(&payload);
    out
}

struct LoadedSidecar<T> {
    version: i64,
    watermark: DeltaWatermark,
    matrix: QuantizedMatrix<T>,
}

#[cfg_attr(not(test), allow(dead_code))]
fn deserialize_sidecar<T: SidecarRow>(
    bytes: &[u8],
    expected_dims: usize,
    expected_scope_hash: u64,
) -> Option<LoadedSidecar<T>> {
    if bytes.len() < SIDECAR_HEADER_BYTES {
        return None;
    }
    let mut hdr = &bytes[..SIDECAR_HEADER_BYTES];
    if &hdr[..8] != SIDECAR_MAGIC {
        return None;
    }
    hdr = &hdr[8..];
    let format_ver = read_u32_le(&mut hdr)?;
    if format_ver != SIDECAR_VERSION {
        return None;
    }
    let dims = read_u32_le(&mut hdr)? as usize;
    if dims != expected_dims {
        return None;
    }
    let version = read_i64_le(&mut hdr)?;
    let scope_hash = read_u64_le(&mut hdr)?;
    if scope_hash != expected_scope_hash {
        return None;
    }
    let row_count = usize::try_from(read_u64_le(&mut hdr)?).ok()?;
    let max_row_id = read_i64_le(&mut hdr)?;
    let sql_count_le = read_i64_le(&mut hdr)?;
    let sql_sum_le = read_i64_le(&mut hdr)?;
    let payload_len = usize::try_from(read_u64_le(&mut hdr)?).ok()?;
    let expected_checksum = read_u64_le(&mut hdr)?;

    let payload = bytes.get(SIDECAR_HEADER_BYTES..)?;
    if payload.len() != payload_len || fnv1a_64(payload) != expected_checksum {
        return None;
    }
    let mut cur = payload;
    let sign_words = dims.div_ceil(64);
    let total_signs = row_count.checked_mul(sign_words)?;
    let total_codes = row_count.checked_mul(dims)?;

    let mut row_ids = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        row_ids.push(read_i64_le(&mut cur)?);
    }
    let mut signs = Vec::with_capacity(total_signs);
    for _ in 0..total_signs {
        signs.push(read_u64_le(&mut cur)?);
    }
    if cur.len() < total_codes {
        return None;
    }
    let (code_bytes, rest) = cur.split_at(total_codes);
    cur = rest;
    let codes: Vec<i8> = code_bytes.iter().map(|&b| b as i8).collect();

    let mut scales = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        scales.push(read_f32_le(&mut cur)?);
    }
    let mut norms = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        norms.push(read_f32_le(&mut cur)?);
    }
    let mut rows = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        rows.push(T::read_sidecar(&mut cur)?);
    }
    let has_ivf = *cur.first()?;
    cur = &cur[1..];
    let ivf = match has_ivf {
        0 => None,
        1 => {
            let n_clusters = read_u32_le(&mut cur)? as usize;
            let built_rows = usize::try_from(read_u64_le(&mut cur)?).ok()?;
            let total_c = n_clusters.checked_mul(dims)?;
            if n_clusters == 0 || n_clusters > 1024 || cur.len() < total_c {
                return None;
            }
            let (cc_bytes, rest) = cur.split_at(total_c);
            cur = rest;
            let centroid_codes: Vec<i8> = cc_bytes.iter().map(|&b| b as i8).collect();
            let mut centroid_scales = Vec::with_capacity(n_clusters);
            for _ in 0..n_clusters {
                centroid_scales.push(read_f32_le(&mut cur)?);
            }
            let mut lists = Vec::with_capacity(n_clusters);
            for _ in 0..n_clusters {
                let list_len = read_u32_le(&mut cur)? as usize;
                let mut list = Vec::with_capacity(list_len.min(row_count));
                for _ in 0..list_len {
                    let idx = read_u32_le(&mut cur)?;
                    if (idx as usize) >= row_count {
                        return None;
                    }
                    list.push(idx);
                }
                lists.push(list);
            }
            Some(CoarseIvf {
                dims,
                n_clusters,
                centroid_codes,
                centroid_scales,
                lists,
                built_rows,
            })
        }
        _ => return None,
    };
    if !cur.is_empty() {
        return None;
    }

    let mut matrix = QuantizedMatrix {
        dims,
        sign_words,
        signs,
        codes,
        scales,
        norms,
        row_ids,
        rows,
        max_row_id,
        ivf,
        scratch: Vec::with_capacity(dims),
    };
    matrix.ensure_ivf();
    Some(LoadedSidecar {
        version,
        watermark: DeltaWatermark {
            sql_count_le,
            sql_sum_le,
        },
        matrix,
    })
}

fn open_private_sidecar_tmp(path: &Path, tmp_path: &Path) -> Result<fs::File> {
    #[cfg(not(windows))]
    let _ = path;
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        #[cfg(target_os = "macos")]
        let flags = libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
        #[cfg(not(target_os = "macos"))]
        let flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(flags)
            .open(tmp_path)?;
        let meta = f.metadata()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.permissions().mode() & 0o077 != 0
        {
            bail!("sidecar temp file failed 0600 ownership/link invariants");
        }
        f
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::MetadataExt;
        if let Ok(existing) = fs::symlink_metadata(path)
            && (!existing.is_file()
                || crate::platform::is_windows_reparse_point(existing.file_attributes()))
        {
            bail!("refusing to overwrite reparse point sidecar");
        }
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp_path)?
    };
    #[cfg(not(any(unix, windows)))]
    let file = {
        let _ = path;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp_path)?
    };
    Ok(file)
}

fn atomic_rename_private_sidecar(tmp_path: &Path, path: &Path) -> Result<()> {
    // Refuse to replace a symlink target on Unix before atomic rename.
    #[cfg(unix)]
    if let Ok(existing) = fs::symlink_metadata(path)
        && !existing.is_file()
    {
        bail!("refusing to overwrite non-regular sidecar path");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if let Ok(existing) = fs::symlink_metadata(path)
            && (!existing.is_file()
                || crate::platform::is_windows_reparse_point(existing.file_attributes()))
        {
            bail!("refusing to overwrite reparse point sidecar");
        }
    }
    fs::rename(tmp_path, path)?;
    Ok(())
}

fn sidecar_tmp_path(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("sidecar path missing parent"))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow::anyhow!("sidecar path missing UTF-8 filename"))?;
    let seq = SIDECAR_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id())))
}

/// Write a private (`0o600`, `O_NOFOLLOW_ANY` / no-symlink) binary sidecar via atomic rename.
/// Fails cleanly (best-effort) on read-only directories or symlinked targets.
pub(crate) fn write_private_sidecar(path: &Path, data: &[u8]) -> Result<()> {
    let tmp_path = sidecar_tmp_path(path)?;
    let write_result = (|| -> Result<()> {
        let mut file = open_private_sidecar_tmp(path, &tmp_path)?;
        file.write_all(data)?;
        file.flush()?;
        drop(file);
        atomic_rename_private_sidecar(&tmp_path, path)
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_result
}

/// Stream a `QuantizedMatrix` directly to a private (`0o600`, `O_NOFOLLOW_ANY` / no-symlink)
/// sidecar file using a 64 KB `BufWriter` + on-the-fly FNV-1a checksum and `seek(0)` header patch,
/// avoiding any temporary payload/output `Vec<u8>` spike.
fn write_private_sidecar_matrix<T: SidecarRow>(
    matrix: &QuantizedMatrix<T>,
    version: i64,
    scope_hash: u64,
    watermark: DeltaWatermark,
    path: &Path,
) -> Result<()> {
    let tmp_path = sidecar_tmp_path(path)?;
    let write_result = (|| -> Result<()> {
        let mut file = open_private_sidecar_tmp(path, &tmp_path)?;
        // Reserve 80-byte header at offset 0 before attaching HashingWriter so only payload is hashed.
        file.write_all(&[0_u8; SIDECAR_HEADER_BYTES])?;

        let mut writer = BufWriter::with_capacity(SIDECAR_IO_BUF_BYTES, HashingWriter::new(file));
        for &id in &matrix.row_ids {
            writer.write_all(&id.to_le_bytes())?;
        }
        for &w in &matrix.signs {
            writer.write_all(&w.to_le_bytes())?;
        }
        writer.write_all(i8_slice_as_bytes(&matrix.codes))?;
        for &s in &matrix.scales {
            writer.write_all(&s.to_le_bytes())?;
        }
        for &n in &matrix.norms {
            writer.write_all(&n.to_le_bytes())?;
        }
        let mut row_scratch = Vec::with_capacity(256);
        for row in &matrix.rows {
            row_scratch.clear();
            row.write_sidecar(&mut row_scratch);
            writer.write_all(&row_scratch)?;
        }
        match &matrix.ivf {
            Some(ivf) => {
                writer.write_all(&[1_u8])?;
                writer.write_all(&(ivf.n_clusters as u32).to_le_bytes())?;
                writer.write_all(&(ivf.built_rows as u64).to_le_bytes())?;
                writer.write_all(i8_slice_as_bytes(&ivf.centroid_codes))?;
                for &s in &ivf.centroid_scales {
                    writer.write_all(&s.to_le_bytes())?;
                }
                for list in &ivf.lists {
                    writer.write_all(&(list.len() as u32).to_le_bytes())?;
                    for &idx in list {
                        writer.write_all(&idx.to_le_bytes())?;
                    }
                }
            }
            None => writer.write_all(&[0_u8])?,
        }

        let hashing = writer.into_inner().map_err(|e| e.into_error())?;
        let payload_len = hashing.hasher.len;
        let checksum = hashing.hasher.hash;
        let mut file = hashing.inner;

        if (SIDECAR_HEADER_BYTES as u64).saturating_add(payload_len) > MAX_SIDECAR_BYTES {
            bail!("sidecar exceeds MAX_SIDECAR_BYTES");
        }

        let hdr = encode_sidecar_header(
            matrix.dims,
            version,
            scope_hash,
            matrix.rows.len(),
            matrix.max_row_id,
            watermark,
            payload_len,
            checksum,
        );
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&hdr)?;
        file.flush()?;
        drop(file);

        atomic_rename_private_sidecar(&tmp_path, path)
    })();

    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_result
}

fn open_private_sidecar_read(path: &Path) -> Option<(fs::File, u64)> {
    #[cfg(unix)]
    let (file, len) = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
        #[cfg(target_os = "macos")]
        let flags = libc::O_NOFOLLOW_ANY | libc::O_CLOEXEC;
        #[cfg(not(target_os = "macos"))]
        let flags = libc::O_NOFOLLOW | libc::O_CLOEXEC;
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(flags)
            .open(path)
            .ok()?;
        let meta = f.metadata().ok()?;
        if !meta.is_file()
            || meta.nlink() != 1
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.permissions().mode() & 0o077 != 0
            || meta.len() > MAX_SIDECAR_BYTES
        {
            return None;
        }
        (f, meta.len())
    };
    #[cfg(windows)]
    let (file, len) = {
        use std::os::windows::fs::MetadataExt;
        let lmeta = fs::symlink_metadata(path).ok()?;
        if !lmeta.is_file()
            || crate::platform::is_windows_reparse_point(lmeta.file_attributes())
            || lmeta.len() > MAX_SIDECAR_BYTES
        {
            return None;
        }
        let f = fs::OpenOptions::new().read(true).open(path).ok()?;
        let meta = f.metadata().ok()?;
        if !meta.is_file()
            || crate::platform::is_windows_reparse_point(meta.file_attributes())
            || meta.len() > MAX_SIDECAR_BYTES
        {
            return None;
        }
        (f, meta.len())
    };
    #[cfg(not(any(unix, windows)))]
    let (file, len) = {
        let f = fs::OpenOptions::new().read(true).open(path).ok()?;
        let meta = f.metadata().ok()?;
        if !meta.is_file() || meta.len() > MAX_SIDECAR_BYTES {
            return None;
        }
        (f, meta.len())
    };
    Some((file, len))
}

/// Read a private (`0o600`, `O_NOFOLLOW_ANY`) sidecar cache file. Returns `None` on missing,
/// symlinked, wrong-permission, oversized, or unreadable files so callers cleanly fall back.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn read_private_sidecar(path: &Path) -> Option<Vec<u8>> {
    let (mut file, len) = open_private_sidecar_read(path)?;
    let mut bytes = Vec::with_capacity(usize::try_from(len).ok()?);
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Stream-deserialize a private (`0o600`, `O_NOFOLLOW_ANY`) sidecar directly into a
/// `QuantizedMatrix<T>` using a 64 KB `BufReader` and streaming FNV-1a checksum verification,
/// without allocating a full-file `Vec<u8>` buffer in RAM.
fn read_private_sidecar_matrix<T: SidecarRow>(
    path: &Path,
    expected_dims: usize,
    expected_scope_hash: u64,
) -> Option<LoadedSidecar<T>> {
    let (mut file, file_len) = open_private_sidecar_read(path)?;
    if file_len < SIDECAR_HEADER_BYTES as u64 {
        return None;
    }

    let mut hdr_buf = [0_u8; SIDECAR_HEADER_BYTES];
    file.read_exact(&mut hdr_buf).ok()?;
    let mut hdr = &hdr_buf[..];
    if &hdr[..8] != SIDECAR_MAGIC {
        return None;
    }
    hdr = &hdr[8..];
    let format_ver = read_u32_le(&mut hdr)?;
    if format_ver != SIDECAR_VERSION {
        return None;
    }
    let dims = read_u32_le(&mut hdr)? as usize;
    if dims != expected_dims {
        return None;
    }
    let version = read_i64_le(&mut hdr)?;
    let scope_hash = read_u64_le(&mut hdr)?;
    if scope_hash != expected_scope_hash {
        return None;
    }
    let row_count = usize::try_from(read_u64_le(&mut hdr)?).ok()?;
    let max_row_id = read_i64_le(&mut hdr)?;
    let sql_count_le = read_i64_le(&mut hdr)?;
    let sql_sum_le = read_i64_le(&mut hdr)?;
    let payload_len_u64 = read_u64_le(&mut hdr)?;
    let expected_checksum = read_u64_le(&mut hdr)?;

    if (SIDECAR_HEADER_BYTES as u64).checked_add(payload_len_u64)? != file_len {
        return None;
    }
    let payload_len = usize::try_from(payload_len_u64).ok()?;

    let sign_words = dims.div_ceil(64);
    let total_signs = row_count.checked_mul(sign_words)?;
    let total_codes = row_count.checked_mul(dims)?;
    // Verify fixed numeric tables fit inside `payload_len` before reserving any capacities.
    let min_fixed_bytes = row_count
        .checked_mul(8)?
        .checked_add(total_signs.checked_mul(8)?)?
        .checked_add(total_codes)?
        .checked_add(row_count.checked_mul(4)?)?
        .checked_add(row_count.checked_mul(4)?)?
        .checked_add(1)?;
    if min_fixed_bytes > payload_len {
        return None;
    }

    let mut reader = BufReader::with_capacity(SIDECAR_IO_BUF_BYTES, HashingReader::new(file));
    let mut remaining = payload_len;

    let mut row_ids = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        row_ids.push(read_i64_le_stream(&mut reader, &mut remaining)?);
    }
    let mut signs = Vec::with_capacity(total_signs);
    for _ in 0..total_signs {
        signs.push(read_u64_le_stream(&mut reader, &mut remaining)?);
    }
    remaining = remaining.checked_sub(total_codes)?;
    let mut codes = vec![0_i8; total_codes];
    reader.read_exact(i8_slice_as_bytes_mut(&mut codes)).ok()?;

    let mut scales = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        scales.push(read_f32_le_stream(&mut reader, &mut remaining)?);
    }
    let mut norms = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        norms.push(read_f32_le_stream(&mut reader, &mut remaining)?);
    }
    let mut rows = Vec::with_capacity(row_count);
    let mut row_scratch = Vec::with_capacity(256);
    for _ in 0..row_count {
        rows.push(T::read_sidecar_stream(
            &mut reader,
            &mut row_scratch,
            &mut remaining,
        )?);
    }

    remaining = remaining.checked_sub(1)?;
    let mut ivf_tag = [0_u8; 1];
    reader.read_exact(&mut ivf_tag).ok()?;
    let ivf = match ivf_tag[0] {
        0 => None,
        1 => {
            let n_clusters = read_u32_le_stream(&mut reader, &mut remaining)? as usize;
            let built_rows =
                usize::try_from(read_u64_le_stream(&mut reader, &mut remaining)?).ok()?;
            let total_c = n_clusters.checked_mul(dims)?;
            if n_clusters == 0 || n_clusters > 1024 || remaining < total_c {
                return None;
            }
            remaining -= total_c;
            let mut centroid_codes = vec![0_i8; total_c];
            reader
                .read_exact(i8_slice_as_bytes_mut(&mut centroid_codes))
                .ok()?;

            let scales_bytes = n_clusters.checked_mul(4)?;
            if remaining < scales_bytes {
                return None;
            }
            let mut centroid_scales = Vec::with_capacity(n_clusters);
            for _ in 0..n_clusters {
                centroid_scales.push(read_f32_le_stream(&mut reader, &mut remaining)?);
            }
            let mut lists = Vec::with_capacity(n_clusters);
            for _ in 0..n_clusters {
                let list_len = read_u32_le_stream(&mut reader, &mut remaining)? as usize;
                let list_bytes = list_len.checked_mul(4)?;
                if remaining < list_bytes {
                    return None;
                }
                let mut list = Vec::with_capacity(list_len.min(row_count));
                for _ in 0..list_len {
                    let idx = read_u32_le_stream(&mut reader, &mut remaining)?;
                    if (idx as usize) >= row_count {
                        return None;
                    }
                    list.push(idx);
                }
                lists.push(list);
            }
            Some(CoarseIvf {
                dims,
                n_clusters,
                centroid_codes,
                centroid_scales,
                lists,
                built_rows,
            })
        }
        _ => return None,
    };

    if remaining != 0 {
        return None;
    }
    let mut extra = [0_u8; 1];
    if reader.read(&mut extra).ok()? != 0 {
        return None;
    }
    let hasher = reader.into_inner().hasher;
    if hasher.len != payload_len_u64 || hasher.hash != expected_checksum {
        return None;
    }

    let mut matrix = QuantizedMatrix {
        dims,
        sign_words,
        signs,
        codes,
        scales,
        norms,
        row_ids,
        rows,
        max_row_id,
        ivf,
        scratch: Vec::new(),
    };
    matrix.ensure_ivf();
    Some(LoadedSidecar {
        version,
        watermark: DeltaWatermark {
            sql_count_le,
            sql_sum_le,
        },
        matrix,
    })
}

struct CachedQuantized<T> {
    version: i64,
    scope_hash: u64,
    model_id: String,
    watermark: DeltaWatermark,
    matrix: QuantizedMatrix<T>,
    last_used: std::time::Instant,
}

/// Owned by one search connection. Supports bucket generation caching, incremental monotonic
/// `append_rows` delta updates without full SQLite reload, and optional private (`0o600`)
/// binary sidecar warm-start persistence.
pub(crate) struct QuantizedMatrixCache<T> {
    cached: Option<CachedQuantized<T>>,
    full_loads: usize,
    delta_appends: usize,
    sidecar_hits: usize,
}

impl<T> Default for QuantizedMatrixCache<T> {
    fn default() -> Self {
        Self {
            cached: None,
            full_loads: 0,
            delta_appends: 0,
            sidecar_hits: 0,
        }
    }
}

impl<T> QuantizedMatrixCache<T> {
    /// Drop-in compatible bucket loader (used by existing snapshot tests).
    #[allow(dead_code)]
    pub fn get_for_bucket(
        &mut self,
        snapshot: &Connection,
        bucket_key: &str,
        load: impl FnOnce(&Connection) -> Result<QuantizedMatrix<T>>,
    ) -> Result<&QuantizedMatrix<T>> {
        debug_assert!(!snapshot.is_autocommit());
        let version = crate::bucket_generation(snapshot, bucket_key)?;
        if self.cached.as_ref().is_none_or(|s| s.version != version) {
            self.cached = None;
            let mut matrix = load(snapshot)?;
            matrix.ensure_ivf();
            matrix.shrink_to_fit();
            self.full_loads += 1;
            self.cached = Some(CachedQuantized {
                version,
                scope_hash: 0,
                model_id: String::new(),
                watermark: DeltaWatermark::default(),
                matrix,
                last_used: std::time::Instant::now(),
            });
        } else if let Some(saved) = self.cached.as_mut() {
            saved.last_used = std::time::Instant::now();
        }
        Ok(&self.cached.as_ref().expect("loaded matrix").matrix)
    }

    /// Bucket-versioned loader with:
    /// 1. In-memory cache hit when `(version, scope_hash, model_id)` matches
    /// 2. Optional private (`0o600`) binary sidecar warm start on cold cache
    /// 3. Incremental `append_rows` delta path when `version` advanced append-only
    /// 4. Clean fallback to full SQLite reload on scope change / delete / mismatch
    #[allow(clippy::too_many_arguments)]
    pub fn get_or_update<FDelta, FLoad>(
        &mut self,
        snapshot: &Connection,
        bucket_key: &str,
        model_id: &str,
        dims: usize,
        scope_hash: u64,
        sidecar_path: Option<&Path>,
        try_delta: FDelta,
        full_load: FLoad,
    ) -> Result<&QuantizedMatrix<T>>
    where
        T: SidecarRow,
        FDelta: FnOnce(
            &Connection,
            &mut QuantizedMatrix<T>,
            &mut DeltaWatermark,
        ) -> Result<DeltaOutcome>,
        FLoad: FnOnce(&Connection) -> Result<(QuantizedMatrix<T>, DeltaWatermark)>,
    {
        debug_assert!(!snapshot.is_autocommit());
        let version = crate::bucket_generation(snapshot, bucket_key)?;

        // 1. Hot in-memory hit.
        if self.cached.as_ref().is_some_and(|saved| {
            saved.version == version
                && saved.scope_hash == scope_hash
                && saved.model_id == model_id
                && saved.matrix.dims == dims
        }) {
            let saved = self.cached.as_mut().expect("checked");
            saved.last_used = std::time::Instant::now();
            return Ok(&saved.matrix);
        }

        // 2. Cold cache -> attempt private streaming sidecar warm start.
        if self.cached.is_none()
            && let Some(path) = sidecar_path
            && let Some(loaded) = read_private_sidecar_matrix::<T>(path, dims, scope_hash)
            && loaded.version <= version
        {
            self.sidecar_hits += 1;
            self.cached = Some(CachedQuantized {
                version: loaded.version,
                scope_hash,
                model_id: model_id.to_owned(),
                watermark: loaded.watermark,
                matrix: loaded.matrix,
                last_used: std::time::Instant::now(),
            });
            if loaded.version == version {
                return Ok(&self.cached.as_ref().expect("sidecar matrix").matrix);
            }
        }

        // 3. Incremental monotonic append when same scope & model advanced generation.
        let mut applied_delta = false;
        if self.cached.as_ref().is_some_and(|saved| {
            saved.scope_hash == scope_hash
                && saved.model_id == model_id
                && saved.matrix.dims == dims
        }) {
            let saved = self.cached.as_mut().expect("checked");
            match try_delta(snapshot, &mut saved.matrix, &mut saved.watermark)? {
                DeltaOutcome::Applied(added) => {
                    saved.version = version;
                    saved.last_used = std::time::Instant::now();
                    self.delta_appends += 1;
                    if added > 0
                        && let Some(path) = sidecar_path
                    {
                        let _ = write_private_sidecar_matrix(
                            &saved.matrix,
                            version,
                            scope_hash,
                            saved.watermark,
                            path,
                        );
                    }
                    applied_delta = true;
                }
                DeltaOutcome::NeedFullReload => {}
            }
        }
        if applied_delta {
            return Ok(&self.cached.as_ref().expect("delta matrix").matrix);
        }

        // 4. Full reload (drop old matrix first, shrink Vec slack, and stream sidecar to disk).
        self.cached = None;
        let (mut matrix, watermark) = full_load(snapshot)?;
        matrix.ensure_ivf();
        matrix.shrink_to_fit();
        self.full_loads += 1;
        if let Some(path) = sidecar_path {
            let _ = write_private_sidecar_matrix(&matrix, version, scope_hash, watermark, path);
        }
        self.cached = Some(CachedQuantized {
            version,
            scope_hash,
            model_id: model_id.to_owned(),
            watermark,
            matrix,
            last_used: std::time::Instant::now(),
        });
        Ok(&self.cached.as_ref().expect("loaded matrix").matrix)
    }

    #[allow(dead_code)]
    pub fn is_loaded(&self) -> bool {
        self.cached.is_some()
    }

    #[allow(dead_code)]
    pub fn full_load_count(&self) -> usize {
        self.full_loads
    }

    #[allow(dead_code)]
    pub fn delta_append_count(&self) -> usize {
        self.delta_appends
    }

    #[allow(dead_code)]
    pub fn sidecar_hit_count(&self) -> usize {
        self.sidecar_hits
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn approx_bytes(&self) -> usize {
        self.cached
            .as_ref()
            .map_or(0, |saved| saved.matrix.approx_bytes())
    }

    pub fn clear(&mut self) -> bool {
        self.cached.take().is_some()
    }

    pub fn evict_if_idle(&mut self, max_idle: std::time::Duration) -> bool {
        if self
            .cached
            .as_ref()
            .is_some_and(|saved| saved.last_used.elapsed() >= max_idle)
        {
            self.cached = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
pub(crate) mod test_api {
    #[inline(always)]
    pub(crate) fn to_half(value: f32) -> u16 {
        super::to_half(value)
    }

    #[inline(always)]
    pub(crate) fn from_half(bits: u16) -> f32 {
        super::from_half(bits)
    }

    #[inline(always)]
    pub(crate) fn dot_f16_f32(row: &[u16], query: &[f32]) -> f32 {
        super::dot_f16_f32(row, query)
    }

    #[inline(always)]
    pub(crate) fn dot_f16_f32_scalar(row: &[u16], query: &[f32]) -> f32 {
        super::dot_f16_f32_scalar(row, query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_half_roundtrips_and_known_ieee_values_decode() {
        for bits in 0..=u16::MAX {
            assert_eq!(to_half(from_half(bits)), bits, "{bits:04x}");
        }
        for (bits, expected) in [
            (0x0001, 2_f32.powi(-24)),
            (0x03ff, 1023.0 * 2_f32.powi(-24)),
            (0x0400, 2_f32.powi(-14)),
            (0x3555, 0.33325195),
            (0xbc00, -1.0),
            (0x7bff, 65504.0),
            (0x8000, -0.0),
        ] {
            assert_eq!(from_half(bits).to_bits(), expected.to_bits());
        }
        assert_eq!(to_half(1.0 + 2_f32.powi(-11)), 0x3c00);
        assert_eq!(to_half(1.0 + 3.0 * 2_f32.powi(-11)), 0x3c02);
        assert_eq!(to_half(2_f32.powi(-25)), 0);
        assert_eq!(to_half(3.0 * 2_f32.powi(-25)), 2);
        assert_eq!(to_half(65520.0), 0x7c00);
        assert!(from_half(to_half(f32::NAN)).is_nan());
        assert_eq!(pack(&[1.0, -2.0]), [0x00, 0x3c, 0x00, 0xc0]);
    }

    #[test]
    fn adaptive_gate_keeps_only_outliers_when_there_is_enough_signal() {
        let scores = [0.72, 0.73, 0.69, 0.74, 0.72, 0.71, 0.70, 0.94, f32::NAN];
        let floor = adaptive_floor(&scores, 0.65, 1.0);
        assert!(floor > 0.74 && floor < 0.94);
        assert_eq!(adaptive_floor(&scores[..7], 0.65, 1.0), f64::from(0.65_f32));
        assert_eq!(adaptive_floor(&[0.8; 8], 0.65, 1.0), f64::from(0.65_f32));
        assert_eq!(
            adaptive_floor(&[0.0, 0.1, 0.1, 0.2, 0.2, 0.1, 0.1, 0.3], 0.65, 1.0),
            f64::from(0.65_f32)
        );
    }

    #[test]
    fn get_for_bucket_ignores_unrelated_writes_and_falls_back_on_legacy_dbs() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-vector-bucket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");

        // Legacy DB without bucket counters falls back to PRAGMA data_version.
        let legacy_db = dir.join("legacy.sqlite");
        let legacy_writer = Connection::open(&legacy_db).unwrap();
        legacy_writer
            .execute_batch(
                "PRAGMA journal_mode=WAL;
                 CREATE TABLE info(key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE other(n INTEGER);",
            )
            .unwrap();
        let legacy_reader =
            Connection::open_with_flags(&legacy_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let mut legacy_cache = MatrixCache::<i64>::default();
        let mut legacy_loads = 0;
        let load_const = |loads: &mut usize, marker: i64| {
            *loads += 1;
            let mut m = Matrix::new(1);
            m.push(marker, &pack(&[1.0]));
            Ok(m)
        };
        let tx = legacy_reader.unchecked_transaction().unwrap();
        tx.prepare_cached("SELECT 1 FROM main.sqlite_schema LIMIT 1")
            .unwrap()
            .exists([])
            .unwrap();
        assert_eq!(
            legacy_cache
                .get_for_bucket(&tx, "vec_generation", |_| load_const(&mut legacy_loads, 1))
                .unwrap()
                .rows,
            [1]
        );
        tx.commit().unwrap();
        assert_eq!(legacy_loads, 1);

        legacy_writer
            .execute("INSERT INTO other VALUES (1)", [])
            .unwrap();
        let tx = legacy_reader.unchecked_transaction().unwrap();
        tx.prepare_cached("SELECT 1 FROM main.sqlite_schema LIMIT 1")
            .unwrap()
            .exists([])
            .unwrap();
        assert_eq!(
            legacy_cache
                .get_for_bucket(&tx, "vec_generation", |_| load_const(&mut legacy_loads, 2))
                .unwrap()
                .rows,
            [2]
        );
        tx.commit().unwrap();
        assert_eq!(legacy_loads, 2);

        // Full Lumen DB with independent buckets does not evict on unrelated writes.
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let reader = crate::open_read(&db).unwrap();
        let mut cache = MatrixCache::<i64>::default();
        let mut loads = 0;

        let read_once = |cache: &mut MatrixCache<i64>, loads: &mut usize, marker: i64| {
            let tx = reader.unchecked_transaction().unwrap();
            tx.prepare_cached("SELECT 1 FROM main.sqlite_schema LIMIT 1")
                .unwrap()
                .exists([])
                .unwrap();
            let rows = cache
                .get_for_bucket(&tx, "vec_generation", |_| load_const(loads, marker))
                .unwrap()
                .rows
                .clone();
            tx.commit().unwrap();
            rows
        };

        assert_eq!(read_once(&mut cache, &mut loads, 10), [10]);
        assert_eq!(loads, 1);

        // Unrelated item + image writes advance data_version and other buckets, NOT vec_generation.
        writer
            .execute_batch(
                "INSERT INTO item VALUES(1,'/a','a','file','local','a','','','/a',0);
                 INSERT INTO image_scope VALUES(1,'/img',1);",
            )
            .unwrap();
        assert_eq!(read_once(&mut cache, &mut loads, 20), [10]);
        assert_eq!(loads, 1);

        // Semantic write advances vec_generation and reloads the matrix.
        writer
            .execute_batch(
                "INSERT INTO document VALUES(1,'body','body');
                 INSERT INTO semantic_chunk(id,document_id,start_byte,end_byte) VALUES(1,1,0,4);",
            )
            .unwrap();
        assert_eq!(read_once(&mut cache, &mut loads, 30), [30]);
        assert_eq!(loads, 2);

        drop((legacy_reader, legacy_writer, reader, writer));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packed_u16_storage_and_legacy_f32_push() {
        let mut matrix = Matrix::new(4);
        let row0 = [1.0_f32, -2.5, 0.25, 2_f32.powi(-20)];
        let row1 = [-0.5_f32, 3.0, 0.0, -2_f32.powi(-18)];

        // Packed binary16 push copies 2 bytes per dimension directly.
        assert!(matrix.push(0_usize, &pack(&row0)));
        assert_eq!(matrix.values.len(), 4);
        assert_eq!(std::mem::size_of_val(matrix.values.as_slice()), 8);

        // Legacy 4-byte f32 blob push converts via to_half into u16 storage.
        let legacy_bytes: Vec<u8> = row1.iter().flat_map(|f| f.to_le_bytes()).collect();
        assert!(matrix.push(1_usize, &legacy_bytes));
        assert_eq!(matrix.rows, [0, 1]);
        assert_eq!(matrix.values.len(), 8);
        assert_eq!(
            &matrix.values[4..8],
            &row1.map(to_half),
            "legacy f32 blob should convert via to_half"
        );

        // Mismatched byte lengths must be rejected without mutating rows or values.
        assert!(!matrix.push(2_usize, &[0_u8; 6]));
        assert!(!matrix.push(2_usize, &[0_u8; 12]));
        assert_eq!(matrix.rows, [0, 1]);
        assert_eq!(matrix.values.len(), 8);

        let query = [0.5_f32, -1.0, 4.0, 1024.0];
        let got: Vec<f32> = matrix.scores(&query).collect();
        let expected: Vec<f32> = matrix
            .values
            .as_chunks::<4>()
            .0
            .iter()
            .map(|row| dot_f16_f32_scalar(row, &query))
            .collect();
        for (g, e) in got.iter().zip(&expected) {
            assert!((g - e).abs() < 1e-4, "got={g} expected={e}");
        }
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn neon_fcvtl_matches_from_half_for_all_u16() {
        use std::arch::aarch64::vld1q_u16;

        let all_bits: Vec<u16> = (0..=u16::MAX).collect();
        for chunk in all_bits.as_chunks::<8>().0 {
            let v = unsafe { vld1q_u16(chunk.as_ptr()) };
            let (lo, hi) = f16x8_to_f32x4x2(v);
            let converted: [f32; 8] = unsafe {
                let lo_arr: [f32; 4] = std::mem::transmute(lo);
                let hi_arr: [f32; 4] = std::mem::transmute(hi);
                [
                    lo_arr[0], lo_arr[1], lo_arr[2], lo_arr[3], hi_arr[0], hi_arr[1], hi_arr[2],
                    hi_arr[3],
                ]
            };
            for (&bits, &got) in chunk.iter().zip(&converted) {
                let expected = from_half(bits);
                if expected.is_nan() {
                    assert!(got.is_nan(), "expected NaN for {bits:#06x}");
                } else {
                    assert_eq!(
                        got.to_bits(),
                        expected.to_bits(),
                        "mismatch for half {bits:#06x}"
                    );
                }
            }
        }
    }

    #[test]
    fn dot_parity_across_dims_with_negatives_and_subnormals() {
        let special = [
            -0.0_f32,
            2_f32.powi(-24),           // smallest positive binary16 subnormal
            -1023.0 * 2_f32.powi(-24), // largest negative binary16 subnormal
            0.333_251_95,
            -1.75,
            12.5,
            -0.0625,
            2_f32.powi(-14), // smallest normal
        ];
        for dims in [1_usize, 7, 15, 16, 17, 768] {
            let mut matrix = Matrix::new(dims);
            // Push multiple rows so odd dimensions exercise unaligned 2-byte row starts.
            for row_idx in 0..5 {
                let raw: Vec<f32> = (0..dims)
                    .map(|j| {
                        let base = special[(j + row_idx) % special.len()];
                        if j % 5 == 0 {
                            base
                        } else {
                            let sign = if (j + row_idx) % 2 == 0 { 1.0 } else { -1.0 };
                            sign * (((j * 13 + row_idx * 7) % 100) as f32 / 257.0)
                        }
                    })
                    .collect();
                assert!(matrix.push(row_idx, &pack(&raw)));
            }
            let query: Vec<f32> = (0..dims)
                .map(|j| {
                    let sign = if j % 3 == 0 { -1.0 } else { 1.0 };
                    sign * (((j * 17 + 3) % 89) as f32 / 113.0 + 0.05)
                })
                .collect();

            let actual: Vec<f32> = matrix.scores(&query).collect();
            assert_eq!(actual.len(), 5);
            for (row_idx, &got) in actual.iter().enumerate() {
                let row = &matrix.values[row_idx * dims..(row_idx + 1) * dims];
                let expected = dot_f16_f32_scalar(row, &query);
                assert!(
                    (got - expected).abs() < 1e-4,
                    "dims={dims} row={row_idx}: got={got} expected={expected}"
                );
            }
        }
    }

    #[test]
    fn parallel_scores_parity_above_threshold() {
        const ROWS: usize = 5000;
        const DIMS: usize = 35; // Exercises multi-16 NEON loop + tail + unaligned row offsets.
        let mut matrix = Matrix::new(DIMS);
        for row_idx in 0..ROWS {
            let raw: Vec<f32> = (0..DIMS)
                .map(|j| {
                    let sign = if (row_idx + j) % 2 == 0 { 1.0 } else { -1.0 };
                    let mag = ((row_idx * 31 + j * 17) % 120) as f32 / 300.0;
                    if j == 0 && row_idx % 9 == 0 {
                        sign * 2_f32.powi(-21)
                    } else {
                        sign * mag
                    }
                })
                .collect();
            assert!(matrix.push(row_idx, &pack(&raw)));
        }
        let query: Vec<f32> = (0..DIMS)
            .map(|j| ((j as f32) * 0.13 - 1.5) * 0.25)
            .collect();

        let scores: Vec<f32> = matrix.scores(&query).collect();
        assert_eq!(scores.len(), ROWS);
        for (row_idx, &got) in scores.iter().enumerate() {
            let row = &matrix.values[row_idx * DIMS..(row_idx + 1) * DIMS];
            let expected = dot_f16_f32_scalar(row, &query);
            assert!(
                (got - expected).abs() < 1e-4,
                "row={row_idx}: got={got} expected={expected}"
            );
        }
    }

    #[test]
    fn matrix_cache_tracks_bytes_and_evicts_when_idle() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-vector-evict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("index.sqlite");
        let (writer, _) = crate::open_write(&db, false).unwrap();
        let reader = crate::open_read(&db).unwrap();
        let mut cache = MatrixCache::<usize>::default();
        assert!(!cache.is_loaded());
        assert_eq!(cache.approx_bytes(), 0);
        assert!(!cache.evict_if_idle(std::time::Duration::ZERO));

        let tx = reader.unchecked_transaction().unwrap();
        let _ = cache
            .get_for_bucket(&tx, "vec_generation", |_| {
                let mut m = Matrix::new(16);
                let row = [0.25_f32; 16];
                assert!(m.push(1, &pack(&row)));
                Ok(m)
            })
            .unwrap();
        tx.commit().unwrap();
        assert!(cache.is_loaded());
        assert!(cache.approx_bytes() >= 32);
        assert!(!cache.evict_if_idle(std::time::Duration::from_secs(3600)));
        assert!(cache.is_loaded());
        assert!(cache.evict_if_idle(std::time::Duration::ZERO));
        assert!(!cache.is_loaded());
        assert_eq!(cache.approx_bytes(), 0);

        drop((reader, writer));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dot_i8_simd_matches_scalar_across_all_dims_and_extremes() {
        for dims in [0_usize, 1, 7, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 768] {
            let a: Vec<i8> = (0..dims)
                .map(|j| match j % 7 {
                    0 => -127,
                    1 => 127,
                    2 => 0,
                    3 => -128,
                    _ => ((j as i32 * 37) % 255 - 127) as i8,
                })
                .collect();
            let b: Vec<i8> = (0..dims)
                .map(|j| match j % 5 {
                    0 => 127,
                    1 => -127,
                    2 => -128,
                    _ => ((j as i32 * 53) % 255 - 127) as i8,
                })
                .collect();
            assert_eq!(
                dot_i8_i8(&a, &b),
                dot_i8_i8_scalar(&a, &b),
                "i8 dot mismatch at dims={dims}"
            );
        }
    }

    #[test]
    fn scores_subset_into_and_vector_pool_match_scalar_below_and_above_32k_threshold() {
        const DIMS: usize = 32;
        const ROWS: usize = 33_000; // > PARALLEL_SCORE_THRESHOLD (32_000) to exercise VectorPool
        let mut qm = QuantizedMatrix::<usize>::new(DIMS);
        let mut raw = vec![0.0_f32; DIMS];
        for r in 0..ROWS {
            for (j, slot) in raw.iter_mut().enumerate() {
                let sign = if (r + j) % 2 == 0 { 1.0 } else { -1.0 };
                *slot = sign * (((r * 13 + j * 7) % 100) as f32 / 100.0 + 0.05);
            }
            assert!(qm.push(r, &pack(&raw)));
        }
        let query: Vec<f32> = (0..DIMS).map(|j| ((j as f32) - 15.5) * 0.1).collect();
        let full: Vec<f32> = qm.scores(&query).collect();
        assert_eq!(full.len(), ROWS);

        // Above-threshold subset (32,500 rows) exercises persistent VectorPool path.
        let large_indices: Vec<usize> = (0..32_500).rev().collect();
        let mut large_out = vec![0.0_f32; large_indices.len()];
        qm.scores_subset_into(&query, &large_indices, &mut large_out);
        for (&idx, &got) in large_indices.iter().zip(&large_out) {
            assert_eq!(got.to_bits(), full[idx].to_bits(), "row={idx}");
        }

        // Below-threshold subset (512 rows) exercises single-threaded SIMD path.
        let small_indices: Vec<usize> = (0..512).map(|i| i * 61).collect();
        let mut small_out = vec![0.0_f32; small_indices.len()];
        qm.scores_subset_into(&query, &small_indices, &mut small_out);
        for (&idx, &got) in small_indices.iter().zip(&small_out) {
            assert_eq!(got.to_bits(), full[idx].to_bits(), "row={idx}");
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct TestSidecarMeta {
        id: i64,
        label: Box<str>,
    }

    impl SidecarRow for TestSidecarMeta {
        fn write_sidecar(&self, out: &mut Vec<u8>) {
            out.extend_from_slice(&self.id.to_le_bytes());
            write_sidecar_str(out, &self.label);
        }

        fn read_sidecar(cur: &mut &[u8]) -> Option<Self> {
            let id = read_i64_le(cur)?;
            let label = read_sidecar_str(cur)?;
            Some(Self { id, label })
        }

        fn read_sidecar_stream<R: Read>(
            r: &mut R,
            scratch: &mut Vec<u8>,
            remaining: &mut usize,
        ) -> Option<Self> {
            let id = read_i64_le_stream(r, remaining)?;
            let label = read_sidecar_str_stream(r, scratch, remaining)?;
            Some(Self { id, label })
        }
    }

    #[test]
    fn streaming_sidecar_matches_in_memory_wire_format_and_rejects_corruption() {
        let dir = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("lumen-streaming-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Test both non-IVF (129 rows) and CoarseIvf (4120 rows >= IVF_MIN_ROWS) matrices,
        // plus verify shrink_to_fit() removes Vec doubling capacity slack.
        for (label, n_rows) in [("no-ivf", 129_usize), ("with-ivf", IVF_MIN_ROWS + 24)] {
            const DIMS: usize = 24;
            let mut matrix = QuantizedMatrix::<TestSidecarMeta>::new(DIMS);
            let mut raw = vec![0.0_f32; DIMS];
            for r in 0..n_rows {
                for (j, slot) in raw.iter_mut().enumerate() {
                    let sign = if (r + j) % 2 == 0 { 1.0 } else { -1.0 };
                    *slot = sign * (((r * 19 + j * 11) % 97) as f32 / 97.0 + 0.02);
                }
                let row_id = (r as i64) * 3 + 7;
                assert!(matrix.push_with_id(
                    row_id,
                    TestSidecarMeta {
                        id: row_id,
                        label: format!("doc-{label}-{r:04}-骑车.md").into(),
                    },
                    &pack(&raw),
                ));
            }
            matrix.ensure_ivf();
            assert_eq!(matrix.has_ivf(), n_rows >= IVF_MIN_ROWS);

            // Non-power-of-two row count leaves Vec doubling slack until shrink_to_fit().
            assert!(matrix.codes.capacity() > matrix.codes.len());
            matrix.shrink_to_fit();
            assert_eq!(matrix.codes.capacity(), matrix.codes.len());
            assert_eq!(matrix.signs.capacity(), matrix.signs.len());
            assert_eq!(matrix.scales.capacity(), matrix.scales.len());
            assert_eq!(matrix.norms.capacity(), matrix.norms.len());
            assert_eq!(matrix.row_ids.capacity(), matrix.row_ids.len());
            assert_eq!(matrix.rows.capacity(), matrix.rows.len());

            let version = 42_i64;
            let scope_hash = 0xdead_beef_cafe_f00d_u64;
            let watermark = DeltaWatermark {
                sql_count_le: n_rows as i64,
                sql_sum_le: 123_456_789,
            };
            let path = dir.join(format!("sidecar-{label}.bin"));

            // 1. Streaming writer must produce the EXACT byte-for-byte wire format of serialize_sidecar.
            write_private_sidecar_matrix(&matrix, version, scope_hash, watermark, &path).unwrap();
            let streamed_bytes = read_private_sidecar(&path).expect("private sidecar readable");
            let expected_bytes = serialize_sidecar(&matrix, version, scope_hash, watermark);
            assert_eq!(
                streamed_bytes, expected_bytes,
                "{label}: streaming writer must match serialize_sidecar byte-for-byte"
            );

            // 2. Legacy deserialize_sidecar and streaming read_private_sidecar_matrix must agree 100%.
            let legacy =
                deserialize_sidecar::<TestSidecarMeta>(&streamed_bytes, DIMS, scope_hash).unwrap();
            let loaded =
                read_private_sidecar_matrix::<TestSidecarMeta>(&path, DIMS, scope_hash).unwrap();
            assert_eq!(loaded.version, version);
            assert_eq!(loaded.watermark, watermark);
            assert_eq!(loaded.matrix.dims, legacy.matrix.dims);
            assert_eq!(loaded.matrix.max_row_id, legacy.matrix.max_row_id);
            assert_eq!(loaded.matrix.row_ids, legacy.matrix.row_ids);
            assert_eq!(loaded.matrix.signs, legacy.matrix.signs);
            assert_eq!(loaded.matrix.codes, legacy.matrix.codes);
            assert_eq!(loaded.matrix.scales, legacy.matrix.scales);
            assert_eq!(loaded.matrix.norms, legacy.matrix.norms);
            assert_eq!(loaded.matrix.rows, legacy.matrix.rows);
            assert_eq!(
                loaded.matrix.ivf_cluster_count(),
                legacy.matrix.ivf_cluster_count()
            );

            // 3. Mismatched dims or scope_hash rejected cleanly.
            assert!(
                read_private_sidecar_matrix::<TestSidecarMeta>(&path, DIMS + 1, scope_hash)
                    .is_none()
            );
            assert!(
                read_private_sidecar_matrix::<TestSidecarMeta>(&path, DIMS, scope_hash ^ 1)
                    .is_none()
            );

            // 4. Payload bit flip (FNV-1a mismatch) rejected cleanly.
            let corrupt_path = dir.join(format!("corrupt-{label}.bin"));
            let mut flipped = streamed_bytes.clone();
            let mid = SIDECAR_HEADER_BYTES + (flipped.len() - SIDECAR_HEADER_BYTES) / 2;
            flipped[mid] ^= 0x40;
            write_private_sidecar(&corrupt_path, &flipped).unwrap();
            assert!(
                read_private_sidecar_matrix::<TestSidecarMeta>(&corrupt_path, DIMS, scope_hash)
                    .is_none()
            );

            // 5. Truncated file and trailing-garbage file rejected cleanly.
            let trunc_path = dir.join(format!("trunc-{label}.bin"));
            write_private_sidecar(&trunc_path, &streamed_bytes[..streamed_bytes.len() - 3])
                .unwrap();
            assert!(
                read_private_sidecar_matrix::<TestSidecarMeta>(&trunc_path, DIMS, scope_hash)
                    .is_none()
            );

            let trailing_path = dir.join(format!("trailing-{label}.bin"));
            let mut trailing = streamed_bytes.clone();
            trailing.push(0xaa);
            write_private_sidecar(&trailing_path, &trailing).unwrap();
            assert!(
                read_private_sidecar_matrix::<TestSidecarMeta>(&trailing_path, DIMS, scope_hash)
                    .is_none()
            );

            // 6. Corrupted huge row_count in small file must reject before allocating OOM capacity.
            let bogus_hdr_path = dir.join(format!("bogus-count-{label}.bin"));
            let mut bogus = streamed_bytes.clone();
            bogus[32..40].copy_from_slice(&(u32::MAX as u64).to_le_bytes());
            write_private_sidecar(&bogus_hdr_path, &bogus).unwrap();
            assert!(
                read_private_sidecar_matrix::<TestSidecarMeta>(&bogus_hdr_path, DIMS, scope_hash)
                    .is_none()
            );

            // 7. Wrong Unix permissions (0o644) rejected cleanly.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
                assert!(
                    read_private_sidecar_matrix::<TestSidecarMeta>(&path, DIMS, scope_hash)
                        .is_none()
                );
            }
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
