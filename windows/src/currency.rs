//! Offline fallback and WinHTTP-refreshed currency exchange rates.

use crate::security::write_private_atomic;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Upstream public exchange rate JSON endpoint (HTTPS only).
pub const ENDPOINT_URL: &str = "https://open.er-api.com/v6/latest/USD";
/// Maximum allowed response payload bytes (`256 KiB`).
pub const MAX_RESPONSE_BYTES: usize = 262_144;
/// Cache staleness window (`24` hours).
pub const STALE_INTERVAL_SECS: u64 = 86_400;

const REQUIRED_CODES: [&str; 4] = ["USD", "CNY", "EUR", "JPY"];

/// Point-in-time USD-anchored currency exchange rate snapshot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurrencyRateSnapshot {
    pub base: String,
    pub rates: BTreeMap<String, f64>,
    pub updated_date: String,
    pub fetched_at_secs: u64,
    pub is_fallback: bool,
}

impl Default for CurrencyRateSnapshot {
    fn default() -> Self {
        Self::fallback()
    }
}

impl CurrencyRateSnapshot {
    /// Returns the built-in 31-currency offline fallback snapshot matching macOS Lumen.
    pub fn fallback() -> Self {
        let mut rates = BTreeMap::new();
        for (code, rate) in [
            ("USD", 1.0),
            ("CNY", 7.24),
            ("HKD", 7.78),
            ("TWD", 32.50),
            ("MOP", 8.01),
            ("JPY", 154.50),
            ("EUR", 0.95),
            ("GBP", 0.79),
            ("KRW", 1405.0),
            ("SGD", 1.34),
            ("AUD", 1.54),
            ("CAD", 1.40),
            ("CHF", 0.88),
            ("NZD", 1.70),
            ("INR", 84.40),
            ("THB", 34.60),
            ("MYR", 4.46),
            ("VND", 25380.0),
            ("PHP", 58.70),
            ("IDR", 15850.0),
            ("RUB", 100.0),
            ("BRL", 5.80),
            ("MXN", 20.30),
            ("SEK", 10.90),
            ("NOK", 11.05),
            ("DKK", 7.08),
            ("PLN", 4.10),
            ("TRY", 34.50),
            ("ZAR", 18.10),
            ("AED", 3.6725),
            ("SAR", 3.75),
        ] {
            rates.insert(code.to_string(), rate);
        }
        Self {
            base: "USD".to_string(),
            rates,
            updated_date: "Built-in".to_string(),
            fetched_at_secs: 0,
            is_fallback: true,
        }
    }

    /// Converts `amount` from `from` ISO code to `to` ISO code using `self.rates`.
    pub fn convert(&self, amount: f64, from: &str, to: &str) -> Option<f64> {
        if !amount.is_finite() {
            return None;
        }
        let from_code = from.to_ascii_uppercase();
        let to_code = to.to_ascii_uppercase();
        let from_rate = *self.rates.get(&from_code)?;
        let to_rate = *self.rates.get(&to_code)?;
        if !from_rate.is_finite() || from_rate <= 0.0 || !to_rate.is_finite() || to_rate <= 0.0 {
            return None;
        }
        let converted = (amount / from_rate) * to_rate;
        converted.is_finite().then_some(converted)
    }

    /// Returns `true` when `self` is a fallback snapshot or older than `STALE_INTERVAL_SECS`.
    pub fn is_stale_at(&self, now_secs: u64) -> bool {
        self.is_fallback || now_secs.saturating_sub(self.fetched_at_secs) >= STALE_INTERVAL_SECS
    }
}

#[derive(Deserialize)]
struct OpenErPayload {
    base_code: Option<String>,
    base: Option<String>,
    time_last_update_utc: Option<String>,
    date: Option<String>,
    rates: Option<BTreeMap<String, f64>>,
}

/// Parses and validates an `open.er-api.com` JSON response payload.
pub fn parse_open_er_json(bytes: &[u8], fetched_at_secs: u64) -> Result<CurrencyRateSnapshot> {
    ensure!(
        bytes.len() <= MAX_RESPONSE_BYTES,
        "Currency rate response exceeded 256 KiB limit."
    );
    let payload: OpenErPayload =
        serde_json::from_slice(bytes).context("Currency rate response is not valid JSON.")?;
    let raw_rates = payload
        .rates
        .context("Currency rate response is missing 'rates' object.")?;

    let mut normalized = BTreeMap::new();
    for (key, value) in raw_rates {
        if value.is_finite() && value > 0.0 {
            normalized.insert(key.to_ascii_uppercase(), value);
        }
    }

    if !has_valid_required_rates(&normalized) {
        bail!("Currency rate response is missing required baseline rates (USD/CNY/EUR/JPY).");
    }

    let base = payload
        .base_code
        .or(payload.base)
        .unwrap_or_else(|| "USD".to_string())
        .to_ascii_uppercase();
    let updated_date = parse_updated_date(
        payload
            .time_last_update_utc
            .as_deref()
            .or(payload.date.as_deref()),
        fetched_at_secs,
    );

    Ok(CurrencyRateSnapshot {
        base,
        rates: normalized,
        updated_date,
        fetched_at_secs,
        is_fallback: false,
    })
}

fn has_valid_required_rates(rates: &BTreeMap<String, f64>) -> bool {
    REQUIRED_CODES
        .iter()
        .all(|code| rates.get(*code).is_some_and(|v| v.is_finite() && *v > 0.0))
}

fn parse_updated_date(raw: Option<&str>, fallback_secs: u64) -> String {
    if let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(prefix) = text.get(..10)
            && is_yyyy_mm_dd(prefix)
        {
            return prefix.to_string();
        }
        if let Some(parsed) = parse_rfc2822_date(text) {
            return parsed;
        }
    }
    format_utc_date(fallback_secs)
}

fn is_yyyy_mm_dd(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn parse_rfc2822_date(raw: &str) -> Option<String> {
    // Handles e.g. "Mon, 02 Dec 2026 00:00:01 +0000" or "02 Dec 2026 00:00:01 +0000".
    let after_comma = raw.split_once(',').map_or(raw, |(_, rest)| rest).trim();
    let mut parts = after_comma.split_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month_str = parts.next()?;
    let year: u32 = parts.next()?.parse().ok()?;
    let month = match month_str.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    if !(1..=31).contains(&day) || !(1970..=9999).contains(&year) {
        return None;
    }
    Some(format!("{year:04}-{month:02}-{day:02}"))
}

fn format_utc_date(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    format!("{year:04}-{m:02}-{d:02}")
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
    /// Returns the default cache file path (`%LOCALAPPDATA%\Lumen\currency-rates.json` on Windows).
    pub fn default_cache_path() -> PathBuf {
        #[cfg(windows)]
        {
            if let Some(dir) = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                return dir.join("Lumen").join("currency-rates.json");
            }
            if let Some(profile) = std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                return profile
                    .join("AppData")
                    .join("Local")
                    .join("Lumen")
                    .join("currency-rates.json");
            }
        }
        let base = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(".lumen").join("currency-rates.json")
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

#[cfg(windows)]
fn fetch_url_bytes(url: &str) -> Result<Vec<u8>> {
    use windows::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE,
        WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse,
        WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    };
    use windows_core::PCWSTR;

    struct WinHttpHandle(*mut core::ffi::c_void);
    impl Drop for WinHttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let rest = url
        .strip_prefix("https://")
        .context("currency endpoint must use HTTPS")?;
    let (host, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };

    let agent_w = to_wide("Lumen/0.9");
    let session = unsafe {
        WinHttpOpen(
            PCWSTR::from_raw(agent_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    ensure!(!session.is_null(), "WinHttpOpen failed");
    let _session_guard = WinHttpHandle(session);
    unsafe { WinHttpSetTimeouts(session, 5_000, 5_000, 10_000, 10_000) }
        .context("WinHttpSetTimeouts failed")?;

    let host_w = to_wide(host);
    let conn = unsafe { WinHttpConnect(session, PCWSTR::from_raw(host_w.as_ptr()), 443, 0) };
    ensure!(!conn.is_null(), "WinHttpConnect failed");
    let _conn_guard = WinHttpHandle(conn);

    let verb_w = to_wide("GET");
    let path_w = to_wide(path);
    let req = unsafe {
        WinHttpOpenRequest(
            conn,
            PCWSTR::from_raw(verb_w.as_ptr()),
            PCWSTR::from_raw(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    };
    ensure!(!req.is_null(), "WinHttpOpenRequest failed");
    let _req_guard = WinHttpHandle(req);

    let disable_redirects = WINHTTP_DISABLE_REDIRECTS.to_le_bytes();
    unsafe {
        WinHttpSetOption(
            Some(req),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&disable_redirects),
        )
    }
    .context("WinHttpSetOption(WINHTTP_DISABLE_REDIRECTS) failed")?;

    unsafe { WinHttpSendRequest(req, None, None, 0, 0, 0) }.context("WinHttpSendRequest failed")?;
    unsafe { WinHttpReceiveResponse(req, std::ptr::null_mut()) }
        .context("WinHttpReceiveResponse failed")?;

    let mut status: u32 = 0;
    let mut status_len = std::mem::size_of::<u32>() as u32;
    let mut index: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut status_len,
            &mut index,
        )
    }
    .context("WinHttpQueryHeaders(STATUS_CODE) failed")?;
    ensure!(
        (200..300).contains(&status),
        "Currency rate server returned HTTP {status}."
    );

    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let mut avail: u32 = 0;
        unsafe { WinHttpQueryDataAvailable(req, &mut avail) }
            .context("WinHttpQueryDataAvailable failed")?;
        if avail == 0 {
            break;
        }
        let to_read = (avail as usize).min(buf.len()) as u32;
        let mut read: u32 = 0;
        unsafe { WinHttpReadData(req, buf.as_mut_ptr().cast(), to_read, &mut read) }
            .context("WinHttpReadData failed")?;
        if read == 0 {
            break;
        }
        ensure!(
            out.len() + read as usize <= MAX_RESPONSE_BYTES,
            "Currency rate response exceeded 256 KiB limit."
        );
        out.extend_from_slice(&buf[..read as usize]);
    }
    Ok(out)
}

#[cfg(not(windows))]
fn fetch_url_bytes(_url: &str) -> Result<Vec<u8>> {
    bail!("WinHTTP currency refresh is only supported on Windows")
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
