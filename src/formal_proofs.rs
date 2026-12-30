#![allow(clippy::cast_possible_truncation)]

#[path = "../tests/formal_support/mod.rs"]
mod formal_support;

use crate::{
    Hit, Scope, child_prefix_bounds, norm, open_write,
    pinyin::{self, legacy, readings_for_test},
    query::{Terms, test_api as query_api},
    scope_paths::{
        CuratedMatch, curated_app_match, curated_harness_match, hard_sensitive_dot_segment,
        has_dot_component, has_hard_sensitive_dot_segment, has_im_internal_segment,
        is_sensitive_credential_file,
    },
    vector::{Matrix, adaptive_floor, pack, test_api as vec_api},
};
use formal_support::{
    PropRunner, bfs_check, gen_ascii_string, gen_bytes, gen_f32_interesting, gen_path_segment,
    gen_posix_path, gen_unicode_string, gen_unicode_with_nul, prop_cases, prop_seed, shrink_path,
    shrink_slice, shrink_string, shrink_u64, shrink_usize,
};
use rusqlite::params;
use std::{
    collections::{BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let raw = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        #[cfg(windows)]
        let base = raw
            .to_str()
            .and_then(|s| s.strip_prefix(r"\\?\"))
            .map_or_else(|| raw.clone(), PathBuf::from);
        #[cfg(not(windows))]
        let base = raw;
        for _ in 0..64 {
            let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = base.join(format!("lumen-formal-{tag}-{}-{seq}", std::process::id()));
            if fs::create_dir(&dir).is_ok() {
                return Self(dir);
            }
        }
        panic!("failed to allocate temp dir for {tag}");
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ============================================================================
// 1. SIMD find_bytes & scan_pool_chunk Equivalence Proofs
// ============================================================================

fn naive_find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[test]
fn simd_find_bytes_exhaustive_lane_boundaries() {
    use crate::name_fast::find_bytes;

    for hlen in 0..=65 {
        for nlen in 0..=33 {
            if nlen == 0 {
                let h = vec![b'x'; hlen];
                assert_eq!(find_bytes(&h, &[]), naive_find(&h, &[]));
                continue;
            }
            if nlen > hlen {
                let h = vec![b'a'; hlen];
                let n = vec![b'a'; nlen];
                assert_eq!(find_bytes(&h, &n), None);
                continue;
            }

            // Test adversarial needle with distinct first, middle, and last bytes,
            // plus false-anchor collisions at every SIMD lane alignment.
            let mut needle = vec![b'm'; nlen];
            needle[0] = b'A';
            if nlen >= 2 {
                needle[nlen - 1] = b'Z';
            }
            if nlen >= 3 {
                needle[nlen / 2] = b'M';
            }

            let max_start = hlen - nlen;
            // Cover start, NEON 16B boundaries, and end.
            let mut positions: Vec<usize> = (0..=max_start)
                .filter(|&p| {
                    p <= 2
                        || (13..=19).contains(&p)
                        || (29..=35).contains(&p)
                        || (45..=51).contains(&p)
                        || p + 2 >= max_start
                })
                .collect();
            positions.dedup();

            for pos in positions {
                let mut hay = vec![b'.'; hlen];
                // Inject false first+last anchors before the true match.
                if pos > 0 && nlen >= 2 {
                    hay[0] = b'A';
                    hay[nlen - 1] = b'Z';
                }
                hay[pos..pos + nlen].copy_from_slice(&needle);
                assert_eq!(
                    find_bytes(&hay, &needle),
                    naive_find(&hay, &needle),
                    "hlen={hlen} nlen={nlen} pos={pos}"
                );
            }

            // Near-miss: first and last bytes match across the whole buffer, middle differs.
            if nlen >= 3 {
                let mut hay = vec![b'm'; hlen];
                for p in (0..=max_start).step_by(nlen.max(1)) {
                    hay[p] = b'A';
                    hay[p + nlen - 1] = b'Z';
                    hay[p + nlen / 2] = b'X';
                }
                assert_eq!(
                    find_bytes(&hay, &needle),
                    naive_find(&hay, &needle),
                    "near-miss hlen={hlen} nlen={nlen}"
                );
            }
        }
    }
}

#[test]
fn simd_find_bytes_randomized_multikb_equivalence() {
    use crate::name_fast::find_bytes;

    let runner = PropRunner::with_cases(300);
    runner.run("simd_find_bytes_randomized_multikb", |rng, _case| {
        let hlen = rng.gen_range_usize(0, 4097);
        let mut hay = if rng.gen_bool() {
            gen_unicode_string(rng, (hlen / 2).max(1)).into_bytes()
        } else {
            (0..hlen).map(|_| rng.next_u8()).collect()
        };
        if hay.len() > 4096 {
            hay.truncate(4096);
        }
        let nlen = if hay.is_empty() || rng.gen_chance(1, 10) {
            rng.usize_below(64)
        } else {
            rng.gen_range_usize(1, 65)
        };
        let mut needle = if !hay.is_empty() && rng.gen_bool() {
            let start = rng.usize_below(hay.len());
            let end = (start + nlen).min(hay.len());
            hay[start..end].to_vec()
        } else {
            gen_bytes(rng, nlen)
        };
        if needle.len() > 40 && rng.gen_bool() {
            needle.truncate(rng.gen_range_usize(1, 17));
        }
        assert_eq!(find_bytes(&hay, &needle), naive_find(&hay, &needle));
    });
}

#[test]
fn scan_pool_chunk_adversarial_and_randomized_equivalence() {
    use crate::name_fast::{Pool, scan_pool_chunk};

    // Deterministic adversarial case: empty rows, cross-row false match, multiple hits in row,
    // false match followed by real match in subsequent row, and UTF-8 multi-byte rows.
    let mut pool = Pool::default();
    let rows = [
        "",
        "x",
        "ab",
        "cd", // "ab" + "cd" forms cross-row false match for "abcd"
        "abcd_abcd",
        "",
        "pre_ab",
        "cd_abcd_post", // cross-row false match at start, THEN real match inside row 7!
        "中文方案前缀",
        "方案后缀",
        "ab",
        "cd",
    ];
    for r in rows {
        pool.push(&[r]);
    }
    for needle in ["", "a", "abcd", "ab", "方案", "方案前缀方案", "missing"] {
        for start in 0..=rows.len() {
            for end in start..=rows.len() {
                let mut got = Vec::new();
                scan_pool_chunk(&pool, start, end, needle.as_bytes(), |id| got.push(id));
                let expected: Vec<usize> = (start..end)
                    .filter(|&id| {
                        !needle.is_empty()
                            && naive_find(pool.get(id).as_bytes(), needle.as_bytes()).is_some()
                    })
                    .collect();
                assert_eq!(got, expected, "needle={needle:?} range={start}..{end}");
            }
        }
    }

    // Randomized multi-row Pool fuzzing.
    let runner = PropRunner::with_cases(300);
    runner.run("scan_pool_chunk_randomized", |rng, _case| {
        let mut pool = Pool::default();
        let row_count = rng.gen_range_usize(1, 60);
        let shared = gen_unicode_string(rng, 8).replace('\0', "");
        let half = shared.chars().count() / 2;
        let left: String = shared.chars().take(half).collect();
        let right: String = shared.chars().skip(half).collect();

        for _ in 0..row_count {
            let row = match rng.usize_below(6) {
                0 => String::new(),
                1 => left.clone(),
                2 => right.clone(),
                3 => format!("{right}_{shared}_{shared}"),
                4 => gen_ascii_string(rng, 40).replace('\0', ""),
                _ => gen_unicode_string(rng, 32).replace('\0', ""),
            };
            pool.push(&[&row]);
        }

        let needle_str = if !shared.is_empty() && rng.gen_bool() {
            shared
        } else {
            gen_unicode_string(rng, 16).replace('\0', "")
        };
        let needle = needle_str.as_bytes();
        let row_start = rng.usize_below(row_count + 1);
        let row_end = rng.gen_range_usize(row_start, row_count + 1);

        let mut got = Vec::new();
        scan_pool_chunk(&pool, row_start, row_end, needle, |id| got.push(id));
        let expected: Vec<usize> = (row_start..row_end)
            .filter(|&id| {
                !needle.is_empty() && naive_find(pool.get(id).as_bytes(), needle).is_some()
            })
            .collect();
        assert_eq!(got, expected);
    });
}

// ============================================================================
// 2. IEEE-754 Binary16 Proofs (src/vector.rs)
// ============================================================================

/// Pure mathematical IEEE-754 binary16 -> binary32 reference specification.
fn ref_from_half(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exp = (bits >> 10) & 0x1f;
    let frac = u32::from(bits & 0x03ff);
    if exp == 0 {
        if frac == 0 {
            return f32::from_bits(sign);
        }
        // Value = (-1)^s * frac * 2^-24. Normalize so implicit bit sits at bit 23.
        let mut f = frac;
        let mut e: i32 = -24 + 10; // value = f * 2^(e - 10)
        while (f & 0x0400) == 0 {
            f <<= 1;
            e -= 1;
        }
        let mant32 = (f & 0x03ff) << 13;
        let exp32 = (e + 127) as u32;
        f32::from_bits(sign | (exp32 << 23) | mant32)
    } else if exp == 31 {
        if frac == 0 {
            f32::from_bits(sign | 0x7f80_0000)
        } else {
            f32::from_bits(sign | 0x7f80_0000 | (frac << 13))
        }
    } else {
        let exp32 = (i32::from(exp) - 15 + 127) as u32;
        f32::from_bits(sign | (exp32 << 23) | (frac << 13))
    }
}

/// Pure mathematical IEEE-754 binary32 -> binary16 round-to-nearest-even spec.
#[inline]
fn ref_to_half(bits: u32) -> Result<u16, u16> {
    let sign = ((bits >> 16) & 0x8000) as u16;
    let biased_exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x7f_ffff;

    if biased_exp == 255 {
        if frac == 0 {
            return Ok(sign | 0x7c00); // +/- Inf
        }
        // Any quiet/payload NaN preserving sign and non-zero mantissa is valid; return Err(sign) sentinel for NaN check.
        return Err(sign);
    }
    if biased_exp == 0 && frac == 0 {
        return Ok(sign); // +/- 0.0
    }

    let (exp, sig): (i32, u32) = if biased_exp == 0 {
        // Subnormal f32 (exp <= -126) -> always well below binary16 underflow (< 2^-25)
        return Ok(sign);
    } else {
        (biased_exp - 127, frac | 0x80_0000)
    };

    if exp < -25 {
        return Ok(sign);
    }
    if exp >= 16 {
        return Ok(sign | 0x7c00);
    }

    if exp <= -15 {
        // Subnormal binary16 range (or carry into min normal 0x0400).
        // Value = sig * 2^(exp - 23), target unit = 2^-24 => shift = (-1 - exp) in 14..=24.
        let shift = (-1 - exp) as u32;
        let q = sig >> shift;
        let mask = (1_u32 << shift) - 1;
        let rem = sig & mask;
        let half = 1_u32 << (shift - 1);
        let rounded = if rem > half || (rem == half && (q & 1) == 1) {
            q + 1
        } else {
            q
        };
        return Ok(sign | (rounded as u16));
    }

    // Normal binary16 range: -14 <= exp <= 15.
    // Value = sig * 2^(exp - 23), target unit = 2^(exp - 10) => shift = 13.
    let q = sig >> 13; // in 1024..=2047
    let rem = sig & 0x1fff;
    let rounded = if rem > 0x1000 || (rem == 0x1000 && (q & 1) == 1) {
        q + 1
    } else {
        q
    };
    let mut out_exp = exp + 15;
    let out_frac = if rounded == 2048 {
        out_exp += 1;
        0_u16
    } else {
        (rounded - 1024) as u16
    };
    if out_exp >= 31 {
        Ok(sign | 0x7c00)
    } else {
        Ok(sign | ((out_exp as u16) << 10) | out_frac)
    }
}

#[test]
fn vector_from_half_exhaustive_and_roundtrip() {
    for bits in 0..=u16::MAX {
        let got = vec_api::from_half(bits);
        let expected = ref_from_half(bits);
        if expected.is_nan() {
            assert!(got.is_nan(), "bits={bits:#06x}");
            assert_eq!(got.to_bits() >> 31, expected.to_bits() >> 31);
            let rt = vec_api::to_half(got);
            assert_eq!(rt & 0x8000, bits & 0x8000);
            assert_eq!(rt & 0x7c00, 0x7c00);
            assert_ne!(rt & 0x03ff, 0);
        } else {
            assert_eq!(
                got.to_bits(),
                expected.to_bits(),
                "from_half mismatch for {bits:#06x}"
            );
            assert_eq!(vec_api::to_half(got), bits, "roundtrip {bits:#06x}");
        }
    }
}

#[test]
fn vector_to_half_exact_exponent_and_rounding_boundaries() {
    // Exhaustive over key fraction patterns across exponents -26..=17 (both signs).
    let fracs = [
        0x00_0000_u32,
        0x00_0001,
        0x00_0fff,
        0x00_1000,
        0x00_1001,
        0x00_2000,
        0x00_3000,
        0x3f_ffff,
        0x40_0000,
        0x40_0001,
        0x7f_efff,
        0x7f_f000,
        0x7f_f001,
        0x7f_ffff,
    ];
    for sign in [0_u32, 0x8000_0000] {
        for exp in -26_i32..=17 {
            let biased = (exp + 127) as u32;
            for frac in fracs {
                let bits = sign | (biased << 23) | frac;
                let got = vec_api::to_half(f32::from_bits(bits));
                let expected = ref_to_half(bits).expect("finite");
                assert_eq!(
                    got, expected,
                    "bits={bits:#010x} exp={exp} frac={frac:#08x}: got={got:#06x} expected={expected:#06x}"
                );
            }
        }
    }

    // Subnormal->normal carry: (1 - 2^-11) * 2^-14 = 2^-15 * (1 + 2047/2048) -> 0x0400
    assert_eq!(
        vec_api::to_half(f32::from_bits(((-15 + 127) as u32 * (1 << 23)) | 0x7f_f000)),
        0x0400
    );
    // -0.0 preserves sign bit
    assert_eq!(vec_api::to_half(-0.0_f32), 0x8000);
    // Overflow to +/- Inf
    assert_eq!(vec_api::to_half(65520.0_f32), 0x7c00);
    assert_eq!(vec_api::to_half(-65520.0_f32), 0xfc00);
    assert_eq!(vec_api::to_half(65519.99_f32), 0x7bff);
    // NaNs stay NaN with sign preserved
    for nan_bits in [0x7fc0_0000_u32, 0x7f80_0001, 0xffc0_0000, 0xff80_0001] {
        let got = vec_api::to_half(f32::from_bits(nan_bits));
        assert_eq!(got & 0x8000, ((nan_bits >> 16) as u16) & 0x8000);
        assert_eq!(got & 0x7c00, 0x7c00);
        assert_ne!(got & 0x03ff, 0);
        assert!(vec_api::from_half(got).is_nan());
    }
}

#[test]
#[ignore]
pub fn vector_to_half_exhaustive_u32() {
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16) as u64;
    let total = u64::from(u32::MAX) + 1;
    let chunk = total.div_ceil(threads);
    std::thread::scope(|scope| {
        for t in 0..threads {
            let start = t * chunk;
            let end = ((t + 1) * chunk).min(total);
            scope.spawn(move || {
                for raw in start..end {
                    let bits = raw as u32;
                    let got = vec_api::to_half(f32::from_bits(bits));
                    match ref_to_half(bits) {
                        Ok(expected) => assert_eq!(
                            got, expected,
                            "f32 bits={bits:#010x}: got={got:#06x} expected={expected:#06x}"
                        ),
                        Err(sign) => {
                            assert_eq!(got & 0x8000, sign, "NaN sign mismatch for {bits:#010x}");
                            assert_eq!(got & 0x7c00, 0x7c00, "NaN exp mismatch for {bits:#010x}");
                            assert_ne!(got & 0x03ff, 0, "NaN payload zero for {bits:#010x}");
                        }
                    }
                }
            });
        }
    });
}

#[test]
fn vector_dot_f16_f32_parity_dims_0_to_80() {
    let runner = PropRunner::with_cases(250);
    runner.run("dot_f16_f32_dims_0_to_80", |rng, case| {
        // Cover every dimension 0..=80 systematically across cases.
        let dims = if case <= 80 {
            case
        } else {
            rng.gen_range_usize(0, 81)
        };
        let row: Vec<u16> = (0..dims)
            .map(|_| {
                let v = gen_f32_interesting(rng);
                if v.is_finite() {
                    vec_api::to_half(v)
                } else {
                    vec_api::to_half(0.25)
                }
            })
            .collect();
        let query: Vec<f32> = (0..dims)
            .map(|_| {
                loop {
                    let v = gen_f32_interesting(rng);
                    if v.is_finite() && v.abs() < 1e4 {
                        break v;
                    }
                }
            })
            .collect();
        // Also ensure finite half values for bounded dot check.
        let safe_row: Vec<u16> = row
            .into_iter()
            .map(|b| {
                if vec_api::from_half(b).is_finite() {
                    b
                } else {
                    0x3c00
                }
            })
            .collect();

        let simd = vec_api::dot_f16_f32(&safe_row, &query);
        let scalar = vec_api::dot_f16_f32_scalar(&safe_row, &query);
        let f64_ref: f64 = safe_row
            .iter()
            .zip(&query)
            .map(|(&b, &q)| f64::from(vec_api::from_half(b)) * f64::from(q))
            .sum();

        assert!(simd.is_finite(), "dims={dims} simd={simd}");
        let tol = 1e-3_f64.max(f64_ref.abs() * 1e-4);
        assert!(
            (f64::from(simd) - f64::from(scalar)).abs() <= tol
                && (f64::from(simd) - f64_ref).abs() <= tol,
            "dims={dims} simd={simd} scalar={scalar} f64_ref={f64_ref}"
        );

        // Also test Matrix::scores across unaligned row starts for this dimension.
        if dims > 0 {
            let mut m = Matrix::new(dims);
            let f32_row: Vec<f32> = safe_row.iter().map(|&b| vec_api::from_half(b)).collect();
            let packed = pack(&f32_row);
            for r in 0..3 {
                assert!(m.push(r, &packed));
            }
            let scores: Vec<f32> = m.scores(&query).collect();
            assert_eq!(scores.len(), 3);
            for s in scores {
                assert!((s - simd).abs() <= 1e-6);
            }
        }
    });
}

#[test]
fn vector_adaptive_floor_invariants() {
    let runner = PropRunner::with_cases(300);
    runner.run("adaptive_floor_properties", |rng, _case| {
        let len = rng.gen_range_usize(0, 48);
        let mut finite_scores: Vec<f32> = (0..len)
            .map(|_| {
                let raw = (rng.next_u32() as f64 / f64::from(u32::MAX)) * 2.0 - 1.0;
                raw as f32
            })
            .collect();
        let min_cosine = ((rng.next_u32() as f64 / f64::from(u32::MAX)) * 1.8 - 0.9) as f32;
        let z_threshold = ((rng.next_u32() as f64 / f64::from(u32::MAX)) * 6.0) - 2.0;

        let base = adaptive_floor(&finite_scores, min_cosine, z_threshold);
        assert!(!base.is_nan() && base.is_finite(), "base={base}");
        assert!(
            base >= f64::from(min_cosine),
            "base={base} < min={min_cosine}"
        );

        // Permutation invariance over finite elements.
        let mut permuted = finite_scores.clone();
        rng.shuffle(&mut permuted);
        let p_floor = adaptive_floor(&permuted, min_cosine, z_threshold);
        assert!(
            (base - p_floor).abs() <= 1e-12,
            "permutation drift: base={base} p_floor={p_floor}"
        );

        // NaN / +Inf / -Inf invariance (exact bit equality).
        let mut with_nonfinite = finite_scores.clone();
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -f32::NAN] {
            let idx = rng.usize_below(with_nonfinite.len() + 1);
            with_nonfinite.insert(idx, bad);
        }
        let nf_floor = adaptive_floor(&with_nonfinite, min_cosine, z_threshold);
        assert_eq!(base.to_bits(), nf_floor.to_bits());

        // < 8 finite samples always return exact min_cosine.
        if finite_scores.len() >= 7 {
            finite_scores.truncate(7);
            assert_eq!(
                adaptive_floor(&finite_scores, min_cosine, z_threshold).to_bits(),
                f64::from(min_cosine).to_bits()
            );
        }
    });
}

// ============================================================================
// 3. Prefix & Path Algebra + Terms::parse + Pinyin Consistency Proofs
// ============================================================================

#[test]
fn prefix_end_surrogate_gap_and_unicode_theorem() {
    use crate::name_fast::{literal_prefix_safe_test, prefix_end_test};

    assert!(literal_prefix_safe_test("abc"));
    assert!(literal_prefix_safe_test("方案目录"));
    assert!(!literal_prefix_safe_test("κόσμος"));
    assert!(!literal_prefix_safe_test("αβγ"));
    assert!(literal_prefix_safe_test("αβ"));

    // Exhaustive checks around surrogate gap (U+D7FF -> U+E000), char::MAX, and empty string.
    assert_eq!(prefix_end_test(""), None);
    assert_eq!(prefix_end_test("\u{10FFFF}"), None);
    assert_eq!(prefix_end_test("\u{10FFFF}\u{10FFFF}"), None);
    assert_eq!(prefix_end_test("\u{D7FF}"), Some("\u{E000}".to_owned()));
    assert_eq!(prefix_end_test("a\u{D7FF}"), Some("a\u{E000}".to_owned()));
    assert_eq!(prefix_end_test("a\u{10FFFF}"), Some("b".to_owned()));
    assert_eq!(
        prefix_end_test("\u{D7FF}\u{10FFFF}"),
        Some("\u{E000}".to_owned())
    );

    let runner = PropRunner::with_cases(500);
    runner.run("prefix_end_unicode_theorem", |rng, _case| {
        let q = gen_unicode_string(rng, 8);
        let upper = prefix_end_test(&q);
        assert_eq!(upper.is_none(), q.chars().all(|c| c == char::MAX));

        if let Some(upper) = upper {
            // Test arbitrary strings plus constructed prefix/boundary/successor strings.
            let mut candidates = vec![
                q.clone(),
                format!("{q}a"),
                format!("{q}\u{10FFFF}"),
                format!("{q}\0"),
                upper.clone(),
                format!("{upper}a"),
            ];
            for _ in 0..8 {
                candidates.push(gen_unicode_string(rng, 12));
                if !q.is_empty() {
                    let mut chars: Vec<char> = q.chars().collect();
                    let idx = rng.usize_below(chars.len());
                    chars[idx] = formal_support::gen_unicode_char(rng, false);
                    candidates.push(chars.into_iter().collect());
                }
            }
            for s in candidates {
                let starts = s.starts_with(&q);
                let in_interval = q.as_str() <= s.as_str() && s.as_str() < upper.as_str();
                assert_eq!(
                    starts, in_interval,
                    "q={q:?} upper={upper:?} s={s:?}: starts={starts} in_interval={in_interval}"
                );
            }
        }
    });
}

#[test]
fn child_prefix_bounds_no_sibling_leak_theorem() {
    // Exhaustively check every ASCII byte and non-ASCII char after a parent base.
    let roots: &[&str] = if cfg!(windows) {
        &[
            r"C:\",
            r"C:\a",
            r"C:\a\",
            r"C:\scope\dir",
            r"C:\scope\dir\",
            r"C:\中文目录",
            "/",
            "/a",
            "/scope/dir",
        ]
    } else {
        &["/", "/a", "/a/", "/scope/dir", "/scope/dir/", "/中文目录"]
    };
    for &root in roots {
        let bounds = child_prefix_bounds(root);
        let base = root.trim_end_matches(['/', '\\']);
        let in_bounds = |cand: &str| {
            bounds
                .iter()
                .any(|(lo, hi)| cand >= lo.as_str() && cand < hi.as_str())
        };

        // Direct and nested children always match.
        for child in ["x", "0", "-", " ", "方案.pdf", "sub/deep.txt"] {
            let full = format!("{base}/{child}");
            assert!(in_bounds(&full), "missing child {full:?} under {root:?}");
            #[cfg(windows)]
            {
                let full_win = format!("{base}\\{}", child.replace('/', "\\"));
                assert!(
                    in_bounds(&full_win),
                    "missing windows child {full_win:?} under {root:?}"
                );
            }
        }

        // Non-root base itself is excluded.
        if !base.is_empty() {
            assert!(
                !in_bounds(base),
                "base {base:?} leaked into own child bounds"
            );
        }

        // No sibling sharing prefix `base` + non-separator char can ever match.
        for b in 0_u8..=127 {
            let ch = b as char;
            if ch != '/' && (!cfg!(windows) || ch != '\\') {
                let sibling = format!("{base}{ch}rest");
                assert!(
                    !in_bounds(&sibling),
                    "sibling {sibling:?} (byte {b}) leaked for root={root:?}"
                );
            }
        }
        for ch in ['中', '🦀', '\u{0080}', '\u{10FFFF}'] {
            let sibling = format!("{base}{ch}rest");
            assert!(
                !in_bounds(&sibling),
                "unicode sibling {sibling:?} leaked for root={root:?}"
            );
        }
    }

    let runner = PropRunner::with_cases(300);
    runner.run("child_prefix_bounds_randomized", |rng, _case| {
        let root_path = gen_posix_path(rng, "/scope", 4);
        let root_str = root_path.to_str().unwrap();
        let base = root_str.trim_end_matches(['/', '\\']);
        let bounds = child_prefix_bounds(root_str);
        let in_bounds = |s: &str| {
            bounds
                .iter()
                .any(|(lo, hi)| s >= lo.as_str() && s < hi.as_str())
        };

        let child_seg = gen_path_segment(rng);
        let child = format!("{base}/{child_seg}");
        assert!(in_bounds(&child));

        let sib_suffix = gen_path_segment(rng);
        let sib = format!("{base}-{sib_suffix}");
        assert!(!in_bounds(&sib));
        let sib_zero = format!("{base}0{sib_suffix}");
        assert!(!in_bounds(&sib_zero));
    });
}

#[test]
fn terms_parse_fuzz_permutation_conflict_bare_ext_and_semantic_gate() {
    let runner = PropRunner::with_cases(500);
    runner.run("terms_parse_never_panics_and_gating", |rng, _case| {
        let raw = gen_unicode_with_nul(rng, 48);
        let q = norm(raw.trim());
        let parsed = Terms::parse(&q);
        if let Some(t) = &parsed {
            // Semantic gate invariants
            let expected_sem = t.suffix.is_none()
                && t.kind.is_none()
                && t.paths.is_empty()
                && !query_api::is_quoted(t);
            assert_eq!(t.permits_semantic(), expected_sem);
            if t.is_empty() {
                assert!(
                    t.words.is_empty()
                        && t.suffix.is_none()
                        && t.kind.is_none()
                        && t.paths.is_empty()
                );
            }
            // Deduplicated words invariant
            let unique: HashSet<&String> = t.words.iter().collect();
            assert_eq!(unique.len(), t.words.len());
        } else {
            // Single unquoted non-filter token
            assert!(
                !q.chars()
                    .any(|c| c.is_whitespace() || matches!(c, '"' | '“' | '”'))
            );
            assert!(query_api::explicit_extension_test(&q).is_none());
            assert!(query_api::parse_kind(&q).is_none());
            assert!(query_api::path_prefix_test(&q).is_none());
            assert!(legacy(&q).is_none());
        }
    });

    // Permutation, conflict, and bare-extension invariants
    runner.run("terms_parse_permutation_and_conflicts", |rng, _case| {
        const KINDS: [&str; 8] = [
            "kind:doc",
            "kind:image",
            "kind:video",
            "kind:audio",
            "kind:code",
            "kind:archive",
            "kind:folder",
            "kind:app",
        ];
        const EXTS: [&str; 6] = [".pdf", ".md", "ext:rs", ".png", "ext:json", ".zip"];
        const BARE_EXTS: [&str; 6] = ["pdf", "json", "png", "mp4", "zip", "docx"];

        let sanitize_word = |raw: String, fallback: &str| {
            let n = norm(&raw.replace([' ', '"', '\'', '\\', '/', ':', '.', '~', '\t'], "x"));
            if n.is_empty()
                || query_api::common_extension_test(&n)
                || query_api::explicit_extension_test(&n).is_some()
                || query_api::parse_kind(&n).is_some()
                || query_api::path_prefix_test(&n).is_some()
                || legacy(&n).is_some()
            {
                fallback.to_owned()
            } else {
                n
            }
        };
        let w1 = sanitize_word(gen_ascii_string(rng, 8), "alpha");
        let w2 = sanitize_word(gen_ascii_string(rng, 8), "beta");

        let k1 = *rng.choose(&KINDS);
        let e1 = *rng.choose(&EXTS);
        let p1 = "/scope/sub/";
        let mut tokens = vec![
            w1.clone(),
            w2.clone(),
            k1.to_owned(),
            e1.to_owned(),
            p1.to_owned(),
        ];
        let baseline = Terms::parse(&tokens.join(" ")).unwrap();
        assert!(!baseline.conflicting);
        assert!(!baseline.permits_semantic());

        rng.shuffle(&mut tokens);
        let permuted = Terms::parse(&tokens.join(" ")).unwrap();
        assert_eq!(permuted.kind, baseline.kind);
        assert_eq!(permuted.suffix, baseline.suffix);
        assert_eq!(permuted.conflicting, baseline.conflicting);
        assert_eq!(
            permuted.words.iter().collect::<BTreeSet<_>>(),
            baseline.words.iter().collect::<BTreeSet<_>>()
        );
        assert_eq!(
            permuted.paths.iter().collect::<BTreeSet<_>>(),
            baseline.paths.iter().collect::<BTreeSet<_>>()
        );

        // Distinct kind conflict
        let mut k2 = *rng.choose(&KINDS);
        if k2 == k1 {
            k2 = if k1 == "kind:doc" {
                "kind:app"
            } else {
                "kind:doc"
            };
        }
        let k_conflict = Terms::parse(&format!("{w1} {k1} {k2}")).unwrap();
        assert!(k_conflict.conflicting);
        let k_same = Terms::parse(&format!("{w1} {k1} {k1}")).unwrap();
        assert!(!k_same.conflicting);

        // Distinct suffix conflict
        let e2 = if e1.ends_with("pdf") { ".md" } else { ".pdf" };
        let e_conflict = Terms::parse(&format!("{w1} {e1} {e2}")).unwrap();
        assert!(e_conflict.conflicting);
        let e_same = Terms::parse(&format!("{w1} {e1} {e1}")).unwrap();
        assert!(!e_same.conflicting);

        // Bare common extension alone vs alongside search word (INV-19)
        let bare = *rng.choose(&BARE_EXTS);
        assert!(Terms::parse(bare).is_none());
        let with_word = Terms::parse(&format!("{w1} {bare}")).unwrap();
        assert_eq!(
            with_word.suffix.as_deref(),
            Some(format!(".{bare}").as_str())
        );
        assert_eq!(with_word.words, vec![w1]);

        let bare_with_kind = Terms::parse(&format!("{bare} {k1}")).unwrap();
        assert!(bare_with_kind.suffix.is_none());
        assert_eq!(bare_with_kind.words, vec![bare]);
        assert!(bare_with_kind.kind.is_some());

        let expected_path = if cfg!(windows) { r"\scope\sub\" } else { p1 };
        let bare_with_path = Terms::parse(&format!("{bare} {p1}")).unwrap();
        assert!(bare_with_path.suffix.is_none());
        assert_eq!(bare_with_path.words, vec![bare]);
        assert_eq!(bare_with_path.paths, vec![expected_path]);

        // Quoted filter syntax stays literal search words (INV-18)
        let quoted_all = Terms::parse(&format!("\"{p1}\" \"{k1}\" \"{e1}\" \"{bare}\"")).unwrap();
        assert!(quoted_all.paths.is_empty());
        assert!(quoted_all.kind.is_none());
        assert!(quoted_all.suffix.is_none());
        assert_eq!(quoted_all.words.len(), 4);
    });
}

#[test]
fn pinyin_readings_algebraic_consistency() {
    let readings = readings_for_test();
    assert!(!readings.is_empty());

    let mut seen_phrases = HashSet::new();
    for &(phrase, syllables, full, old_full, initials, old_initials) in &readings {
        assert!(!phrase.is_empty());
        assert!(seen_phrases.insert(phrase), "duplicate phrase {phrase}");
        assert_eq!(phrase.chars().count(), 2, "phrase={phrase}");
        assert!(syllables.is_ascii() && full.is_ascii() && old_full.is_ascii());
        assert!(initials.is_ascii() && old_initials.is_ascii());
        assert_eq!(syllables, syllables.to_ascii_lowercase());
        assert_eq!(full, full.to_ascii_lowercase());
        assert_eq!(old_full, old_full.to_ascii_lowercase());
        assert_eq!(initials, initials.to_ascii_lowercase());
        assert_eq!(old_initials, old_initials.to_ascii_lowercase());

        // Syllables join without spaces == full
        assert_eq!(syllables.replace(' ', ""), full);
        // First letters of syllables == initials
        let computed_initials: String = syllables
            .split_whitespace()
            .map(|s| s.chars().next().unwrap())
            .collect();
        assert_eq!(computed_initials, initials);
        assert_eq!(initials.len(), 2);

        if full != old_full {
            let leg = legacy(full).expect("full with differing old_full must have legacy reading");
            assert!(!leg.initials);
            assert_eq!(leg.key, old_full);
            assert!(leg.phrases.contains(&phrase));
        }
        if initials != old_initials {
            let leg = legacy(initials)
                .expect("initials with differing old_initials must have legacy reading");
            assert!(leg.initials);
            assert_eq!(leg.key, old_initials);
            assert_eq!(leg.phrases, vec![phrase]);
        }

        #[cfg(target_os = "macos")]
        {
            let ctx = crate::pinyin::contextual_input(phrase);
            assert!(ctx.contains(syllables));
        }
    }

    // Non-ASCII and random unmatched ASCII never return a legacy reading.
    assert!(legacy("成都").is_none());
    let runner = PropRunner::with_cases(250);
    runner.run("pinyin_legacy_random", |rng, _case| {
        let s = gen_unicode_string(rng, 16);
        if !s.is_ascii() {
            assert!(legacy(&s).is_none());
        } else if let Some(leg) = legacy(&s) {
            assert!(!leg.phrases.is_empty());
            assert!(!leg.key.is_empty());
        }
    });
}

// ============================================================================
// 4. Scope & Privacy Monotonicity + Explicit-State BFS Model Check
// ============================================================================

#[test]
fn scope_and_privacy_monotonicity_adversarial_trees() {
    let home = crate::platform::home_env()
        .and_then(|v| v.into_string().ok())
        .unwrap_or_else(|| {
            if cfg!(windows) {
                r"C:\Users\example".to_owned()
            } else {
                "/Users/example".to_owned()
            }
        });
    let volume_root = if cfg!(windows) {
        Path::new(&home)
            .ancestors()
            .last()
            .unwrap_or_else(|| Path::new(&home))
            .to_path_buf()
    } else {
        PathBuf::from("/")
    };

    let base_root_scope = Scope {
        roots: vec![volume_root.clone()],
        ..Scope::default()
    };
    for seed in base_root_scope.default_seed_paths() {
        assert!(base_root_scope.allows(&seed));
        assert!(!base_root_scope.is_traversal_ancestor(&seed));
    }
    let disk_seed_candidates = crate::scope_paths::collect_default_seed_paths(|_| true, |_| false);

    let runner = PropRunner::with_cases(500);
    runner.run("scope_privacy_monotonicity", |rng, case| {
        let subtree = gen_posix_path(rng, &home, 2);
        let allowed_dir = gen_posix_path(rng, &home, 2);
        let curated_dir = PathBuf::from(&home).join(".codex").join("skills");
        let curated_anc = PathBuf::from(&home).join(".codex");

        let mut scope = Scope {
            roots: vec![volume_root.clone()],
            allow: if rng.gen_bool() {
                vec![subtree.clone(), allowed_dir.clone(), curated_dir.clone()]
            } else {
                Vec::new()
            },
            deny: Vec::new(),
            documents: rng.gen_bool(),
            content_roots: rng.gen_bool().then(|| vec![subtree.clone()]),
            ..Scope::default()
        };

        // Construct adversarial candidate paths.
        let mut paths = vec![
            subtree.join("notes.md"),
            allowed_dir.join("sub").join("draft.txt"),
            curated_anc.clone(),
            curated_dir.join("helper.md"),
            PathBuf::from(&home).join("Library"),
            PathBuf::from(&home)
                .join("Library")
                .join("Keychains")
                .join("login.keychain"),
            PathBuf::from(&home)
                .join("Library")
                .join("CloudStorage")
                .join("OneDrive")
                .join("doc.pdf"),
            PathBuf::from(&home)
                .join("Library")
                .join("Containers")
                .join("com.tencent.WeWorkMac")
                .join("Data")
                .join("Documents")
                .join("Profiles")
                .join("acct1")
                .join("Caches"),
            PathBuf::from(&home)
                .join("Library")
                .join("Containers")
                .join("com.tencent.WeWorkMac")
                .join("Data")
                .join("Documents")
                .join("Profiles")
                .join("acct1")
                .join("Caches")
                .join("Files")
                .join("spec.pdf"),
            PathBuf::from("/System"),
            PathBuf::from("/System/Applications/Preview.app"),
            PathBuf::from("/System/Library/CoreServices/Finder.app"),
            PathBuf::from("/Volumes/External/file.txt"),
        ];
        for seg in [
            ".ssh",
            ".env",
            ".env.local",
            ".git",
            ".aws",
            ".gnupg",
            ".kube",
            ".vault-token",
        ] {
            paths.push(subtree.join(seg).join("secret.txt"));
            paths.push(subtree.join(seg));
        }
        for cred in [
            "auth.json",
            "credentials.json",
            "id_rsa",
            "id_ed25519",
            "key.pem",
            "vault.kdbx",
        ] {
            paths.push(subtree.join(".config").join(cred));
            paths.push(PathBuf::from(&home).join("Library").join(cred));
        }
        for _ in 0..8 {
            paths.push(gen_posix_path(rng, &home, 4));
        }

        // 1. Hard sensitive dot segments and credential files are NEVER admitted,
        // even if placed directly into roots/allow/content_roots!
        assert!(hard_sensitive_dot_segment(".SSH"));
        assert!(hard_sensitive_dot_segment(".env.production"));
        assert!(!hard_sensitive_dot_segment("ssh"));
        let sensitive_candidates: Vec<PathBuf> = paths
            .iter()
            .filter(|p| {
                has_hard_sensitive_dot_segment(p)
                    || is_sensitive_credential_file(p)
                    || has_im_internal_segment(p)
            })
            .cloned()
            .collect();
        let mut forced_scope = scope.clone();
        forced_scope.roots.extend(sensitive_candidates.clone());
        forced_scope.allow.extend(sensitive_candidates.clone());
        if let Some(cr) = &mut forced_scope.content_roots {
            cr.extend(sensitive_candidates.clone());
        }
        for p in &sensitive_candidates {
            assert!(
                forced_scope.is_sensitive_excluded(p),
                "sensitive path escaped exclusion: {}",
                p.display()
            );
            assert!(
                !forced_scope.allows(p),
                "sensitive path admitted despite hard lock: {}",
                p.display()
            );
        }

        // 2. Deny monotonicity: adding any deny rule can only shrink allowed paths,
        // and any path equal to or below the denied rule is never allowed.
        let before: Vec<bool> = paths.iter().map(|p| scope.allows(p)).collect();
        let deny_target = rng.choose(&paths).clone();
        scope.deny.push(deny_target.clone());
        let after: Vec<bool> = paths.iter().map(|p| scope.allows(p)).collect();
        for ((p, &was), &now) in paths.iter().zip(&before).zip(&after) {
            if !was {
                assert!(
                    !now,
                    "deny made previously excluded path allowed: {}",
                    p.display()
                );
            }
            if p.starts_with(&deny_target) {
                assert!(
                    !now,
                    "denied descendant still allowed: {} under {}",
                    p.display(),
                    deny_target.display()
                );
            }
        }

        // 3. TraversalAncestor disjoint from Allowed/searchable entries.
        for p in &paths {
            if let Some(hm) = curated_harness_match(p)
                && hm == CuratedMatch::TraversalAncestor
            {
                assert!(has_dot_component(p));
                assert!(!has_hard_sensitive_dot_segment(p));
            }
            if let Some(am) = curated_app_match(p)
                && am == CuratedMatch::TraversalAncestor
            {
                assert!(!has_im_internal_segment(p));
            }
            let is_trav = scope.is_traversal_ancestor(p);
            let searchable = scope.allows(p) && !is_trav;
            assert!(!(is_trav && searchable));
        }
        if scope.allow.is_empty() {
            for seed in &disk_seed_candidates {
                if seed.starts_with(&deny_target) {
                    assert!(
                        !scope.allows(seed),
                        "denied seed remained allowed: {} under {}",
                        seed.display(),
                        deny_target.display()
                    );
                }
            }
            if case < 8 {
                for seed in scope.default_seed_paths() {
                    assert!(scope.allows(&seed));
                    assert!(!scope.is_traversal_ancestor(&seed));
                    assert!(!seed.starts_with(&deny_target));
                }
            }
        } else {
            assert!(scope.default_seed_paths().is_empty());
        }
    });

    // Explicit-state BFS model check over Scope deny/allow rule transitions.
    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct ScopeModel {
        allow_sub: bool,
        deny_root: bool,
        deny_sub: bool,
        explicit_allow_child: bool,
    }
    #[derive(Clone, Debug)]
    enum ScopeAct {
        ToggleAllowSub,
        AddDenyRoot,
        AddDenySub,
        AddExplicitChild,
    }
    let root = PathBuf::from("/tmp/bfs_root");
    let sub = root.join("sub");
    let child = sub.join("secret.txt");
    let eval = |m: &ScopeModel| {
        let mut s = Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        };
        if m.allow_sub {
            s.allow.push(sub.clone());
        }
        if m.explicit_allow_child {
            s.allow.push(child.clone());
        }
        if m.deny_root {
            s.deny.push(root.clone());
        }
        if m.deny_sub {
            s.deny.push(sub.clone());
        }
        s
    };
    let stats = bfs_check(
        &[ScopeModel {
            allow_sub: false,
            deny_root: false,
            deny_sub: false,
            explicit_allow_child: false,
        }],
        64,
        6,
        |m| {
            vec![
                (
                    ScopeAct::ToggleAllowSub,
                    ScopeModel {
                        allow_sub: !m.allow_sub,
                        ..*m
                    },
                ),
                (
                    ScopeAct::AddDenyRoot,
                    ScopeModel {
                        deny_root: true,
                        ..*m
                    },
                ),
                (
                    ScopeAct::AddDenySub,
                    ScopeModel {
                        deny_sub: true,
                        ..*m
                    },
                ),
                (
                    ScopeAct::AddExplicitChild,
                    ScopeModel {
                        explicit_allow_child: true,
                        ..*m
                    },
                ),
            ]
        },
        |m| {
            let s = eval(m);
            if (m.deny_root || m.deny_sub) && s.allows(&child) {
                return Err("deny failed to dominate allow".to_owned());
            }
            if !s.allows(&sub.join(".ssh").join("id_rsa")) {
                Ok(())
            } else {
                Err("sensitive file escaped".to_owned())
            }
        },
        |prev, act, next| {
            if matches!(act, ScopeAct::AddDenyRoot | ScopeAct::AddDenySub)
                && !eval(prev).allows(&child)
                && eval(next).allows(&child)
            {
                return Err("adding deny widened scope".to_owned());
            }
            Ok(())
        },
    );
    assert_eq!(stats.states_explored, 16);
}

// ============================================================================
// 5. NameIndex Clean Reference Oracle (~60 lines) vs NameIndex::search
// ============================================================================

fn oracle_matches_path_prefix(parent_folded: &str, name: &str, prefix: &str) -> bool {
    let full = format!("{parent_folded}{name}");
    #[cfg(windows)]
    let eq = |a: &[u8], b: &[u8]| {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(&x, &y)| x == y || (matches!(x, b'/' | b'\\') && matches!(y, b'/' | b'\\')))
    };
    #[cfg(not(windows))]
    let eq = |a: &[u8], b: &[u8]| a == b;
    if full.len() < prefix.len() || !full.is_char_boundary(prefix.len()) {
        return false;
    }
    if !eq(&full.as_bytes()[..prefix.len()], prefix.as_bytes()) {
        return false;
    }
    let tail = &full[prefix.len()..];
    tail.is_empty() || prefix.ends_with(['/', '\\']) || tail.starts_with(['/', '\\'])
}

/// Clean reference specification matching `NameIndex` semantics:
/// tier 0..=4, `rank_prefix`, `fold_sigma`, `kind:`, `.ext`, path prefixes,
/// `.app` priority, noise/backup deprioritization, `mtime`, and tie-breakers.
fn oracle_name_search(
    index: &crate::name_fast::SoaNameIndex,
    query: &str,
    terms: Option<&Terms>,
    limit: usize,
) -> Vec<Hit> {
    use crate::name_fast::{
        DIRECTORY, HAS_EXTRA, INSTALLED_APP, PLACEHOLDER, PROVIDER, contains_path, fold_sigma,
        rank_prefix, slash_path_leaf_tier,
    };

    if terms.is_some_and(|t| t.conflicting || t.is_empty()) || index.flags.is_empty() || limit == 0
    {
        return Vec::new();
    }
    let words: Vec<&str> = terms.map_or_else(
        || vec![query],
        |t| t.words.iter().map(String::as_str).collect(),
    );
    let mut ranked = Vec::new();
    for id in 0..index.flags.len() {
        let (flags, kind, name) = (index.flags[id], index.kinds[id], index.names.get(id));
        let pid = index.parent_ids[id] as usize;
        let p_folded = index.parent_folded_str(pid);
        if let Some(t) = terms
            && (t.kind.is_some_and(|k| k != kind)
                || t.suffix.as_ref().is_some_and(|s| {
                    flags & DIRECTORY != 0 || name.len() <= s.len() || !name.ends_with(s)
                })
                || !t
                    .paths
                    .iter()
                    .all(|p| oracle_matches_path_prefix(p_folded, name, p)))
        {
            continue;
        }
        let (disp_extra, full, initials) = index.extras(id);
        let mut score_opt = Some((0_u8, if words.is_empty() { 0_u8 } else { u8::MAX }, 0_u16));
        for &w in &words {
            let fts_sigma = (terms.is_none() && w.contains(['σ', 'ς']) && w.chars().count() >= 3)
                .then(|| fold_sigma(w));
            let pair = if name == w
                || (flags & INSTALLED_APP != 0 && name.strip_suffix(".app") == Some(w))
            {
                Some((0, 0))
            } else if name.starts_with(w) {
                Some((1, 1))
            } else if name.contains(w) {
                Some((2, 2))
            } else if flags & HAS_EXTRA != 0
                && (full.contains(w)
                    || initials.contains(w)
                    || pinyin::legacy(w).is_some_and(|leg| {
                        (if leg.initials { initials } else { full }).contains(&leg.key)
                            && leg.phrases.iter().all(|ph| name.contains(ph))
                    }))
            {
                Some((3, 3))
            } else if fts_sigma.as_deref().is_some_and(|fw| {
                fold_sigma(name).contains(fw)
                    || (flags & HAS_EXTRA != 0
                        && (fold_sigma(full).contains(fw) || fold_sigma(initials).contains(fw)))
            }) {
                Some((4, 4))
            } else if let Some(pair) = slash_path_leaf_tier(p_folded, name, w) {
                Some(pair)
            } else if fts_sigma
                .as_deref()
                .is_some_and(|fw| contains_path(&fold_sigma(p_folded), &fold_sigma(name), fw))
                || contains_path(p_folded, name, w)
            {
                Some((4, 4))
            } else {
                None
            };
            match (score_opt, pair) {
                (Some((worst, best, sum)), Some((t, lt))) => {
                    score_opt = Some((worst.max(t), best.min(lt), sum + u16::from(t)));
                }
                _ => {
                    score_opt = None;
                    break;
                }
            }
        }
        let Some((worst, best, sum)) = score_opt else {
            continue;
        };
        let display = if disp_extra.is_empty() {
            name
        } else {
            disp_extra
        };
        let rp = rank_prefix(worst, best, sum, flags, index.mtime[id], kind);
        let parent_raw = index.parent_paths.get(pid);
        let full_path = format!("{parent_raw}{display}");
        ranked.push((
            (
                rp.0,
                rp.1,
                rp.2,
                rp.3,
                rp.4,
                rp.5,
                rp.6,
                rp.7,
                display.chars().count(),
            ),
            full_path,
            id,
            display,
            flags,
        ));
    }
    ranked.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    ranked.truncate(limit);
    ranked
        .into_iter()
        .map(|(score, path, _id, display, flags)| Hit {
            path,
            name: display.to_owned(),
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
            matched_by: if score.0 {
                "path"
            } else if score.1 == 3 || score.2 == 3 {
                "pinyin"
            } else {
                "name"
            }
            .to_owned(),
            snippet: None,
            document_stamp: None,
            pdf_page: None,
            score: None,
            mtime: None,
            size_bytes: None,
        })
        .collect()
}

#[test]
fn name_index_matches_reference_oracle_across_300_randomized_catalogs() {
    use crate::name_fast::{MAX_INDEX_BYTES, SoaNameIndex};

    let home = crate::absolute(Path::new(
        &crate::platform::home_env().unwrap_or_else(|| "/Users/example".into()),
    ))
    .unwrap();
    let home_str = home
        .to_str()
        .unwrap()
        .trim_end_matches(['/', '\\'])
        .to_owned();

    let runner = PropRunner::with_cases(320);
    let tmp = TempDirGuard::new("name-oracle");
    let db = tmp.0.join("catalog.sqlite");
    let (mut writer, _) = open_write(&db, false).unwrap();
    writer
        .execute_batch("PRAGMA synchronous = OFF; PRAGMA temp_store = MEMORY;")
        .unwrap();
    let reader = crate::open_read(&db).unwrap();

    let parent_pool = [
        format!("{home_str}/Projects/"),
        format!("{home_str}/Projects/App-Core/"),
        format!("{home_str}/backups/"),
        format!("{home_str}/node_modules/pkg/"),
        format!("{home_str}/.orca/bots/"),
        format!("{home_str}/Desktop/"),
        format!("{home_str}/Desktop-adjacent/"),
        "/Applications/".to_owned(),
        "/System/Applications/".to_owned(),
        format!("{home_str}/Applications/"),
        "/scope/".to_owned(),
        "/scope/方案目录/".to_owned(),
        "/scope/κόσμος-dir/".to_owned(),
    ];
    let name_pool = [
        "alpha",
        "alpha.pdf",
        "alpha_beta.md",
        "Alpha.app",
        "Blender.app",
        "blender",
        "draft.txt",
        "draft brief.pdf",
        "draft brief.png",
        "draft.app",
        "clip.mov",
        "music.wav",
        "main.rs",
        "backup.tar.gz",
        "κόσμος",
        "κόσμοσ",
        "κοσμος",
        "临床方案.pdf",
        "01试点方案",
        "成都报告.md",
        "厦门指南.txt",
        "银行账单.csv",
        "ﬁle_report.md",
        "foo\u{2024}pdf",
        "MyApp\u{2024}app",
        "pdf_notes.txt",
        "readme",
    ];
    let volume_root = if cfg!(windows) {
        home.ancestors()
            .last()
            .unwrap_or(home.as_path())
            .to_path_buf()
    } else {
        PathBuf::from("/")
    };
    let scope_with_cr = serde_json::to_string(&Scope {
        roots: vec![volume_root.clone()],
        documents: true,
        content_roots: Some(vec![home.join(".orca").join("bots")]),
        ..Scope::default()
    })
    .unwrap();
    let scope_without_cr = serde_json::to_string(&Scope {
        roots: vec![volume_root],
        documents: true,
        content_roots: None,
        ..Scope::default()
    })
    .unwrap();
    let fixed_queries: Vec<(String, Option<Terms>)> = [
        "alpha",
        "blender",
        "draft",
        "~/desktop/ draft",
        "~/desktop/ kind:doc",
        "kind:app",
        "kind:folder",
        "kind:image",
        "kind:code",
        "kind:doc kind:app",
        ".pdf",
        "draft .pdf",
        "pdf kind:doc",
        "pdf /scope/",
        "chengdu",
        "xiamen",
        "sm",
        "yh",
        "κόσμος",
        "κόσμοσ",
        "ΚΌΣΜΟΣ",
        "方案",
        "projects/alpha",
        "/scope/",
        "\"/scope/\"",
        "\"alpha\"",
    ]
    .into_iter()
    .map(|raw| {
        let q = norm(raw.trim());
        let terms = Terms::parse(&q);
        (q, terms)
    })
    .collect();

    runner.run("name_index_reference_oracle", |rng, case| {
        let scope_json = if rng.gen_bool() {
            &scope_with_cr
        } else {
            &scope_without_cr
        };
        let tx = writer.transaction().unwrap();
        // External-content FTS5 (`name_fts`) must run `'delete-all'` before
        // deleting `item` so no stale FTS postings or aux state survive across runs.
        tx.execute_batch(
            "INSERT INTO name_fts(name_fts) VALUES('delete-all');
             DELETE FROM item;
             DELETE FROM info WHERE key NOT IN ('name_generation','doc_generation','vec_generation','img_generation');",
        )
        .unwrap();
        tx.execute(
            "INSERT OR REPLACE INTO info(key,value) VALUES('scope', ?1)",
            [scope_json],
        )
        .unwrap();

        let num_items = rng.gen_range_usize(1, 36);
        let mut used_paths = HashSet::new();
        let mut sample_names = Vec::new();
        for row_idx in 0..num_items {
            let parent = rng.choose(&parent_pool);
            let base = if rng.gen_chance(4, 5) {
                (*rng.choose(&name_pool)).to_owned()
            } else {
                let mut s = gen_unicode_string(rng, 10)
                    .replace(['/', '\\', '\0'], "_")
                    .trim()
                    .to_owned();
                if s.is_empty() {
                    s = format!("item_{row_idx}");
                }
                s
            };
            let display = if rng.gen_chance(1, 3) {
                format!("{base}_{row_idx}")
            } else {
                base
            };
            let full_path = format!("{parent}{display}");
            if !used_paths.insert(full_path.clone()) {
                continue;
            }
            let kind = if display.ends_with(".app")
                || display.ends_with("\u{2024}app")
                || (!display.contains('.') && rng.gen_bool())
            {
                "directory"
            } else {
                "file"
            };
            let avail = *rng.choose(&["local", "local", "provider_metadata_only", "placeholder"]);
            let name_norm = norm(&display);
            let (full_py, init_py) = if display.contains("成都") {
                ("chengdoubaogao", "cdbg")
            } else if display.contains("厦门") {
                ("shamenzhinan", "smzn")
            } else if display.contains("银行") {
                ("yinxingzhangdan", "yxzd")
            } else if display.contains("方案") {
                ("linchuangfangan", "lcfa")
            } else if rng.gen_chance(1, 5) {
                ("custompinyin", "cpy")
            } else {
                ("", "")
            };
            let mtime = match rng.usize_below(5) {
                0 => 0_i64,
                1 => i64::from(u32::MAX),
                2 => -5_i64,
                _ => (rng.next_u32() % 1_000_000) as i64,
            };
            tx.prepare_cached("INSERT INTO item VALUES(NULL,?1,?2,?3,?4,?5,?6,?7,?8,?9)")
                .unwrap()
                .execute(params![
                    full_path,
                    display,
                    kind,
                    avail,
                    name_norm,
                    full_py,
                    init_py,
                    norm(&full_path),
                    mtime
                ])
                .unwrap();
            sample_names.push(display);
        }
        tx.execute_batch(
            "INSERT INTO name_fts(rowid,name,full,initials,searchable_path)
             SELECT id,name,full,initials,searchable_path FROM item;",
        )
        .unwrap();
        tx.commit().unwrap();

        let (_gen, index) = SoaNameIndex::load(&db, &AtomicBool::new(false), MAX_INDEX_BYTES)
            .unwrap()
            .expect("catalog should load within budget");

        let dynamic_entry: Option<(String, Option<Terms>)> =
            sample_names.first().and_then(|first| {
                let prefix: String = first.chars().take(3).collect();
                let dq = norm(&prefix);
                (!dq.is_empty() && !dq.contains('\0')).then(|| {
                    let terms = Terms::parse(&dq);
                    (dq, terms)
                })
            });

        let limits = [1_usize, 3, 10, 50];
        for (q, terms) in fixed_queries
            .iter()
            .map(|(q, t)| (q.as_str(), t.as_ref()))
            .chain(
                dynamic_entry
                    .as_ref()
                    .map(|(q, t)| (q.as_str(), t.as_ref())),
            )
        {
            if q.is_empty() || q.contains('\0') {
                continue;
            }
            let limit = *rng.choose(&limits);
            let actual = index.search(q, terms, limit);
            let expected = oracle_name_search(&index, q, terms, limit);
            fn shape(hits: &[Hit]) -> Vec<(&str, &str, &str, &str, &str)> {
                hits.iter()
                    .map(|h| {
                        (
                            h.path.as_str(),
                            h.name.as_str(),
                            h.kind.as_str(),
                            h.availability.as_str(),
                            h.matched_by.as_str(),
                        )
                    })
                    .collect()
            }
            assert_eq!(
                shape(&actual),
                shape(&expected),
                "case={case} LUMEN_PROP_SEED=0x{:016x} ({}) q={q:?} limit={limit}",
                prop_seed(),
                prop_seed()
            );
            if let Some(t) = terms
                && !t.conflicting
                && !t.is_empty()
            {
                let sql_hits = query_api::find_names_test(&reader, t, 100, cfg!(windows)).unwrap();
                let oracle_full = oracle_name_search(&index, q, Some(t), 100);
                let mut sql_set = shape(&sql_hits);
                let mut oracle_set = shape(&oracle_full);
                sql_set.sort_unstable();
                oracle_set.sort_unstable();
                assert_eq!(
                    sql_set,
                    oracle_set,
                    "SQL vs oracle set mismatch case={case} LUMEN_PROP_SEED=0x{:016x} q={q:?}",
                    prop_seed()
                );
            }
        }
    });
    drop(reader);
    drop(writer);
    let _ = prop_cases(200);
}

#[test]
fn formal_support_shrinkers_and_run_with_shrink_stay_valid() {
    let runner = PropRunner::with_cases(200);
    runner.run_with_shrink(
        "shrink_utf8_and_slices_valid",
        |rng| {
            let s = gen_unicode_string(rng, 16);
            let p = gen_posix_path(rng, "/tmp", 4);
            let xs = gen_bytes(rng, 12);
            (s, p, xs)
        },
        |(s, p, xs)| {
            let mut out = Vec::new();
            for ss in shrink_string(s) {
                out.push((ss, p.clone(), xs.clone()));
            }
            for sp in shrink_path(p) {
                out.push((s.clone(), sp, xs.clone()));
            }
            for sxs in shrink_slice(xs, |&b| {
                shrink_u64(u64::from(b))
                    .into_iter()
                    .map(|v| v as u8)
                    .collect()
            }) {
                out.push((s.clone(), p.clone(), sxs));
            }
            out
        },
        |(s, p, xs)| {
            assert!(std::str::from_utf8(s.as_bytes()).is_ok());
            assert!(p.has_root());
            assert_eq!(shrink_usize(xs.len()).is_empty(), xs.is_empty());
            Ok(())
        },
    );
}
