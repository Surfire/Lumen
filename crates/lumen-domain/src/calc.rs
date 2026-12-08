//! Unified inline calculator, unit converter (including `℃`/`℉`, fullwidth ASCII,
//! and plural units), and 31-currency exchange evaluator upholding `INV-75`.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

/// Upstream public exchange rate JSON endpoint (HTTPS only).
pub const CURRENCY_ENDPOINT_URL: &str = "https://open.er-api.com/v6/latest/USD";
/// Maximum allowed currency response payload bytes (`256 KiB`).
pub const MAX_CURRENCY_RESPONSE_BYTES: usize = 262_144;
/// Cache staleness window (`24` hours).
pub const CURRENCY_STALE_INTERVAL_SECS: u64 = 86_400;

const REQUIRED_CURRENCY_CODES: [&str; 4] = ["USD", "CNY", "EUR", "JPY"];
const AMBIGUOUS_YEN_TOKEN: &str = "¥";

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
    /// Returns the built-in 31-currency offline fallback snapshot shared across macOS & Windows.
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

    /// Converts `amount` from `from` ISO code to `to` ISO code, upholding `INV-75` (finite-only).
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

    /// Returns `true` when `self` is fallback or older than [`CURRENCY_STALE_INTERVAL_SECS`].
    pub fn is_stale_at(&self, now_secs: u64) -> bool {
        self.is_fallback
            || now_secs.saturating_sub(self.fetched_at_secs) >= CURRENCY_STALE_INTERVAL_SECS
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
        bytes.len() <= MAX_CURRENCY_RESPONSE_BYTES,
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

    if !REQUIRED_CURRENCY_CODES.iter().all(|code| {
        normalized
            .get(*code)
            .is_some_and(|v| v.is_finite() && *v > 0.0)
    }) {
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

fn parse_updated_date(raw: Option<&str>, fallback_secs: u64) -> String {
    if let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(prefix) = text.get(..10)
            && is_iso_date(prefix)
        {
            return prefix.to_string();
        }
        if let Some(parsed) = parse_rfc2822_date(text) {
            return parsed;
        }
    }
    format_utc_date(fallback_secs)
}

fn parse_rfc2822_date(raw: &str) -> Option<String> {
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

/// Configuration for [`evaluate_with_options`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalcOptions {
    /// Default target ISO currency for bare queries like `"100 usd"` or `"$100"`.
    pub default_target_currency: String,
    /// Secondary target ISO currency used when the source already matches `default_target_currency`.
    pub secondary_target_currency: String,
    /// When `true`, renders built-in rate source tag as `"内置汇率"` instead of `"Built-in"`.
    pub prefer_chinese: bool,
}

impl Default for CalcOptions {
    fn default() -> Self {
        Self {
            default_target_currency: "CNY".to_string(),
            secondary_target_currency: "USD".to_string(),
            prefer_chinese: false,
        }
    }
}

/// Evaluated arithmetic, unit conversion, or currency conversion result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalcResult {
    pub display: String,
    pub copy_value: String,
    pub detail: Option<String>,
}

/// Evaluates an arithmetic expression, unit conversion, or currency conversion using built-in rates.
pub fn evaluate(query: &str) -> Option<CalcResult> {
    evaluate_with_options(
        query,
        &CurrencyRateSnapshot::fallback(),
        &CalcOptions::default(),
    )
}

/// Evaluates an arithmetic expression, unit conversion, or currency conversion against `snapshot`.
pub fn evaluate_with_rates(input: &str, snapshot: &CurrencyRateSnapshot) -> Option<CalcResult> {
    evaluate_with_options(input, snapshot, &CalcOptions::default())
}

/// Evaluates an arithmetic expression, unit conversion, or currency conversion with full options.
pub fn evaluate_with_options(
    input: &str,
    snapshot: &CurrencyRateSnapshot,
    options: &CalcOptions,
) -> Option<CalcResult> {
    let expression = normalize_input(input);
    let trimmed = expression.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }

    if let Some(conversion) = convert_unit(trimmed) {
        return Some(conversion);
    }

    if let Some(currency) = convert_currency(trimmed, snapshot, options) {
        return Some(currency);
    }

    let (explicit, body) = match trimmed.strip_prefix('=') {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };

    if !explicit && is_iso_date(trimmed) {
        return None;
    }

    let chars: Vec<char> = body.chars().collect();
    let mut parser = Parser::new(&chars);
    let value = parser.sum()?;
    if !parser.finished() || (!explicit && !parser.calculated) {
        return None;
    }

    let (display, copy_value) = format_number(value)?;
    Some(CalcResult {
        display,
        copy_value,
        detail: None,
    })
}

fn normalize_input(query: &str) -> String {
    // Apply Unicode NFKC (handles ℃ -> °C, ℉ -> °F, fullwidth ASCII, compatibility forms)
    // and then normalize math operators and fullwidth/ideographic spaces explicitly.
    let mut out = String::with_capacity(query.len());
    for ch in query.nfkc() {
        match ch {
            '×' => out.push('*'),
            '÷' => out.push('/'),
            '−' => out.push('-'),
            '℃' => out.push_str("°C"),
            '℉' => out.push_str("°F"),
            '\u{3000}' => out.push(' '),
            '\u{FF01}'..='\u{FF5E}' => {
                let ascii = (ch as u32 - 0xFF01 + 0x21) as u8 as char;
                out.push(ascii);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

#[derive(Clone, Copy)]
struct UnitDef {
    dimension: &'static str,
    symbol: &'static str,
    factor: f64,
    offset: f64,
}

impl UnitDef {
    const fn linear(dimension: &'static str, symbol: &'static str, factor: f64) -> Self {
        Self {
            dimension,
            symbol,
            factor,
            offset: 0.0,
        }
    }

    const fn affine(
        dimension: &'static str,
        symbol: &'static str,
        factor: f64,
        offset: f64,
    ) -> Self {
        Self {
            dimension,
            symbol,
            factor,
            offset,
        }
    }
}

fn lookup_unit(token: &str) -> Option<UnitDef> {
    let key = token.to_lowercase();
    let unit = match key.as_str() {
        // Length (base: meter)
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" | "公里" | "千米" => {
            UnitDef::linear("length", "km", 1_000.0)
        }
        "m" | "meter" | "meters" | "metre" | "metres" | "米" => {
            UnitDef::linear("length", "m", 1.0)
        }
        "cm" | "centimeter" | "centimeters" | "厘米" => UnitDef::linear("length", "cm", 0.01),
        "mm" | "millimeter" | "millimeters" | "毫米" => UnitDef::linear("length", "mm", 0.001),
        "mi" | "mile" | "miles" | "英里" => UnitDef::linear("length", "mi", 1609.344),
        "ft" | "feet" | "foot" | "英尺" => UnitDef::linear("length", "ft", 0.3048),
        "in" | "inch" | "inches" | "英寸" => UnitDef::linear("length", "in", 0.0254),
        // Mass (base: kilogram)
        "kg" | "kilogram" | "kilograms" | "公斤" | "千克" => UnitDef::linear("mass", "kg", 1.0),
        "g" | "gram" | "grams" | "克" => UnitDef::linear("mass", "g", 0.001),
        "mg" | "milligram" | "milligrams" | "毫克" => UnitDef::linear("mass", "mg", 0.000_001),
        "lb" | "lbs" | "pound" | "pounds" | "磅" => UnitDef::linear("mass", "lb", 0.453_592_37),
        "oz" | "ounce" | "ounces" | "盎司" => UnitDef::linear("mass", "oz", 0.028_349_523_125),
        // Volume (base: liter)
        "l" | "升" | "liter" | "litre" | "liters" | "litres" => {
            UnitDef::linear("volume", "L", 1.0)
        }
        "ml" | "milliliter" | "milliliters" | "毫升" => UnitDef::linear("volume", "mL", 0.001),
        "gal" | "gallon" | "gallons" | "usgal" | "us gal" | "美制加仑" => {
            UnitDef::linear("volume", "US gal", 3.785_411_784)
        }
        // Time (base: second)
        "s" | "sec" | "secs" | "second" | "seconds" | "秒" => UnitDef::linear("time", "s", 1.0),
        "min" | "mins" | "minute" | "minutes" | "分钟" => UnitDef::linear("time", "min", 60.0),
        "h" | "hr" | "hrs" | "hour" | "hours" | "小时" => UnitDef::linear("time", "h", 3_600.0),
        // Temperature (base: Kelvin)
        "c" | "°c" | "celsius" | "摄氏度" => UnitDef::affine("temperature", "°C", 1.0, 273.15),
        "f" | "°f" | "fahrenheit" | "华氏度" => {
            UnitDef::affine("temperature", "°F", 5.0 / 9.0, 255.372_222_222_222_2)
        }
        "k" | "kelvin" | "开尔文" => UnitDef::linear("temperature", "K", 1.0),
        _ => return None,
    };
    Some(unit)
}

fn convert_unit(input: &str) -> Option<CalcResult> {
    let chars: Vec<char> = input.chars().collect();
    let mut pos = 0usize;

    let mut num_parser = Parser::new(&chars);
    let mut sign = 1.0_f64;
    if let Some(&first) = chars.get(pos)
        && (first == '+' || first == '-')
    {
        if first == '-' {
            sign = -1.0;
        }
        pos += 1;
        num_parser.offset = pos;
    }
    let unsigned = num_parser.parse_number()?;
    let amount = sign * unsigned;
    if !amount.is_finite() {
        return None;
    }
    pos = num_parser.offset;

    while pos < chars.len() && chars[pos].is_whitespace() {
        pos += 1;
    }
    let rest: String = chars[pos..].iter().collect();
    let (from_tok, to_tok) = split_unit_conversion(&rest)?;

    let from = lookup_unit(from_tok)?;
    let to = lookup_unit(to_tok)?;
    if from.dimension != to.dimension {
        return None;
    }

    let raw = (amount * from.factor + from.offset - to.offset) / to.factor;
    if !raw.is_finite() {
        return None;
    }
    let snapped = if from.dimension == "temperature" && raw.abs() < 1e-10 {
        0.0
    } else {
        raw
    };
    let (display_num, copy_num) = format_number(snapped)?;
    Some(CalcResult {
        display: format!("{display_num} {}", to.symbol),
        copy_value: format!("{copy_num} {}", to.symbol),
        detail: None,
    })
}

fn is_unit_char(ch: char) -> bool {
    ch.is_alphabetic() || ch == '°' || ch == ' '
}

fn is_word_boundary_char(ch: char) -> bool {
    !(ch.is_alphanumeric() || ch == '_')
}

fn split_unit_conversion(rest: &str) -> Option<(&str, &str)> {
    for connector in ["转换为", "转成", "到"] {
        if let Some(idx) = rest.find(connector) {
            let left = rest[..idx].trim();
            let right = rest[idx + connector.len()..].trim();
            if !left.is_empty()
                && !right.is_empty()
                && left.chars().all(is_unit_char)
                && right.chars().all(is_unit_char)
            {
                return Some((left, right));
            }
        }
    }

    for (idx, _) in rest.char_indices() {
        for conn in ["to", "in"] {
            let Some(slice) = rest.get(idx..idx + conn.len()) else {
                continue;
            };
            if !slice.eq_ignore_ascii_case(conn) {
                continue;
            }
            let prev_ok = rest[..idx]
                .chars()
                .next_back()
                .is_some_and(is_word_boundary_char);
            let next_ok = rest[idx + conn.len()..]
                .chars()
                .next()
                .is_some_and(is_word_boundary_char);
            if !prev_ok || !next_ok {
                continue;
            }
            let left = rest[..idx].trim();
            let right = rest[idx + conn.len()..].trim();
            if !left.is_empty()
                && !right.is_empty()
                && left.chars().all(is_unit_char)
                && right.chars().all(is_unit_char)
            {
                return Some((left, right));
            }
        }
    }
    None
}

struct CurrencyTables {
    aliases: HashMap<String, &'static str>,
    sorted_aliases: Vec<String>,
}

fn currency_tables() -> &'static CurrencyTables {
    static TABLES: OnceLock<CurrencyTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let definitions: [(&'static str, &[&'static str]); 32] = [
            (
                "USD",
                &[
                    "usd",
                    "us$",
                    "$",
                    "dollar",
                    "dollars",
                    "us dollar",
                    "us dollars",
                    "美元",
                    "美金",
                    "美刀",
                ],
            ),
            (
                "CNY",
                &[
                    "cny",
                    "rmb",
                    "cnh",
                    "cn¥",
                    "rmb¥",
                    "人民币",
                    "人民币元",
                    "元",
                    "块",
                    "圆",
                ],
            ),
            ("HKD", &["hkd", "hk$", "港币", "港元", "港纸"]),
            ("TWD", &["twd", "ntd", "nt$", "新台币", "台币"]),
            ("MOP", &["mop", "mop$", "澳门元", "澳门币", "葡币"]),
            ("JPY", &["jpy", "jp¥", "yen", "日元", "日币", "円"]),
            ("EUR", &["eur", "€", "euro", "euros", "欧元"]),
            ("GBP", &["gbp", "£", "pound", "pounds", "sterling", "英镑"]),
            ("KRW", &["krw", "₩", "won", "韩元", "韩币"]),
            ("SGD", &["sgd", "s$", "sg$", "新币", "新加坡元", "新加坡币"]),
            ("AUD", &["aud", "a$", "au$", "澳元", "澳币", "澳大利亚元"]),
            ("CAD", &["cad", "c$", "ca$", "加元", "加币", "加拿大元"]),
            ("CHF", &["chf", "瑞郎", "瑞士法郎"]),
            ("NZD", &["nzd", "nz$", "纽币", "纽元", "新西兰元"]),
            ("INR", &["inr", "₹", "rupee", "rupees", "卢比", "印度卢比"]),
            ("THB", &["thb", "฿", "baht", "泰铢", "泰币"]),
            (
                "MYR",
                &["myr", "rm", "ringgit", "马币", "林吉特", "马来西亚林吉特"],
            ),
            ("VND", &["vnd", "₫", "dong", "越南盾"]),
            ("PHP", &["php", "₱", "菲律宾比索", "菲币"]),
            ("IDR", &["idr", "rp", "印尼盾", "印尼卢比"]),
            (
                "RUB",
                &["rub", "₽", "ruble", "rubles", "卢布", "俄罗斯卢布"],
            ),
            ("BRL", &["brl", "r$", "雷亚尔", "巴西雷亚尔"]),
            ("MXN", &["mxn", "mex$", "墨西哥比索"]),
            ("SEK", &["sek", "瑞典克朗"]),
            ("NOK", &["nok", "挪威克朗"]),
            ("DKK", &["dkk", "丹麦克朗"]),
            ("PLN", &["pln", "zł", "兹罗提", "波兰兹罗提"]),
            ("TRY", &["try", "₺", "lira", "里拉", "土耳其里拉"]),
            ("ZAR", &["zar", "南非兰特", "兰特"]),
            ("AED", &["aed", "迪拉姆", "阿联酋迪拉姆"]),
            ("SAR", &["sar", "里亚尔", "沙特里亚尔"]),
            (AMBIGUOUS_YEN_TOKEN, &["¥", "￥"]),
        ];

        let mut aliases = HashMap::new();
        for (code, names) in definitions {
            for name in names {
                aliases.insert(name.to_lowercase(), code);
            }
        }
        let mut sorted_aliases: Vec<String> = aliases.keys().cloned().collect();
        sorted_aliases.sort_by(|lhs, rhs| rhs.len().cmp(&lhs.len()).then_with(|| lhs.cmp(rhs)));
        CurrencyTables {
            aliases,
            sorted_aliases,
        }
    })
}

const PREFIX_CURRENCY_SYMBOLS: &[&str] = &[
    "mop$", "mex$", "rmb¥", "us$", "hk$", "nt$", "sg$", "au$", "ca$", "nz$", "cn¥", "jp¥", "s$",
    "a$", "c$", "r$", "$", "€", "£", "¥", "￥", "₩", "฿", "₹", "₫", "₱", "₽", "₺",
];

const CURRENCY_CONNECTORS: &[&str] = &[
    "等于多少",
    "是多少",
    "合多少",
    "兑换为",
    "兑换成",
    "换算成",
    "转换为",
    "等于",
    "兑换",
    "换成",
    "换算",
    "转成",
    "转换",
    "转为",
    "折合",
    "into",
    "to",
    "in",
    "as",
    "->",
    "=>",
    "→",
    "=",
    "换",
    "转",
    "兑",
    "到",
    "成",
];

fn starts_with_prefix_boundary(text: &str, lower: &str, token: &str) -> Option<(usize, bool)> {
    if !lower.starts_with(token) {
        return None;
    }
    let end_idx = if token.is_ascii() {
        token.len()
    } else {
        let char_count = token.chars().count();
        text.char_indices()
            .nth(char_count)
            .map_or(text.len(), |(idx, _)| idx)
    };
    let tail = text.get(end_idx..)?;
    if let Some(last) = token.chars().next_back()
        && last.is_ascii_alphanumeric()
        && tail
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric())
    {
        return None;
    }
    let had_space = tail.chars().next().is_some_and(char::is_whitespace);
    Some((end_idx, had_space))
}

fn match_leading_currency_alias(text: &str) -> Option<(&'static str, &str, bool)> {
    let tables = currency_tables();
    let lower = text.to_lowercase();
    for alias in &tables.sorted_aliases {
        if let Some((end_idx, had_space)) = starts_with_prefix_boundary(text, &lower, alias) {
            let rest = text[end_idx..].trim_start();
            let code = *tables.aliases.get(alias.as_str())?;
            return Some((code, rest, had_space));
        }
    }
    None
}

fn strip_currency_connector(text: &str) -> (bool, &str) {
    let trimmed = text.trim();
    let lower = trimmed.to_lowercase();
    for &connector in CURRENCY_CONNECTORS {
        if let Some((end_idx, _)) = starts_with_prefix_boundary(trimmed, &lower, connector) {
            let mut rest = trimmed[end_idx..].trim_start();
            for suffix in ["是多少", "多少", "?"] {
                if let Some(stripped) = rest.strip_prefix(suffix) {
                    rest = stripped.trim_start();
                }
            }
            return (true, rest);
        }
    }
    (false, trimmed)
}

fn resolve_yen_codes(from_raw: &str, to_raw: &str, full_query: &str) -> (String, String) {
    let lower = full_query.to_lowercase();
    let has_jp_clue = lower.contains("日元")
        || lower.contains("日币")
        || lower.contains("円")
        || lower.contains("jpy")
        || lower.contains("yen")
        || lower.contains("jp¥");

    let mut from = from_raw.to_string();
    let mut to = to_raw.to_string();
    if from == AMBIGUOUS_YEN_TOKEN && to == AMBIGUOUS_YEN_TOKEN {
        from = "JPY".to_string();
        to = "CNY".to_string();
    } else if from == AMBIGUOUS_YEN_TOKEN {
        from = if to == "CNY" || has_jp_clue {
            "JPY".to_string()
        } else {
            "CNY".to_string()
        };
    } else if to == AMBIGUOUS_YEN_TOKEN {
        to = if from == "CNY" || has_jp_clue {
            "JPY".to_string()
        } else {
            "CNY".to_string()
        };
    }
    (from, to)
}

fn parse_currency_amount(text: &str) -> Option<(f64, &str)> {
    let chars: Vec<char> = text.chars().collect();
    let mut parser = Parser::new(&chars);
    if chars.first() == Some(&'+') {
        parser.offset = 1;
    }
    let val = parser.parse_number()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let byte_offset: usize = chars[..parser.offset].iter().map(|c| c.len_utf8()).sum();
    Some((val, &text[byte_offset..]))
}

fn convert_currency(
    expression: &str,
    rates: &CurrencyRateSnapshot,
    options: &CalcOptions,
) -> Option<CalcResult> {
    let working_owned = expression.trim().trim_end_matches(['?', '？']).trim();
    if working_owned.is_empty() {
        return None;
    }

    let lower_working = working_owned.to_lowercase();
    let mut working = working_owned;
    let mut prefix_currency: Option<&'static str> = None;
    let tables = currency_tables();
    for &symbol in PREFIX_CURRENCY_SYMBOLS {
        if let Some((end_idx, _)) = starts_with_prefix_boundary(working, &lower_working, symbol) {
            prefix_currency = tables.aliases.get(symbol).copied();
            working = working[end_idx..].trim_start();
            break;
        }
    }

    let (amount, after_number) = parse_currency_amount(working)?;
    let trimmed_after_number = after_number.trim_start();

    let (source_code, after_source, separated_by_space) = if let Some(prefix) = prefix_currency {
        let mut src = prefix;
        let mut rest = trimmed_after_number;
        if let Some((clarified_code, clarified_rest, _)) = match_leading_currency_alias(rest)
            && !clarified_rest.is_empty()
        {
            let (had_conn, _) = strip_currency_connector(clarified_rest);
            if had_conn && (src == AMBIGUOUS_YEN_TOKEN || clarified_code == src) {
                src = clarified_code;
                rest = clarified_rest;
            }
        }
        (src, rest, false)
    } else {
        if trimmed_after_number.is_empty() {
            return None;
        }
        let (src, rest, had_space) = match_leading_currency_alias(trimmed_after_number)?;
        (src, rest, had_space)
    };

    let (from_code, to_code) = if after_source.is_empty() {
        // Bare single-currency shortcut (`100 usd`, `$100`, `100美元`, `100 cny`).
        let default_target = options.default_target_currency.to_ascii_uppercase();
        let secondary_target = options.secondary_target_currency.to_ascii_uppercase();
        if source_code == AMBIGUOUS_YEN_TOKEN {
            ("JPY".to_string(), default_target)
        } else {
            let target = if source_code == default_target {
                secondary_target
            } else {
                default_target
            };
            (source_code.to_string(), target)
        }
    } else {
        let (had_connector, target_text) = strip_currency_connector(after_source);
        if !(had_connector || prefix_currency.is_some() || separated_by_space) {
            return None;
        }
        if target_text.is_empty() {
            return None;
        }
        let target_raw = *tables.aliases.get(&target_text.to_lowercase())?;
        resolve_yen_codes(source_code, target_raw, expression)
    };

    // INV-75: Reject non-finite conversion results or unit rates.
    let converted = rates.convert(amount, &from_code, &to_code)?;
    let unit_rate = rates.convert(1.0, &from_code, &to_code)?;
    if !converted.is_finite() || !unit_rate.is_finite() {
        return None;
    }

    let (display_amt, copy_amt) = format_currency_value(converted)?;
    let formatted_rate = format_unit_rate(unit_rate)?;
    let source_tag = if rates.is_fallback {
        if options.prefer_chinese {
            "内置汇率"
        } else {
            "Built-in"
        }
    } else {
        rates.updated_date.as_str()
    };
    let detail = format!("1 {from_code} = {formatted_rate} {to_code} · {source_tag}");

    Some(CalcResult {
        display: format!("{display_amt} {to_code}"),
        copy_value: copy_amt,
        detail: Some(detail),
    })
}

fn format_currency_value(value: f64) -> Option<(String, String)> {
    if !value.is_finite() {
        return None;
    }
    let clean = if value == 0.0 { 0.0 } else { value };
    let abs_val = clean.abs();
    let plain = if abs_val == 0.0 || abs_val >= 0.01 {
        format!("{clean:.2}")
    } else {
        let lead = (-abs_val.log10()).ceil().max(2.0) as usize;
        let decimals = (lead + 3).min(8);
        let mut raw = format!("{clean:.decimals$}");
        while raw.ends_with('0') && raw.split_once('.').is_some_and(|(_, frac)| frac.len() > 2) {
            raw.pop();
        }
        raw
    };
    Some((group_thousands(&plain), plain))
}

fn format_unit_rate(rate: f64) -> Option<String> {
    if !rate.is_finite() {
        return None;
    }
    let abs_rate = rate.abs();
    let mut raw = if abs_rate >= 100.0 {
        format!("{rate:.2}")
    } else if abs_rate >= 0.01 {
        format!("{rate:.4}")
    } else if abs_rate > 0.0 {
        let lead = (-abs_rate.log10()).ceil().max(2.0) as usize;
        let decimals = (lead + 3).min(8);
        format!("{rate:.decimals$}")
    } else {
        return Some("0".to_string());
    };
    if raw.contains('.') {
        while raw.ends_with('0') {
            raw.pop();
        }
        if raw.ends_with('.') {
            raw.pop();
        }
    }
    Some(group_thousands(&raw))
}

fn format_number(value: f64) -> Option<(String, String)> {
    if !value.is_finite() {
        return None;
    }
    let clean = if value == 0.0 { 0.0 } else { value };
    let plain = format_g12(clean);
    Some((group_thousands(&plain), plain))
}

/// Formats finite `f64` matching C/POSIX `%.12g` (12 significant digits).
fn format_g12(value: f64) -> String {
    if value == 0.0 {
        return "0".to_string();
    }
    let negative = value < 0.0;
    let abs_val = value.abs();

    let sci = format!("{abs_val:.11e}");
    let (mantissa, exp_str) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp_str.parse().unwrap_or(0);

    let mut digits: Vec<u8> = mantissa.bytes().filter(|b| b.is_ascii_digit()).collect();
    while digits.last() == Some(&b'0') && digits.len() > 1 {
        digits.pop();
    }

    let mut out = String::new();
    if negative {
        out.push('-');
    }

    if (-4..12).contains(&exp) {
        if exp < 0 {
            out.push_str("0.");
            for _ in 0..((-exp - 1) as usize) {
                out.push('0');
            }
            for d in &digits {
                out.push(*d as char);
            }
        } else {
            let int_digits = (exp + 1) as usize;
            if digits.len() <= int_digits {
                for d in &digits {
                    out.push(*d as char);
                }
                for _ in 0..(int_digits - digits.len()) {
                    out.push('0');
                }
            } else {
                for d in &digits[..int_digits] {
                    out.push(*d as char);
                }
                out.push('.');
                for d in &digits[int_digits..] {
                    out.push(*d as char);
                }
            }
        }
    } else {
        out.push(digits[0] as char);
        if digits.len() > 1 {
            out.push('.');
            for d in &digits[1..] {
                out.push(*d as char);
            }
        }
        if exp >= 0 {
            out.push_str(&format!("e+{exp:02}"));
        } else {
            out.push_str(&format!("e-{:02}", -exp));
        }
    }
    out
}

fn group_thousands(plain: &str) -> String {
    if plain.contains('e') || plain.contains('E') {
        return plain.to_string();
    }
    let (negative, unsigned) = match plain.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, plain),
    };
    let (integer, fraction) = match unsigned.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (unsigned, None),
    };
    if integer.len() <= 3 {
        return plain.to_string();
    }
    let mut grouped = String::with_capacity(plain.len() + (integer.len() - 1) / 3);
    if negative {
        grouped.push('-');
    }
    for (idx, ch) in integer.chars().enumerate() {
        if idx > 0 && (integer.len() - idx).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    if let Some(frac) = fraction {
        grouped.push('.');
        grouped.push_str(frac);
    }
    grouped
}

struct Parser<'a> {
    input: &'a [char],
    offset: usize,
    calculated: bool,
}

impl<'a> Parser<'a> {
    fn new(input: &'a [char]) -> Self {
        Self {
            input,
            offset: 0,
            calculated: false,
        }
    }

    fn finished(&self) -> bool {
        self.input[self.offset..].iter().all(|c| c.is_whitespace())
    }

    fn peek(&mut self) -> Option<char> {
        while self.offset < self.input.len() && self.input[self.offset].is_whitespace() {
            self.offset += 1;
        }
        self.input.get(self.offset).copied()
    }

    fn sum(&mut self) -> Option<f64> {
        let mut left = self.product()?;
        while let Some(op @ ('+' | '-')) = self.peek() {
            self.offset += 1;
            let right = self.product()?;
            self.calculated = true;
            left = if op == '+' {
                left + right
            } else {
                left - right
            };
            if !left.is_finite() {
                return None;
            }
        }
        Some(left)
    }

    fn product(&mut self) -> Option<f64> {
        let mut left = self.unary()?;
        while let Some(op @ ('*' | '/')) = self.peek() {
            self.offset += 1;
            let right = self.unary()?;
            if op == '/' && right == 0.0 {
                return None;
            }
            self.calculated = true;
            left = if op == '*' {
                left * right
            } else {
                left / right
            };
            if !left.is_finite() {
                return None;
            }
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<f64> {
        if let Some(sign @ ('+' | '-')) = self.peek() {
            self.offset += 1;
            let val = self.unary()?;
            return Some(if sign == '-' { -val } else { val });
        }
        self.power()
    }

    fn power(&mut self) -> Option<f64> {
        let base = self.primary()?;
        if self.peek() == Some('^') {
            self.offset += 1;
            let exp = self.unary()?;
            self.calculated = true;
            let result = base.powf(exp);
            return result.is_finite().then_some(result);
        }
        Some(base)
    }

    fn primary(&mut self) -> Option<f64> {
        let mut number = if self.peek() == Some('(') {
            self.offset += 1;
            let result = self.sum()?;
            if self.peek() != Some(')') {
                return None;
            }
            self.offset += 1;
            result
        } else {
            self.parse_number()?
        };
        if self.peek() == Some('%') {
            self.offset += 1;
            self.calculated = true;
            number /= 100.0;
        }
        number.is_finite().then_some(number)
    }

    fn parse_number(&mut self) -> Option<f64> {
        let start = self.offset;
        let mut digits = String::new();
        let mut group_len = 0usize;
        while self.offset < self.input.len() && self.input[self.offset].is_ascii_digit() {
            digits.push(self.input[self.offset]);
            group_len += 1;
            self.offset += 1;
        }
        let has_int = group_len > 0;

        if self.offset < self.input.len() && self.input[self.offset] == ',' {
            if !has_int || !(1..=3).contains(&group_len) {
                return None;
            }
            while self.offset < self.input.len() && self.input[self.offset] == ',' {
                self.offset += 1;
                let mut count = 0usize;
                while self.offset < self.input.len() && self.input[self.offset].is_ascii_digit() {
                    digits.push(self.input[self.offset]);
                    count += 1;
                    self.offset += 1;
                }
                if count != 3 {
                    return None;
                }
            }
        }

        if self.offset < self.input.len() && self.input[self.offset] == '.' {
            digits.push('.');
            self.offset += 1;
            let mut frac_count = 0usize;
            while self.offset < self.input.len() && self.input[self.offset].is_ascii_digit() {
                digits.push(self.input[self.offset]);
                frac_count += 1;
                self.offset += 1;
            }
            if self.offset < self.input.len() && matches!(self.input[self.offset], ',' | '.') {
                return None;
            }
            if !has_int && frac_count == 0 {
                return None;
            }
        }

        if start == self.offset {
            return None;
        }
        let result: f64 = digits.parse().ok()?;
        result.is_finite().then_some(result)
    }
}
