//! Offline fallback and WinHTTP-refreshed currency exchange rates.
//!
//! Delegates snapshot parsing and 31-currency math to [`lumen_domain::calc`] and
//! HTTPS transport to [`crate::winhttp`].

use crate::winhttp::{WinHttpTimeouts, get_https_bytes};
use anyhow::Result;
use lumen_win_foundation::security::write_private_atomic;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

pub use lumen_domain::calc::{
    CURRENCY_ENDPOINT_URL as ENDPOINT_URL, CURRENCY_STALE_INTERVAL_SECS as STALE_INTERVAL_SECS,
    CurrencyRateSnapshot, MAX_CURRENCY_RESPONSE_BYTES as MAX_RESPONSE_BYTES, parse_open_er_json,
};

const REQUIRED_CODES: [&str; 4] = ["USD", "CNY", "EUR", "JPY"];

fn has_valid_required_rates(rates: &BTreeMap<String, f64>) -> bool {
    REQUIRED_CODES
        .iter()
        .all(|code| rates.get(*code).is_some_and(|v| v.is_finite() && *v > 0.0))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Persistent currency exchange rate cache (`%LOCALAPPDATA%\Lumen\currency-rates.json`).
#[derive(Clone, Debug)]
pub struct CurrencyRateStore {
    cache_path: PathBuf,
    snapshot: CurrencyRateSnapshot,
    auto_refresh: bool,
    last_error: Option<String>,
}

impl CurrencyRateStore {
    /// Returns the default cache file path (portable or per-user).
    pub fn default_cache_path() -> PathBuf {
        lumen_win_foundation::paths::lumen_data_dir().join("currency-rates.json")
    }

    /// Loads cached exchange rates from the default path or falls back to built-in 31 rates.
    pub fn load_default() -> Self {
        Self::load(Self::default_cache_path(), true)
    }

    /// Loads cached exchange rates from `cache_path`, falling back to built-in rates on miss/error.
    pub fn load(cache_path: PathBuf, auto_refresh: bool) -> Self {
        let snapshot =
            load_cached_snapshot(&cache_path).unwrap_or_else(CurrencyRateSnapshot::fallback);
        Self {
            cache_path,
            snapshot,
            auto_refresh,
            last_error: None,
        }
    }

    pub fn cache_path(&self) -> &Path {
        &self.cache_path
    }

    pub fn snapshot(&self) -> &CurrencyRateSnapshot {
        &self.snapshot
    }

    pub fn updated_at(&self) -> Option<u64> {
        (!self.snapshot.is_fallback).then_some(self.snapshot.fetched_at_secs)
    }

    pub fn auto_refresh(&self) -> bool {
        self.auto_refresh
    }

    pub fn set_auto_refresh(&mut self, enabled: bool) {
        self.auto_refresh = enabled;
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn is_stale(&self) -> bool {
        self.snapshot.is_stale_at(now_unix_secs())
    }

    /// Fetches fresh rates from `ENDPOINT_URL`, validates them, and persists atomically.
    pub fn refresh_now(&mut self) -> Result<&CurrencyRateSnapshot> {
        self.refresh_with_fetcher(fetch_url_bytes)
    }

    /// Refreshes rates only when `auto_refresh` is enabled and the cached snapshot is stale (>= 24h).
    pub fn refresh_if_stale(&mut self) -> Result<bool> {
        if !self.auto_refresh || !self.is_stale() {
            return Ok(false);
        }
        self.refresh_now()?;
        Ok(true)
    }

    /// Refreshes using a custom byte fetcher (enabling deterministic offline unit tests).
    pub fn refresh_with_fetcher<F>(&mut self, fetcher: F) -> Result<&CurrencyRateSnapshot>
    where
        F: FnOnce(&str) -> Result<Vec<u8>>,
    {
        let fetched_at = now_unix_secs();
        let outcome = (|| -> Result<CurrencyRateSnapshot> {
            let raw = fetcher(ENDPOINT_URL)?;
            let parsed = parse_open_er_json(&raw, fetched_at)?;
            write_cached_snapshot(&parsed, &self.cache_path)?;
            Ok(parsed)
        })();

        match outcome {
            Ok(parsed) => {
                self.snapshot = parsed;
                self.last_error = None;
                Ok(&self.snapshot)
            }
            Err(err) => {
                self.last_error = Some(err.to_string());
                Err(err)
            }
        }
    }
}

fn load_cached_snapshot(path: &Path) -> Option<CurrencyRateSnapshot> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_RESPONSE_BYTES as u64 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    if bytes.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    let decoded: CurrencyRateSnapshot = serde_json::from_slice(&bytes).ok()?;
    if !has_valid_required_rates(&decoded.rates) {
        return None;
    }
    Some(decoded)
}

fn write_cached_snapshot(snapshot: &CurrencyRateSnapshot, path: &Path) -> Result<()> {
    let mut payload = serde_json::to_vec_pretty(snapshot)?;
    payload.push(b'\n');
    write_private_atomic(path, &payload)
}

fn fetch_url_bytes(url: &str) -> Result<Vec<u8>> {
    let cancel = AtomicBool::new(false);
    let timeouts = WinHttpTimeouts {
        resolve_ms: 5_000,
        connect_ms: 5_000,
        send_ms: 10_000,
        receive_ms: 10_000,
    };
    get_https_bytes(url, MAX_RESPONSE_BYTES, "Lumen/0.10", timeouts, &cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "lumen-win-currency-{label}-{}-{nanos}",
                std::process::id()
            ))
            .join("currency-rates.json")
    }

    #[test]
    fn fallback_snapshot_contains_all_31_currencies_and_converts() {
        let snap = CurrencyRateSnapshot::fallback();
        assert_eq!(snap.rates.len(), 31);
        assert!(snap.is_fallback);
        assert!(snap.is_stale_at(1_760_000_000));
        assert!((snap.convert(100.0, "USD", "CNY").unwrap() - 724.0).abs() < 1e-6);
        assert!((snap.convert(100.0, "eur", "usd").unwrap() - (100.0 / 0.95)).abs() < 1e-6);
        assert!(snap.convert(100.0, "USD", "ZZZ").is_none());
        assert!(snap.convert(f64::NAN, "USD", "CNY").is_none());
    }

    #[test]
    fn parse_open_er_json_validates_payload_limits_and_required_codes() {
        let valid = br#"{
            "result": "success",
            "base_code": "USD",
            "time_last_update_utc": "Wed, 02 Dec 2026 00:00:01 +0000",
            "rates": { "USD": 1, "cny": 7.31, "EUR": 0.92, "JPY": 150.5, "BAD": -1.0 }
        }"#;
        let parsed = parse_open_er_json(valid, 1_760_000_000).expect("valid open.er JSON");
        assert_eq!(parsed.base, "USD");
        assert_eq!(parsed.updated_date, "2026-12-02");
        assert!(!parsed.is_fallback);
        assert_eq!(parsed.rates.get("CNY").copied(), Some(7.31));
        assert!(!parsed.rates.contains_key("BAD"));
        assert!(!parsed.is_stale_at(1_760_000_000 + 3_600));
        assert!(parsed.is_stale_at(1_760_000_000 + STALE_INTERVAL_SECS));

        // Missing required JPY must error.
        let missing = br#"{"base_code":"USD","rates":{"USD":1,"CNY":7.2,"EUR":0.9}}"#;
        assert!(parse_open_er_json(missing, 100).is_err());

        // Oversized > 256 KiB payload must error.
        let oversized = vec![b' '; MAX_RESPONSE_BYTES + 1];
        assert!(parse_open_er_json(&oversized, 100).is_err());

        // Invalid JSON must error.
        assert!(parse_open_er_json(b"{not-json", 100).is_err());
    }

    #[test]
    fn store_persists_atomically_and_reloads_fresh_cache() {
        let path = unique_temp_path("persist");
        let mut store = CurrencyRateStore::load(path.clone(), true);
        assert!(store.snapshot().is_fallback);
        assert!(store.is_stale());

        let payload = br#"{
            "base_code": "USD",
            "date": "2026-12-02",
            "rates": { "USD": 1.0, "CNY": 7.18, "EUR": 0.94, "JPY": 152.0 }
        }"#;
        store
            .refresh_with_fetcher(|url| {
                assert_eq!(url, ENDPOINT_URL);
                Ok(payload.to_vec())
            })
            .expect("refresh succeeds");
        assert!(!store.snapshot().is_fallback);
        assert_eq!(store.snapshot().updated_date, "2026-12-02");
        assert_eq!(store.snapshot().rates.get("CNY").copied(), Some(7.18));
        assert!(!store.is_stale());

        // Reloading from disk recovers cached snapshot and skips stale refresh.
        let mut reloaded = CurrencyRateStore::load(path.clone(), true);
        assert!(!reloaded.snapshot().is_fallback);
        assert_eq!(reloaded.snapshot().rates.get("CNY").copied(), Some(7.18));
        assert!(
            !reloaded
                .refresh_if_stale()
                .expect("fresh cache skips fetch")
        );

        if let Some(parent) = path.parent() {
            let _ = fs::remove_dir_all(parent);
        }
    }
}
