#![allow(dead_code)]

use std::{
    collections::{HashMap, VecDeque},
    fmt::Debug,
    hash::Hash,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
};

const DEFAULT_PROP_SEED: u64 = 0x4C55_4D45_4E50_524F;
const DEFAULT_PROP_CASES: usize = 256;

/// Deterministic SplitMix64 + Xorshift64* PRNG with zero external dependencies.
#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        // Ensure non-zero internal state for xorshift while preserving seed=0 determinism.
        let mut s = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        s = (s ^ (s >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        s = (s ^ (s >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        s ^= s >> 31;
        Self {
            state: if s == 0 { 0xA076_1D64_78BD_642F } else { s },
        }
    }

    /// SplitMix64 step mixed with Xorshift64* output whitening.
    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        let z = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let m = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        m ^ (m >> 27)
    }

    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    #[inline]
    pub fn next_u16(&mut self) -> u16 {
        (self.next_u64() >> 48) as u16
    }

    #[inline]
    pub fn next_u8(&mut self) -> u8 {
        (self.next_u64() >> 56) as u8
    }

    #[inline]
    pub fn gen_bool(&mut self) -> bool {
        (self.next_u64() & 1) == 1
    }

    #[inline]
    pub fn gen_chance(&mut self, num: u32, den: u32) -> bool {
        debug_assert!(den > 0);
        self.gen_range_u64(0, u64::from(den)) < u64::from(num)
    }

    #[inline]
    pub fn gen_range_u64(&mut self, lo: u64, hi: u64) -> u64 {
        assert!(lo < hi, "invalid range [{lo}, {hi})");
        let span = hi - lo;
        lo + (self.next_u64() % span)
    }

    #[inline]
    pub fn gen_range_usize(&mut self, lo: usize, hi: usize) -> usize {
        self.gen_range_u64(lo as u64, hi as u64) as usize
    }

    #[inline]
    pub fn usize_below(&mut self, upper: usize) -> usize {
        assert!(upper > 0, "upper bound must be positive");
        self.gen_range_usize(0, upper)
    }

    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        assert!(!items.is_empty(), "cannot choose from empty slice");
        &items[self.usize_below(items.len())]
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            let j = self.usize_below(i + 1);
            items.swap(i, j);
        }
    }

    pub fn fork(&mut self) -> Self {
        Self::new(self.next_u64())
    }
}

pub fn prop_seed() -> u64 {
    match std::env::var("LUMEN_PROP_SEED") {
        Ok(raw) => {
            let trimmed = raw.trim();
            if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16)
                    .unwrap_or_else(|err| panic!("invalid hex LUMEN_PROP_SEED={raw:?}: {err}"))
            } else {
                trimmed
                    .parse::<u64>()
                    .unwrap_or_else(|err| panic!("invalid LUMEN_PROP_SEED={raw:?}: {err}"))
            }
        }
        Err(_) => DEFAULT_PROP_SEED,
    }
}

pub fn prop_cases(default_cases: usize) -> usize {
    let min_cases = default_cases.max(200);
    match std::env::var("LUMEN_PROP_CASES") {
        Ok(raw) => raw
            .trim()
            .parse::<usize>()
            .unwrap_or_else(|err| panic!("invalid LUMEN_PROP_CASES={raw:?}: {err}"))
            .max(1),
        Err(_) => min_cases,
    }
}

struct PanicSeedGuard<'a> {
    name: &'a str,
    seed: u64,
    case: usize,
    active: bool,
}

impl Drop for PanicSeedGuard<'_> {
    fn drop(&mut self) {
        if self.active && std::thread::panicking() {
            eprintln!(
                "[prop failure] test={} LUMEN_PROP_SEED=0x{:016x} ({}) case={}",
                self.name, self.seed, self.seed, self.case
            );
        }
    }
}

#[derive(Clone, Debug)]
pub struct PropRunner {
    pub seed: u64,
    pub cases: usize,
}

impl Default for PropRunner {
    fn default() -> Self {
        Self::new(DEFAULT_PROP_CASES)
    }
}

impl PropRunner {
    pub fn new(default_cases: usize) -> Self {
        Self {
            seed: prop_seed(),
            cases: prop_cases(default_cases),
        }
    }

    pub fn with_cases(default_cases: usize) -> Self {
        Self::new(default_cases)
    }

    pub fn run(&self, name: &str, mut prop: impl FnMut(&mut Rng, usize)) {
        let mut master = Rng::new(self.seed);
        for case in 0..self.cases {
            let case_seed = master.next_u64();
            let mut rng = Rng::new(case_seed);
            let mut guard = PanicSeedGuard {
                name,
                seed: self.seed,
                case,
                active: true,
            };
            prop(&mut rng, case);
            guard.active = false;
        }
    }

    pub fn run_with_shrink<T, G, S, P>(
        &self,
        name: &str,
        mut generator: G,
        mut shrink: S,
        mut prop: P,
    ) where
        T: Clone + Debug,
        G: FnMut(&mut Rng) -> T,
        S: FnMut(&T) -> Vec<T>,
        P: FnMut(&T) -> Result<(), String>,
    {
        let mut master = Rng::new(self.seed);
        for case in 0..self.cases {
            let case_seed = master.next_u64();
            let mut rng = Rng::new(case_seed);
            let input = generator(&mut rng);
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| prop(&input)));
            let failure = match outcome {
                Ok(Ok(())) => continue,
                Ok(Err(msg)) => msg,
                Err(_) => "panic during property check".to_owned(),
            };

            let mut best = input;
            let mut best_msg = failure;
            for _step in 0..128 {
                let mut improved = false;
                for cand in shrink(&best) {
                    let res = panic::catch_unwind(AssertUnwindSafe(|| prop(&cand)));
                    let cand_err = match res {
                        Ok(Ok(())) => None,
                        Ok(Err(msg)) => Some(msg),
                        Err(_) => Some("panic during shrunk property check".to_owned()),
                    };
                    if let Some(msg) = cand_err {
                        best = cand;
                        best_msg = msg;
                        improved = true;
                        break;
                    }
                }
                if !improved {
                    break;
                }
            }

            panic!(
                "[prop failure] test={name} LUMEN_PROP_SEED=0x{seed:016x} ({seed}) case={case}\n\
                 minimal_counterexample={best:?}\n\
                 reason={best_msg}",
                seed = self.seed
            );
        }
    }
}

// ---------- Value Generators ----------

pub fn gen_bytes(rng: &mut Rng, max_len: usize) -> Vec<u8> {
    let len = rng.usize_below(max_len + 1);
    (0..len).map(|_| rng.next_u8()).collect()
}

pub fn gen_ascii_string(rng: &mut Rng, max_len: usize) -> String {
    let len = rng.usize_below(max_len + 1);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        let ch = match rng.usize_below(16) {
            0..=9 => (b'a' + (rng.next_u8() % 26)) as char,
            10..=11 => (b'A' + (rng.next_u8() % 26)) as char,
            12 => (b'0' + (rng.next_u8() % 10)) as char,
            13 => *rng.choose(&['.', '-', '_', '/', '\\', ' ', ':']),
            14 => *rng.choose(&['"', '\'', '\t', '~', '*', '?']),
            _ => (0x20 + (rng.next_u8() % 95)) as char,
        };
        out.push(ch);
    }
    out
}

pub fn gen_unicode_char(rng: &mut Rng, allow_nul: bool) -> char {
    match rng.usize_below(16) {
        0..=3 => {
            let b = rng.next_u8() % 95 + 0x20;
            b as char
        }
        4 => *rng.choose(&['a', 'A', 'z', 'Z', '0', '9', '.', '_', '-', '/', '\\', ' ']),
        5 => *rng.choose(&['"', '“', '”', '\'', '\t', '\n', ':']),
        6 => *rng.choose(&['σ', 'ς', 'Σ', 'İ', 'ß', 'ﬁ', 'ﬀ', 'å', '\u{2024}']),
        7 => {
            // Combining diacritics
            char::from_u32(0x0300 + (rng.next_u32() % 0x70)).unwrap_or('\u{0301}')
        }
        8..=9 => {
            // CJK Unified Ideographs + Extension A
            if rng.gen_bool() {
                char::from_u32(0x4E00 + (rng.next_u32() % (0x9FFF - 0x4E00 + 1))).unwrap_or('中')
            } else {
                char::from_u32(0x3400 + (rng.next_u32() % (0x4DBF - 0x3400 + 1))).unwrap_or('㐀')
            }
        }
        10 => {
            // Non-BMP emoji / supplementary scalars
            *rng.choose(&['🦀', '𝄞', '🚀', '📄', '🔍', '\u{10FFFF}', '\u{1F4C4}'])
        }
        11 => {
            // Surrogate-adjacent BMP boundaries
            *rng.choose(&[
                '\u{D7FE}',
                '\u{D7FF}',
                '\u{E000}',
                '\u{E001}',
                '\u{FFFD}',
                '\u{FFFE}',
                char::MAX,
            ])
        }
        12 if allow_nul => '\0',
        12 => '\u{00A0}',
        _ => loop {
            let raw = rng.next_u32() % 0x11_0000;
            if (!allow_nul && raw == 0) || (0xD800..=0xDFFF).contains(&raw) {
                continue;
            }
            if let Some(ch) = char::from_u32(raw) {
                break ch;
            }
        },
    }
}

pub fn gen_unicode_string(rng: &mut Rng, max_chars: usize) -> String {
    let len = rng.usize_below(max_chars + 1);
    let mut out = String::new();
    for _ in 0..len {
        out.push(gen_unicode_char(rng, false));
    }
    out
}

pub fn gen_unicode_with_nul(rng: &mut Rng, max_chars: usize) -> String {
    let len = rng.usize_below(max_chars + 1);
    let mut out = String::new();
    for _ in 0..len {
        out.push(gen_unicode_char(rng, true));
    }
    out
}

pub fn gen_f32_interesting(rng: &mut Rng) -> f32 {
    const SPECIALS: [f32; 22] = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.5,
        -0.5,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
        -f32::NAN,
        f32::MIN_POSITIVE,
        65504.0,
        65519.99,
        65520.0,
        -65504.0,
        -65520.0,
        1.0 + 0.00048828125,       // 1.0 + 2^-11 (tie to even)
        1.0 + 3.0 * 0.00048828125, // 1.0 + 3*2^-11 (tie to odd->even)
        2.980_232_2e-8,            // 2^-25 (tie to 0)
        8.940_697e-8,              // 3*2^-25 (tie to 2)
        5.960_464_5e-8,            // 2^-24 (smallest binary16 subnormal)
        6.103_515_6e-5,            // 2^-14 (smallest binary16 normal)
    ];
    match rng.usize_below(4) {
        0 => *rng.choose(&SPECIALS),
        1 => {
            // Near binary16 exponent transitions (-26..=17)
            let exp = rng.gen_range_u64(0, 44) as i32 - 26;
            let sign = if rng.gen_bool() { 0x8000_0000_u32 } else { 0 };
            let biased = (exp + 127) as u32;
            let frac = match rng.usize_below(5) {
                0 => 0,
                1 => 0x40_0000, // exact .5 tie
                2 => 0x40_0001, // just above .5
                3 => 0x7f_f000, // carry boundary
                _ => rng.next_u32() & 0x7f_ffff,
            };
            f32::from_bits(sign | (biased << 23) | frac)
        }
        2 => {
            // Reasonable unit-ish embedding components [-2.0, 2.0]
            let unit = (rng.next_u32() as f64) / f64::from(u32::MAX);
            ((unit * 4.0) - 2.0) as f32
        }
        _ => f32::from_bits(rng.next_u32()),
    }
}

pub fn gen_path_segment(rng: &mut Rng) -> String {
    const SEGMENTS: &[&str] = &[
        "docs",
        "Projects",
        "Desktop",
        "Downloads",
        "notes",
        "sub dir",
        "方案目录",
        "backups",
        "backup",
        "archive",
        "staging",
        "node_modules",
        "target",
        "venv",
        ".ssh",
        ".env",
        ".env.local",
        ".git",
        ".venv",
        ".codex",
        "skills",
        ".gemini",
        "antigravity",
        "brain",
        "Library",
        "CloudStorage",
        "Mobile Documents",
        "Keychains",
        "Cookies",
        "Caches",
        "Containers",
        "com.tencent.WeWorkMac",
        "Data",
        "Documents",
        "Profiles",
        "acct1",
        "Files",
        "com.tencent.xinWeChat",
        "xwechat_files",
        "wxid_abc",
        "msg",
        "file",
        "db_storage",
        ".hidden",
        "auth.json",
        "id_rsa",
        "secret.pem",
        "report.pdf",
        "App.app",
    ];
    if rng.gen_chance(4, 5) {
        (*rng.choose(SEGMENTS)).to_owned()
    } else {
        let s = gen_unicode_string(rng, 10)
            .replace(['/', '\\', ':', '\0'], "_")
            .trim()
            .to_owned();
        if s.is_empty() || s == "." || s == ".." {
            "leaf".to_owned()
        } else {
            s
        }
    }
}

pub fn gen_posix_path(rng: &mut Rng, root_prefix: &str, max_depth: usize) -> PathBuf {
    let mut path = PathBuf::from(root_prefix);
    let depth = rng.gen_range_usize(1, max_depth.max(1) + 1);
    for _ in 0..depth {
        path.push(gen_path_segment(rng));
    }
    path
}

// ---------- Structural Shrinkers ----------

pub fn shrink_u64(v: u64) -> Vec<u64> {
    if v == 0 {
        return Vec::new();
    }
    let mut out = vec![0];
    if v > 1 {
        out.push(v / 2);
        out.push(v - 1);
    }
    out.sort_unstable();
    out.dedup();
    out
}

pub fn shrink_usize(v: usize) -> Vec<usize> {
    shrink_u64(v as u64)
        .into_iter()
        .map(|x| x as usize)
        .collect()
}

pub fn shrink_string(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut out = vec![String::new()];
    let indices: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    if indices.len() > 1 {
        let mid = indices[indices.len() / 2];
        out.push(s[..mid].to_owned());
        out.push(s[mid..].to_owned());
    }
    for (pos, (start, ch)) in s.char_indices().enumerate() {
        if pos >= 24 {
            break;
        }
        let end = start + ch.len_utf8();
        let mut dropped = String::with_capacity(s.len() - ch.len_utf8());
        dropped.push_str(&s[..start]);
        dropped.push_str(&s[end..]);
        out.push(dropped);
    }
    out
}

pub fn shrink_slice<T: Clone>(xs: &[T], shrink_elem: impl Fn(&T) -> Vec<T>) -> Vec<Vec<T>> {
    if xs.is_empty() {
        return Vec::new();
    }
    let mut out = vec![Vec::new()];
    if xs.len() > 1 {
        let mid = xs.len() / 2;
        out.push(xs[..mid].to_vec());
        out.push(xs[mid..].to_vec());
    }
    for i in 0..xs.len().min(16) {
        let mut without = xs.to_vec();
        without.remove(i);
        out.push(without);
    }
    for (i, item) in xs.iter().enumerate().take(8) {
        for shrunk in shrink_elem(item).into_iter().take(4) {
            let mut replaced = xs.to_vec();
            replaced[i] = shrunk;
            out.push(replaced);
        }
    }
    out
}

pub fn shrink_path(path: &Path) -> Vec<PathBuf> {
    let comps: Vec<_> = path.components().collect();
    if comps.len() <= 1 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for drop_idx in 1..comps.len() {
        let mut candidate = PathBuf::new();
        for (i, comp) in comps.iter().enumerate() {
            if i != drop_idx {
                candidate.push(comp.as_os_str());
            }
        }
        out.push(candidate);
    }
    out
}

// ---------- Explicit-State BFS Model Checker ----------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BfsStats {
    pub states_explored: usize,
    pub transitions_checked: usize,
    pub max_depth_reached: usize,
    pub truncated: bool,
}

fn format_trace<S: Debug + Eq + Hash, A: Debug>(
    parent: &HashMap<S, Option<(S, A)>>,
    failing: &S,
) -> String {
    let mut steps: Vec<(&S, Option<&A>)> = Vec::new();
    let mut cur = failing;
    let mut guard = 0usize;
    while let Some(edge) = parent.get(cur) {
        guard += 1;
        if guard > parent.len() + 1 {
            break;
        }
        match edge {
            Some((prev, act)) => {
                steps.push((cur, Some(act)));
                cur = prev;
            }
            None => {
                steps.push((cur, None));
                break;
            }
        }
    }
    steps.reverse();
    let mut msg = String::new();
    for (idx, (state, action)) in steps.into_iter().enumerate() {
        if let Some(act) = action {
            msg.push_str(&format!("  --[{act:?}]-->\n"));
        }
        msg.push_str(&format!("  [state {idx}] {state:?}\n"));
    }
    msg
}

pub fn bfs_check<S, A>(
    initial: &[S],
    max_states: usize,
    max_depth: usize,
    mut step: impl FnMut(&S) -> Vec<(A, S)>,
    mut invariant: impl FnMut(&S) -> Result<(), String>,
    mut postcondition: impl FnMut(&S, &A, &S) -> Result<(), String>,
) -> BfsStats
where
    S: Clone + Eq + Hash + Debug,
    A: Clone + Debug,
{
    assert!(max_states > 0, "max_states must be positive");
    let mut parent: HashMap<S, Option<(S, A)>> = HashMap::new();
    let mut queue: VecDeque<(S, usize)> = VecDeque::new();
    let mut stats = BfsStats {
        states_explored: 0,
        transitions_checked: 0,
        max_depth_reached: 0,
        truncated: false,
    };

    for s in initial {
        if let Err(err) = invariant(s) {
            panic!("BFS initial invariant violated: {err}\n  [state 0] {s:?}");
        }
        if !parent.contains_key(s) {
            parent.insert(s.clone(), None);
            queue.push_back((s.clone(), 0));
        }
    }

    while let Some((state, depth)) = queue.pop_front() {
        stats.states_explored += 1;
        stats.max_depth_reached = stats.max_depth_reached.max(depth);
        if depth >= max_depth {
            continue;
        }
        for (action, next) in step(&state) {
            stats.transitions_checked += 1;
            if let Err(err) = postcondition(&state, &action, &next) {
                let mut trace = format_trace(&parent, &state);
                trace.push_str(&format!("  --[{action:?}]-->\n  [next] {next:?}\n"));
                panic!("BFS transition postcondition violated: {err}\nTrace:\n{trace}");
            }
            if let Err(err) = invariant(&next) {
                let mut trace = format_trace(&parent, &state);
                trace.push_str(&format!("  --[{action:?}]-->\n  [violating] {next:?}\n"));
                panic!("BFS invariant violated: {err}\nTrace:\n{trace}");
            }
            if !parent.contains_key(&next) {
                if parent.len() >= max_states {
                    stats.truncated = true;
                    continue;
                }
                parent.insert(next.clone(), Some((state.clone(), action)));
                queue.push_back((next, depth + 1));
            }
        }
    }

    stats
}
