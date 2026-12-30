//! Frecency (frequency + recency) scoring with 14-day exponential half-life decay,
//! irreversible SHA-256 key persistence, and atomic private JSON storage.

use crate::security::write_private_atomic;
use anyhow::{Context, Result};
use lumen_domain::crypto::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Half-life duration in milliseconds (14 days).
pub const HALF_LIFE_MS: f64 = 14.0 * 24.0 * 3600.0 * 1000.0;
/// Maximum number of entries retained in the store.
pub const MAX_ENTRIES: usize = 500;
/// Maximum integer score boost contributed by frecency in unified ranking.
pub const MAX_BONUS: i32 = 35;

/// Single tracked activation entry in [`FrecencyStore`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrecencyEntry {
    pub key: String,
    pub score: f64,
    pub last_used_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
struct FrecencyFile {
    #[serde(default)]
    entries: Vec<FrecencyEntry>,
}

/// Persistent frecency ranking store capped at [`MAX_ENTRIES`] with 14-day half-life decay.
#[derive(Clone, Debug, Default)]
pub struct FrecencyStore {
    path: PathBuf,
    entries: HashMap<String, FrecencyEntry>,
}

impl FrecencyStore {
    /// Returns the default `frecency.json` path (portable or per-user).
    pub fn default_path() -> PathBuf {
        crate::paths::lumen_data_dir().join("frecency.json")
    }

    /// Creates an in-memory store backed by `path` without touching disk.
    pub fn with_path(path: impl AsRef<Path>) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
            entries: HashMap::new(),
        }
    }

    /// Loads `frecency.json` from `path`, defaulting cleanly on missing or malformed JSON.
    ///
    /// Legacy plaintext keys are automatically migrated to irreversible SHA-256 keys
    /// (`file:<64hex>` / `id:<64hex>`), collisions are merged deterministically without
    /// double-counting, and the on-disk file is immediately rewritten to scrub plaintext.
    pub fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let mut store = Self::with_path(&path);
        let Ok(bytes) = fs::read(&path) else {
            return store;
        };
        let Ok(file) = serde_json::from_slice::<FrecencyFile>(&bytes) else {
            return store;
        };
        let mut needs_rewrite = false;
        for entry in file.entries {
            let already_hashed = is_hashed_key(&entry.key);
            if !already_hashed {
                needs_rewrite = true;
            }
            let key = hash_key(&entry.key);
            if key.is_empty() || !entry.score.is_finite() || entry.score <= 0.0 {
                needs_rewrite = true;
                continue;
            }
            if entry.key != key {
                needs_rewrite = true;
            }
            let incoming = FrecencyEntry {
                key: key.clone(),
                score: entry.score,
                last_used_ms: entry.last_used_ms,
            };
            if let Some(existing) = store.entries.get_mut(&key) {
                *existing = merge_entry(existing, &incoming);
                needs_rewrite = true;
            } else {
                store.entries.insert(key, incoming);
            }
        }
        store.prune_to_cap(0);
        if needs_rewrite {
            let _ = store.save();
        }
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Atomically persists the store with current-user-only ACLs/permissions.
    pub fn save(&self) -> Result<()> {
        let mut entries: Vec<FrecencyEntry> = self.entries.values().cloned().collect();
        entries.sort_by(|a, b| {
            b.last_used_ms
                .cmp(&a.last_used_ms)
                .then_with(|| a.key.cmp(&b.key))
        });
        let payload = serde_json::to_vec(&FrecencyFile { entries })
            .context("failed to serialize frecency store")?;
        write_private_atomic(&self.path, &payload)
    }

    /// Records one activation of `raw_key` at `now_ms`, applying 14-day exponential decay to
    /// its prior score and pruning lowest-ranked entries above [`MAX_ENTRIES`].
    pub fn record_activation(&mut self, raw_key: &str, now_ms: u64) {
        let key = hash_key(raw_key);
        if key.is_empty() {
            return;
        }
        let next_score = match self.entries.get(&key) {
            Some(existing) => decay_score(existing.score, existing.last_used_ms, now_ms) + 1.0,
            None => 1.0,
        };
        self.entries.insert(
            key.clone(),
            FrecencyEntry {
                key,
                score: next_score,
                last_used_ms: now_ms,
            },
        );
        self.prune_to_cap(now_ms);
    }

    /// Returns the decayed floating-point frecency score for `raw_key` at `now_ms`.
    pub fn decayed_score(&self, raw_key: &str, now_ms: u64) -> f64 {
        let key = hash_key(raw_key);
        if key.is_empty() {
            return 0.0;
        }
        let Some(entry) = self.entries.get(&key) else {
            return 0.0;
        };
        decay_score(entry.score, entry.last_used_ms, now_ms)
    }

    /// Returns a bounded integer boost in `0..=35` for search ranking.
    pub fn bonus_for(&self, raw_key: &str, now_ms: u64) -> i32 {
        let decayed = self.decayed_score(raw_key, now_ms);
        if !decayed.is_finite() || decayed <= 0.0 {
            return 0;
        }
        let scaled = (decayed.ln_1p() * 10.0).round() as i32;
        scaled.clamp(1, MAX_BONUS)
    }

    fn prune_to_cap(&mut self, now_ms: u64) {
        if self.entries.len() <= MAX_ENTRIES {
            return;
        }
        let ref_ms = now_ms.max(
            self.entries
                .values()
                .map(|e| e.last_used_ms)
                .max()
                .unwrap_or(0),
        );
        let mut ranked: Vec<(String, f64, u64)> = self
            .entries
            .values()
            .map(|e| {
                (
                    e.key.clone(),
                    decay_score(e.score, e.last_used_ms, ref_ms),
                    e.last_used_ms,
                )
            })
            .collect();
        ranked.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        for (key, _, _) in ranked.into_iter().skip(MAX_ENTRIES) {
            self.entries.remove(&key);
        }
    }
}

/// Computes `score * 0.5^(age_days / 14.0)` using millisecond timestamps,
/// delegating exponential half-life math to [`lumen_domain::frecency::decay`].
pub fn decay_score(score: f64, last_used_ms: u64, now_ms: u64) -> f64 {
    if !score.is_finite() || score <= 0.0 {
        return 0.0;
    }
    if now_ms <= last_used_ms {
        return score;
    }
    score * lumen_domain::frecency::decay(last_used_ms, now_ms, HALF_LIFE_MS)
}

/// Returns `true` if `key` is already an irreversible SHA-256 frecency key
/// (`file:<64 lowercase hex>` or `id:<64 lowercase hex>`).
pub fn is_hashed_key(key: &str) -> bool {
    let trimmed = key.trim();
    is_prefixed_sha256(trimmed, "file:") || is_prefixed_sha256(trimmed, "id:")
}

fn is_prefixed_sha256(key: &str, prefix: &str) -> bool {
    let Some(hex) = key.strip_prefix(prefix) else {
        return false;
    };
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Converts a raw file path, launcher item ID, or URL into its canonical irreversible
/// SHA-256 storage key (`file:<64hex>` for file/folder paths, `id:<64hex>` for non-path
/// IDs/URLs including `app:lnk:<path>`, `script:<path>`, and bookmark URLs).
/// Already-hashed keys are returned trimmed and unchanged.
pub fn hash_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if is_hashed_key(trimmed) {
        return trimmed.to_string();
    }
    let normalized = normalize_key(trimmed);
    if normalized.is_empty() {
        return String::new();
    }
    let prefix = if is_file_path_like(trimmed) {
        "file:"
    } else {
        "id:"
    };
    format!("{prefix}{}", sha256_hex(normalized.as_bytes()))
}

fn merge_entry(existing: &FrecencyEntry, incoming: &FrecencyEntry) -> FrecencyEntry {
    let last_used_ms = existing.last_used_ms.max(incoming.last_used_ms);
    let existing_weight = decay_score(existing.score, existing.last_used_ms, last_used_ms);
    let incoming_weight = decay_score(incoming.score, incoming.last_used_ms, last_used_ms);
    FrecencyEntry {
        key: existing.key.clone(),
        score: existing_weight.max(incoming_weight),
        last_used_ms,
    }
}

/// Normalizes paths and launcher item IDs so Windows casing/slash variants share one frecency key.
pub fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if is_windows_path_like(trimmed) {
        let slashed = trimmed.replace('/', "\\");
        let stripped = strip_verbatim_prefix(&slashed);
        let mut out = stripped;
        while out.len() > 3 && out.ends_with('\\') {
            out.pop();
        }
        return out.to_lowercase();
    }
    if trimmed.starts_with('/') && trimmed.len() > 1 {
        let mut out = trimmed.to_string();
        while out.len() > 1 && out.ends_with('/') {
            out.pop();
        }
        return out.to_lowercase();
    }
    trimmed.to_lowercase()
}

fn is_file_path_like(raw: &str) -> bool {
    if is_hashed_key(raw) {
        return false;
    }
    raw.starts_with('/') || is_windows_path_like(raw)
}

fn is_windows_path_like(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || raw.starts_with(r"\\")
    {
        return true;
    }
    if let Some(backslash_idx) = raw.find('\\') {
        return !raw[..backslash_idx].contains(':');
    }
    false
}

fn strip_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        if let Some(unc) = rest
            .strip_prefix(r"UNC\")
            .or_else(|| rest.strip_prefix(r"unc\"))
        {
            return format!(r"\\{unc}");
        }
        return rest.to_string();
    }
    path.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const DAY_MS: u64 = 24 * 3600 * 1000;

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "lumen-win-frecency-{label}-{}-{nanos}",
                std::process::id()
            ))
            .join("frecency.json")
    }

    #[test]
    fn normalizes_windows_paths_and_ids_case_insensitively() {
        assert_eq!(
            normalize_key(r"\\?\C:\Users\Alice\Docs\Report.PDF "),
            r"c:\users\alice\docs\report.pdf"
        );
        assert_eq!(
            normalize_key(r"c:/Users/Alice/Docs/"),
            r"c:\users\alice\docs"
        );
        assert_eq!(normalize_key(r"\\?\C:\"), r"c:\");
        assert_eq!(normalize_key("APP:Calc"), "app:calc");
        assert_eq!(
            normalize_key("https://Example.COM/Docs/"),
            "https://example.com/docs/"
        );
    }

    #[test]
    fn decays_with_14_day_half_life_and_bounds_bonus() {
        let path = unique_temp_path("decay");
        let mut store = FrecencyStore::with_path(&path);
        let t0 = 1_700_000_000_000u64;

        store.record_activation(r"C:\Docs\Q3.pdf", t0);
        assert!((store.decayed_score(r"c:/docs/q3.pdf", t0) - 1.0).abs() < 1e-9);
        assert!(store.bonus_for(r"C:\Docs\Q3.pdf", t0) > 0);

        // After 14 days, score halves to 0.5.
        let t14 = t0 + 14 * DAY_MS;
        assert!((store.decayed_score(r"C:\Docs\Q3.pdf", t14) - 0.5).abs() < 1e-6);

        // After 28 days, score quarters to 0.25.
        let t28 = t0 + 28 * DAY_MS;
        assert!((store.decayed_score(r"C:\Docs\Q3.pdf", t28) - 0.25).abs() < 1e-6);

        // Repeated activations stay capped at MAX_BONUS (35).
        for i in 0..100 {
            store.record_activation("app:vscode", t28 + i);
        }
        assert_eq!(store.bonus_for("app:vscode", t28 + 100), MAX_BONUS);
    }

    #[test]
    fn caps_entries_at_500_and_persists_privately() {
        let path = unique_temp_path("persist");
        let mut store = FrecencyStore::with_path(&path);
        let base = 1_700_000_000_000u64;

        for i in 0..550u64 {
            store.record_activation(&format!(r"C:\Work\file-{i}.txt"), base + i * 1000);
        }
        assert_eq!(store.len(), MAX_ENTRIES);
        // Oldest entries (0..50) were evicted, newest remain.
        assert_eq!(
            store.decayed_score(r"C:\Work\file-0.txt", base + 550_000),
            0.0
        );
        assert!(store.decayed_score(r"C:\Work\file-549.txt", base + 550_000) > 0.0);

        store.save().expect("save frecency store");
        let reloaded = FrecencyStore::load(&path);
        assert_eq!(reloaded.len(), MAX_ENTRIES);
        assert!(reloaded.decayed_score(r"c:\work\file-549.txt", base + 550_000) > 0.0);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn persisted_json_contains_zero_plaintext_and_preserves_ranking_on_reload() {
        let path = unique_temp_path("zero-plaintext");
        let mut store = FrecencyStore::with_path(&path);
        let t0 = 1_750_000_000_000u64;

        let file_key_raw = r"C:\Users\Alice\Confidential-Plan-2026.pdf";
        let app_key_raw = r"app:lnk:C:\Users\Alice\PrivateTool.lnk";
        let script_key_raw = r"script:C:\Users\Alice\secret-deploy.ps1";
        let bookmark_key_raw = "https://intranet.example.com/secret-roadmap";

        assert!(hash_key(file_key_raw).starts_with("file:"));
        assert!(is_hashed_key(&hash_key(file_key_raw)));
        assert!(hash_key(app_key_raw).starts_with("id:"));
        assert!(is_hashed_key(&hash_key(app_key_raw)));
        assert!(hash_key(script_key_raw).starts_with("id:"));
        assert!(is_hashed_key(&hash_key(script_key_raw)));
        assert!(hash_key(bookmark_key_raw).starts_with("id:"));
        assert!(is_hashed_key(&hash_key(bookmark_key_raw)));

        // Already-hashed keys are idempotent.
        let already = hash_key(file_key_raw);
        assert_eq!(hash_key(&already), already);

        for i in 0..3 {
            store.record_activation(file_key_raw, t0 + i * 1000);
        }
        store.record_activation(app_key_raw, t0 + 10_000);
        store.record_activation(script_key_raw, t0 + 20_000);
        for i in 0..5 {
            store.record_activation(bookmark_key_raw, t0 + 30_000 + i * 1000);
        }

        let now = t0 + 60_000;
        let expected_file_bonus = store.bonus_for(file_key_raw, now);
        let expected_app_bonus = store.bonus_for(app_key_raw, now);
        let expected_script_bonus = store.bonus_for(script_key_raw, now);
        let expected_bookmark_bonus = store.bonus_for(bookmark_key_raw, now);
        assert!(expected_file_bonus > 0);
        assert!(expected_app_bonus > 0);
        assert!(expected_script_bonus > 0);
        assert!(expected_bookmark_bonus > expected_file_bonus);

        store.save().expect("save hashed frecency store");

        let raw_json = fs::read_to_string(&path).expect("read frecency.json");
        let lower_json = raw_json.to_lowercase();
        for forbidden in [
            "confidential-plan-2026",
            "privatetool",
            "secret-deploy",
            "secret-roadmap",
            "intranet.example.com",
            "alice",
            "app:lnk:",
            "script:",
            "https://",
        ] {
            assert!(
                !lower_json.contains(forbidden),
                "frecency.json leaked plaintext token '{forbidden}': {raw_json}"
            );
        }

        let parsed: FrecencyFile = serde_json::from_str(&raw_json).expect("parse frecency.json");
        assert_eq!(parsed.entries.len(), 4);
        assert!(parsed.entries.iter().all(|e| is_hashed_key(&e.key)));
        assert_eq!(
            parsed
                .entries
                .iter()
                .filter(|e| e.key.starts_with("file:"))
                .count(),
            1
        );
        assert_eq!(
            parsed
                .entries
                .iter()
                .filter(|e| e.key.starts_with("id:"))
                .count(),
            3
        );

        let reloaded = FrecencyStore::load(&path);
        assert_eq!(reloaded.len(), 4);
        assert_eq!(
            reloaded.bonus_for(r"c:/users/alice/confidential-plan-2026.pdf", now),
            expected_file_bonus
        );
        assert_eq!(reloaded.bonus_for(app_key_raw, now), expected_app_bonus);
        assert_eq!(
            reloaded.bonus_for(script_key_raw, now),
            expected_script_bonus
        );
        assert_eq!(
            reloaded.bonus_for(bookmark_key_raw, now),
            expected_bookmark_bonus
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn migrates_legacy_plaintext_file_merges_collisions_and_rewrites_once() {
        let path = unique_temp_path("legacy-migration");
        fs::create_dir_all(path.parent().unwrap()).expect("create temp dir");
        let t0 = 1_750_000_000_000u64;
        let t1 = t0 + DAY_MS;
        let t2 = t0 + 2 * DAY_MS;
        let t3 = t0 + 3 * DAY_MS;

        let prehashed_budget = hash_key(r"C:\Work\Budget-2026.xlsx");
        let legacy_file = FrecencyFile {
            entries: vec![
                // Case/slash duplicates of the same file.
                FrecencyEntry {
                    key: "C:/Docs/Secret-Alpha.txt".to_string(),
                    score: 4.0,
                    last_used_ms: t0,
                },
                FrecencyEntry {
                    key: r"c:\docs\secret-alpha.txt".to_string(),
                    score: 1.5,
                    last_used_ms: t1,
                },
                // Pre-hashed entry colliding with its legacy plaintext verbatim counterpart.
                FrecencyEntry {
                    key: prehashed_budget.clone(),
                    score: 3.0,
                    last_used_ms: t2,
                },
                FrecencyEntry {
                    key: r"\\?\C:\Work\Budget-2026.xlsx".to_string(),
                    score: 8.0,
                    last_used_ms: t0,
                },
                // Non-path legacy entries.
                FrecencyEntry {
                    key: r"app:lnk:C:\Users\Alice\PrivateTool.lnk".to_string(),
                    score: 5.0,
                    last_used_ms: t3,
                },
                FrecencyEntry {
                    key: r"script:C:\Users\Alice\secret-deploy.ps1".to_string(),
                    score: 2.0,
                    last_used_ms: t3,
                },
                FrecencyEntry {
                    key: "https://intranet.example.com/secret-roadmap".to_string(),
                    score: 6.0,
                    last_used_ms: t3,
                },
            ],
        };
        let legacy_bytes = serde_json::to_vec(&legacy_file).expect("serialize legacy");
        fs::write(&path, &legacy_bytes).expect("write legacy frecency.json");

        // First load migrates, merges collisions, and immediately scrubs disk.
        let migrated = FrecencyStore::load(&path);
        assert_eq!(migrated.len(), 5);

        let scrubbed_json = fs::read_to_string(&path).expect("read scrubbed frecency.json");
        let lower_scrubbed = scrubbed_json.to_lowercase();
        for forbidden in [
            "secret-alpha",
            "budget-2026",
            "privatetool",
            "secret-deploy",
            "secret-roadmap",
            "intranet.example.com",
            "app:lnk:",
            "script:",
            "https://",
        ] {
            assert!(
                !lower_scrubbed.contains(forbidden),
                "migrated frecency.json still contains plaintext '{forbidden}': {scrubbed_json}"
            );
        }

        let parsed: FrecencyFile =
            serde_json::from_str(&scrubbed_json).expect("parse scrubbed frecency.json");
        assert_eq!(parsed.entries.len(), 5);
        assert!(parsed.entries.iter().all(|e| is_hashed_key(&e.key)));

        // Verify collision merges preserved higher decayed weight & newest timestamp without double-counting.
        let expected_alpha_at_t1 = decay_score(4.0, t0, t1);
        assert!(
            (migrated.decayed_score(r"C:\Docs\Secret-Alpha.txt", t1) - expected_alpha_at_t1).abs()
                < 1e-6
        );
        let alpha_entry = migrated
            .entries
            .get(&hash_key(r"C:\Docs\Secret-Alpha.txt"))
            .expect("alpha entry");
        assert_eq!(alpha_entry.last_used_ms, t1);

        let expected_budget_at_t2 = decay_score(8.0, t0, t2);
        assert!(
            (migrated.decayed_score(r"C:\Work\Budget-2026.xlsx", t2) - expected_budget_at_t2).abs()
                < 1e-6
        );
        let budget_entry = migrated
            .entries
            .get(&prehashed_budget)
            .expect("budget entry");
        assert_eq!(budget_entry.last_used_ms, t2);

        // Ranking boost preserved for all migrated entries.
        assert!(migrated.bonus_for(r"app:lnk:C:\Users\Alice\PrivateTool.lnk", t3) > 0);
        assert!(migrated.bonus_for(r"script:C:\Users\Alice\secret-deploy.ps1", t3) > 0);
        assert!(migrated.bonus_for("https://intranet.example.com/secret-roadmap", t3) > 0);

        // Second load must NOT rewrite the already-hashed file.
        #[cfg(unix)]
        let ino_before = {
            use std::os::unix::fs::MetadataExt;
            fs::metadata(&path).expect("stat before").ino()
        };
        let bytes_before = fs::read(&path).expect("read before second load");

        let second = FrecencyStore::load(&path);
        assert_eq!(second.len(), 5);
        assert_eq!(
            second.bonus_for(r"C:\Work\Budget-2026.xlsx", t3),
            migrated.bonus_for(r"C:\Work\Budget-2026.xlsx", t3)
        );
        assert_eq!(
            fs::read(&path).expect("read after second load"),
            bytes_before
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let ino_after = fs::metadata(&path).expect("stat after").ino();
            assert_eq!(
                ino_after, ino_before,
                "second load should not rewrite an already-migrated frecency.json"
            );
        }

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
