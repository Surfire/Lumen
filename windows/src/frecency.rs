//! Frecency (frequency + recency) scoring with 14-day exponential half-life decay
//! and atomic private JSON persistence.

use crate::security::write_private_atomic;
use anyhow::{Context, Result};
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
    pub fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let mut store = Self::with_path(&path);
        let Ok(bytes) = fs::read(&path) else {
            return store;
        };
        let Ok(file) = serde_json::from_slice::<FrecencyFile>(&bytes) else {
            return store;
        };
        for entry in file.entries {
            let norm = normalize_key(&entry.key);
            if norm.is_empty() || !entry.score.is_finite() || entry.score <= 0.0 {
                continue;
            }
            store.entries.insert(
                norm.clone(),
                FrecencyEntry {
                    key: norm,
                    score: entry.score,
                    last_used_ms: entry.last_used_ms,
                },
            );
        }
        store.prune_to_cap(0);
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
        let key = normalize_key(raw_key);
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
        let key = normalize_key(raw_key);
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

/// Normalizes paths and launcher item IDs so Windows casing/slash variants share one frecency key.
pub fn normalize_key(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if is_windows_path_like(trimmed) {
        let slashed = trimmed.replace('/', "\\");
        let stripped = strip_verbatim_prefix(&slashed);
        let mut out = stripped.to_string();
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

fn is_windows_path_like(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || raw.starts_with(r"\\")
        || (raw.contains('\\') && !raw.contains("://"))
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
}
