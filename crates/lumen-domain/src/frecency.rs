//! SHA-256 privacy-preserving frecency ranking store with 14-day/3-day half-life decay
//! and per-query affinity LRU (`q:<sha256>`, max 512 entries).
//!
//! No plaintext file paths, target IDs, or user search queries are ever stored or serialized.

use crate::crypto::sha256_hex;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Frequency decay half-life in seconds (14 days).
pub const FREQUENCY_HALF_LIFE_SECS: f64 = 14.0 * 86_400.0;
/// Recency decay half-life in seconds (3 days).
pub const RECENCY_HALF_LIFE_SECS: f64 = 3.0 * 86_400.0;
/// Maximum number of global target entries retained in the store.
pub const MAX_GLOBAL_ENTRIES: usize = 512;
/// Maximum number of per-query affinity entries (`q:<sha256>`) retained in the store.
pub const MAX_QUERY_ENTRIES: usize = 512;
/// Cap on decayed accumulated activation count per entry.
pub const MAX_ENTRY_COUNT: f64 = 64.0;
/// Maximum global frecency boost.
pub const MAX_GLOBAL_BOOST: i32 = 12;
/// Maximum per-query affinity boost.
pub const MAX_QUERY_BOOST: i32 = 14;

/// Single decayed activation counter.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrecencyEntry {
    pub count: f64,
    pub last_opened_secs: u64,
}

/// Privacy-preserving frecency store persisting ONLY SHA-256 hashed keys.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FrecencyStore {
    #[serde(default)]
    entries: BTreeMap<String, FrecencyEntry>,
    #[serde(default)]
    query_entries: BTreeMap<String, FrecencyEntry>,
}

impl FrecencyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn global_len(&self) -> usize {
        self.entries.len()
    }

    pub fn query_len(&self) -> usize {
        self.query_entries.len()
    }

    /// Returns a read-only view of stored hashed global entries (`file:<sha256>` / `id:<sha256>`).
    pub fn global_entries(&self) -> &BTreeMap<String, FrecencyEntry> {
        &self.entries
    }

    /// Returns a read-only view of stored hashed query affinity entries (`q:<sha256>`).
    pub fn query_entries(&self) -> &BTreeMap<String, FrecencyEntry> {
        &self.query_entries
    }

    /// Computes a privacy-preserving hashed file key (`file:<sha256>`) after normalizing
    /// platform path casing/separators.
    pub fn file_key(path: &str) -> String {
        let normalized = normalize_path_or_id(path);
        format!("file:{}", sha256_hex(normalized.as_bytes()))
    }

    /// Computes a privacy-preserving hashed target key (`id:<sha256>`).
    /// If `raw` is already a canonical hashed key (`file:<64hex>` or `id:<64hex>`), returns it unchanged.
    pub fn target_key(raw: &str) -> String {
        if is_hashed_key(raw, "file:") || is_hashed_key(raw, "id:") {
            return raw.to_string();
        }
        let normalized = normalize_path_or_id(raw);
        format!("id:{}", sha256_hex(normalized.as_bytes()))
    }

    /// Computes a privacy-preserving per-query affinity key (`q:<sha256>`).
    /// Returns `None` if `query` normalizes to empty.
    pub fn query_affinity_key(query: &str, target_key: &str) -> Option<String> {
        let norm_query = normalize_query(query);
        if norm_query.is_empty() {
            return None;
        }
        let hashed_target = Self::target_key(target_key);
        let mut payload = String::with_capacity(norm_query.len() + 1 + hashed_target.len());
        payload.push_str(&norm_query);
        payload.push('\0');
        payload.push_str(&hashed_target);
        Some(format!("q:{}", sha256_hex(payload.as_bytes())))
    }

    /// Records an activation of `target` (path or item ID) optionally associated with `query`
    /// at UNIX timestamp `now_secs`.
    pub fn note_opened(&mut self, target: &str, query: &str, now_secs: u64) {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = if is_path_like(trimmed) {
            Self::file_key(trimmed)
        } else {
            Self::target_key(trimmed)
        };

        let prior = self.entries.get(&key).map_or(0.0, |e| {
            e.count * decay(e.last_opened_secs, now_secs, FREQUENCY_HALF_LIFE_SECS)
        });
        self.entries.insert(
            key.clone(),
            FrecencyEntry {
                count: (prior + 1.0).min(MAX_ENTRY_COUNT),
                last_opened_secs: now_secs,
            },
        );
        prune_lru(&mut self.entries, MAX_GLOBAL_ENTRIES);

        if let Some(q_key) = Self::query_affinity_key(query, &key) {
            let q_prior = self.query_entries.get(&q_key).map_or(0.0, |e| {
                e.count * decay(e.last_opened_secs, now_secs, FREQUENCY_HALF_LIFE_SECS)
            });
            self.query_entries.insert(
                q_key,
                FrecencyEntry {
                    count: (q_prior + 1.0).min(MAX_ENTRY_COUNT),
                    last_opened_secs: now_secs,
                },
            );
            prune_lru(&mut self.query_entries, MAX_QUERY_ENTRIES);
        }
    }

    /// Returns the combined integer ranking boost (`0..=26`: up to 12 global + 14 query affinity)
    /// using 14-day frequency decay and 3-day recency decay.
    pub fn boost(&self, target: &str, query: &str, now_secs: u64) -> i32 {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return 0;
        }
        let key = if is_path_like(trimmed) {
            Self::file_key(trimmed)
        } else {
            Self::target_key(trimmed)
        };

        let global_boost = match self.entries.get(&key) {
            Some(entry) => {
                let freq =
                    entry.count * decay(entry.last_opened_secs, now_secs, FREQUENCY_HALF_LIFE_SECS);
                let recency = decay(entry.last_opened_secs, now_secs, RECENCY_HALF_LIFE_SECS);
                let raw = (3.0 * (1.0 + freq).log2() + 4.0 * recency).floor() as i32;
                raw.clamp(0, MAX_GLOBAL_BOOST)
            }
            None => 0,
        };

        let query_boost = Self::query_affinity_key(query, &key)
            .and_then(|q_key| self.query_entries.get(&q_key))
            .map_or(0, |q_entry| {
                let freq = q_entry.count
                    * decay(q_entry.last_opened_secs, now_secs, FREQUENCY_HALF_LIFE_SECS);
                let recency = decay(q_entry.last_opened_secs, now_secs, RECENCY_HALF_LIFE_SECS);
                let raw = (4.0 * (1.0 + freq).log2() + 6.0 * recency).floor() as i32;
                raw.clamp(0, MAX_QUERY_BOOST)
            });

        global_boost + query_boost
    }

    /// Serializes the store to compact JSON. Guaranteed to contain zero plaintext paths or queries.
    pub fn to_json_bytes(&self) -> Result<Vec<u8>> {
        serde_json::to_vec(self).context("failed to serialize frecency store")
    }

    /// Deserializes a store from JSON, discarding any invalid/non-hashed or non-finite entries
    /// and enforcing the 512-entry LRU caps.
    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self> {
        let raw: Self =
            serde_json::from_slice(bytes).context("failed to deserialize frecency store")?;
        let mut clean = Self::new();
        for (k, v) in raw.entries {
            if (is_hashed_key(&k, "file:") || is_hashed_key(&k, "id:"))
                && v.count.is_finite()
                && v.count > 0.0
            {
                clean.entries.insert(
                    k,
                    FrecencyEntry {
                        count: v.count.min(MAX_ENTRY_COUNT),
                        last_opened_secs: v.last_opened_secs,
                    },
                );
            }
        }
        for (k, v) in raw.query_entries {
            if is_hashed_key(&k, "q:") && v.count.is_finite() && v.count > 0.0 {
                clean.query_entries.insert(
                    k,
                    FrecencyEntry {
                        count: v.count.min(MAX_ENTRY_COUNT),
                        last_opened_secs: v.last_opened_secs,
                    },
                );
            }
        }
        prune_lru(&mut clean.entries, MAX_GLOBAL_ENTRIES);
        prune_lru(&mut clean.query_entries, MAX_QUERY_ENTRIES);
        Ok(clean)
    }
}

/// Computes exponential half-life decay `2^(-age / half_life)`.
pub fn decay(last_opened_secs: u64, now_secs: u64, half_life_secs: f64) -> f64 {
    if half_life_secs <= 0.0 || !half_life_secs.is_finite() {
        return 0.0;
    }
    let age_secs = now_secs.saturating_sub(last_opened_secs) as f64;
    (-age_secs / half_life_secs).exp2()
}

fn prune_lru(map: &mut BTreeMap<String, FrecencyEntry>, capacity: usize) {
    if map.len() <= capacity {
        return;
    }
    let mut ranked: Vec<(String, u64)> = map
        .iter()
        .map(|(k, v)| (k.clone(), v.last_opened_secs))
        .collect();
    // Retain most recently opened entries; break ties deterministically by key.
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for (evict_key, _) in ranked.into_iter().skip(capacity) {
        map.remove(&evict_key);
    }
}

fn is_hashed_key(key: &str, prefix: &str) -> bool {
    let Some(hex) = key.strip_prefix(prefix) else {
        return false;
    };
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn normalize_query(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn is_path_like(raw: &str) -> bool {
    if is_hashed_key(raw, "file:") || is_hashed_key(raw, "id:") {
        return false;
    }
    let bytes = raw.as_bytes();
    raw.starts_with('/')
        || raw.starts_with(r"\\")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || (raw.contains('\\') && !raw.contains("://"))
}

fn normalize_path_or_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let bytes = trimmed.as_bytes();
    let is_windows = (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || trimmed.starts_with(r"\\")
        || (trimmed.contains('\\') && !trimmed.contains("://"));
    if is_windows {
        let slashed = trimmed.replace('/', "\\");
        let stripped = if let Some(rest) = slashed.strip_prefix(r"\\?\") {
            if let Some(unc) = rest
                .strip_prefix(r"UNC\")
                .or_else(|| rest.strip_prefix(r"unc\"))
            {
                format!(r"\\{unc}")
            } else {
                rest.to_string()
            }
        } else {
            slashed
        };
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
        return out;
    }
    trimmed.to_lowercase()
}
