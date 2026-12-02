//! Inline calculator, unit conversion, and 31-currency exchange evaluator.

use crate::currency::CurrencyRateSnapshot;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Evaluated calculation or unit conversion result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalcResult {
    pub display: String,
    pub copy_value: String,
    pub detail: Option<String>,
}

/// Evaluates an arithmetic expression, unit conversion, or currency conversion using built-in rates.
pub fn evaluate(query: &str) -> Option<CalcResult> {
    evaluate_with_rates(query, &CurrencyRateSnapshot::fallback())
}

/// Evaluates an arithmetic expression, unit conversion, or currency conversion against `snapshot`.
pub fn evaluate_with_rates(input: &str, snapshot: &CurrencyRateSnapshot) -> Option<CalcResult> {
    let expression = normalize_input(input);
    let trimmed = expression.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }

    if let Some(conversion) = convert_unit(trimmed) {
        return Some(conversion);
    }

    if let Some(currency) = convert_currency(trimmed, snapshot) {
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
    let mut out = String::with_capacity(query.len());
    for ch in query.chars() {
        match ch {
            '×' => out.push('*'),
            '÷' => out.push('/'),
            '−' => out.push('-'),
            '℃' => out.push_str("°C"),
            '℉' => out.push_str("°F"),
            '\u{3000}' => out.push(' '),
            '\u{FF01}'..='\u{FF5E}' => {
                // Fullwidth ASCII variants (digits, operators, parens, letters).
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
        "km" | "公里" | "千米" => UnitDef::linear("length", "km", 1_000.0),
        "m" | "米" => UnitDef::linear("length", "m", 1.0),
        "cm" | "厘米" => UnitDef::linear("length", "cm", 0.01),
        "mm" | "毫米" => UnitDef::linear("length", "mm", 0.001),
        "mi" | "mile" | "miles" | "英里" => UnitDef::linear("length", "mi", 1609.344),
        "ft" | "feet" | "foot" | "英尺" => UnitDef::linear("length", "ft", 0.3048),
        "in" | "inch" | "inches" | "英寸" => UnitDef::linear("length", "in", 0.0254),
        // Mass (base: kilogram)
        "kg" | "公斤" | "千克" => UnitDef::linear("mass", "kg", 1.0),
        "g" | "克" => UnitDef::linear("mass", "g", 0.001),
        "mg" | "毫克" => UnitDef::linear("mass", "mg", 0.000_001),
        "lb" | "lbs" | "pound" | "pounds" | "磅" => UnitDef::linear("mass", "lb", 0.453_592_37),
        "oz" | "ounce" | "ounces" | "盎司" => UnitDef::linear("mass", "oz", 0.028_349_523_125),
        // Volume (base: liter)
        "l" | "升" | "liter" | "litre" | "liters" | "litres" => {
            UnitDef::linear("volume", "L", 1.0)
        }
        "ml" | "毫升" => UnitDef::linear("volume", "mL", 0.001),
        "gal" | "usgal" | "us gal" | "美制加仑" => {
            UnitDef::linear("volume", "US gal", 3.785_411_784)
        }
        // Time (base: second)
        "s" | "sec" | "secs" | "second" | "seconds" | "秒" => UnitDef::linear("time", "s", 1.0),
        "min" | "mins" | "minute" | "minutes" | "分钟" => UnitDef::linear("time", "min", 60.0),
        "h" | "hr" | "hrs" | "hour" | "hours" | "小时" => UnitDef::linear("time", "h", 3_600.0),
        // Temperature (base: Kelvin)
        "c" | "°c" | "摄氏度" => UnitDef::affine("temperature", "°C", 1.0, 273.15),
        "f" | "°f" | "华氏度" => {
            UnitDef::affine("temperature", "°F", 5.0 / 9.0, 255.372_222_222_222_2)
        }
        "k" | "开尔文" => UnitDef::linear("temperature", "K", 1.0),
        _ => return None,
    };
    Some(unit)
}

fn convert_unit(input: &str) -> Option<CalcResult> {
    let chars: Vec<char> = input.chars().collect();
    let mut pos = 0usize;

    // 1. Signed number (with optional thousands grouping).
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
    pos = num_parser.offset;

    // 2. Parse <from_unit> <connector> <to_unit>.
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
    ch.is_alphabetic() || ch == '°'
}

fn is_word_boundary_char(ch: char) -> bool {
    !(ch.is_alphanumeric() || ch == '_')
}

fn split_unit_conversion(rest: &str) -> Option<(&str, &str)> {
    // Try Chinese connectors first (no whitespace required around CJK connectors).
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

    // ASCII word connectors (`to`, `in`) require word boundaries so `10 in to cm` works cleanly.
    let bytes = rest.as_bytes();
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
            // Reject ambiguity if another connector sits further right? No, only two unit fields exist.
            let _ = bytes;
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

const AMBIGUOUS_YEN_TOKEN: &str = "¥";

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

fn convert_currency(expression: &str, rates: &CurrencyRateSnapshot) -> Option<CalcResult> {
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

    let (mut source_code, mut after_source, separated_by_space) =
        if let Some(prefix) = prefix_currency {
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
        // Bare single-currency shortcut (`100 usd`, `$100`, `100 cny` / `500 rmb`).
        if source_code == AMBIGUOUS_YEN_TOKEN {
            ("JPY".to_string(), "CNY".to_string())
        } else {
            let default_to = if source_code == "CNY" { "USD" } else { "CNY" };
            (source_code.to_string(), default_to.to_string())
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
    let _ = (&mut source_code, &mut after_source);

    let converted = rates.convert(amount, &from_code, &to_code)?;
    let unit_rate = rates.convert(1.0, &from_code, &to_code)?;
    let (display_amt, copy_amt) = format_currency_value(converted);
    let formatted_rate = format_unit_rate(unit_rate);
    let source_tag = if rates.is_fallback {
        "Built-in"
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

fn format_currency_value(value: f64) -> (String, String) {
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
    (group_thousands(&plain), plain)
}

fn format_unit_rate(rate: f64) -> String {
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
        return "0".to_string();
    };
    if raw.contains('.') {
        while raw.ends_with('0') {
            raw.pop();
        }
        if raw.ends_with('.') {
            raw.pop();
        }
    }
    group_thousands(&raw)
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

    // `format!("{:.11e}", abs_val)` emits 12 significant digits accurately rounded: `<d>.<11 digits>e<exp>`.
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

    // Match printf `%g`: fixed notation when `-4 <= exp < precision (12)`.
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
    let (sign, unsigned) = match plain.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", plain),
    };
    let (integer, frac) = match unsigned.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (unsigned, None),
    };
    if integer.len() <= 3 {
        return plain.to_string();
    }
    let mut grouped = String::with_capacity(plain.len() + (integer.len() - 1) / 3);
    grouped.push_str(sign);
    for (idx, ch) in integer.bytes().enumerate() {
        if idx > 0 && (integer.len() - idx).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch as char);
    }
    if let Some(frac) = frac {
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
        while let Some(op) = self.peek().filter(|&c| c == '+' || c == '-') {
            self.offset += 1;
            let right = self.product()?;
            self.calculated = true;
            left = if op == '+' {
                left + right
            } else {
                left - right
            };
        }
        Some(left)
    }

    fn product(&mut self) -> Option<f64> {
        let mut left = self.unary()?;
        while let Some(op) = self.peek().filter(|&c| c == '*' || c == '/') {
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
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<f64> {
        if let Some(sign) = self.peek().filter(|&c| c == '+' || c == '-') {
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
            let exponent = self.unary()?;
            self.calculated = true;
            let result = base.powf(exponent);
            if !result.is_finite() {
                return None;
            }
            return Some(result);
        }
        Some(base)
    }

    fn primary(&mut self) -> Option<f64> {
        let mut number = if self.peek() == Some('(') {
            self.offset += 1;
            let inner = self.sum()?;
            if self.peek() != Some(')') {
                return None;
            }
            self.offset += 1;
            inner
        } else {
            self.parse_number()?
        };

        if self.peek() == Some('%') {
            self.offset += 1;
            self.calculated = true;
            number /= 100.0;
        }
        Some(number)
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
        let has_int_digits = group_len > 0;

        if self.offset < self.input.len() && self.input[self.offset] == ',' {
            if !has_int_digits || !(1..=3).contains(&group_len) {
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
            if self.offset < self.input.len()
                && (self.input[self.offset] == ',' || self.input[self.offset] == '.')
            {
                return None;
            }
            if !has_int_digits && frac_count == 0 {
                return None;
            }
        }

        if self.offset == start {
            return None;
        }
        let parsed: f64 = digits.parse().ok()?;
        parsed.is_finite().then_some(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_precedence_unicode_and_formatting() {
        let res = evaluate("1 + 2 * 3 - (4 / 2)^2").unwrap();
        assert_eq!(res.display, "3");
        assert_eq!(res.copy_value, "3");

        let unicode = evaluate("１２ × （３＋４） ÷ ２ − ５").unwrap();
        assert_eq!(unicode.display, "37");

        let grouped = evaluate("1,000 * 2.5").unwrap();
        assert_eq!(grouped.display, "2,500");
        assert_eq!(grouped.copy_value, "2500");

        let float_clean = evaluate("0.1 + 0.2").unwrap();
        assert_eq!(float_clean.display, "0.3");
        assert_eq!(float_clean.copy_value, "0.3");

        let percent = evaluate("200 * 15%").unwrap();
        assert_eq!(percent.display, "30");

        let standalone_pct = evaluate("50%").unwrap();
        assert_eq!(standalone_pct.display, "0.5");

        let unary = evaluate("-5 + +12").unwrap();
        assert_eq!(unary.display, "7");

        let explicit = evaluate("=42").unwrap();
        assert_eq!(explicit.display, "42");
    }

    #[test]
    fn rejects_plain_numbers_dates_division_by_zero_and_overflow() {
        assert!(evaluate("").is_none());
        assert!(evaluate("42").is_none());
        assert!(evaluate("-42").is_none());
        assert!(evaluate("2026-12-02").is_none());
        // Explicit `=` still evaluates hyphenated math.
        let explicit_date = evaluate("=2026-12-02").unwrap();
        assert_eq!(explicit_date.display, "2,012");
        assert_eq!(explicit_date.copy_value, "2012");
        assert!(evaluate("1 / 0").is_none());
        assert!(evaluate("10^400").is_none());
        assert!(evaluate("12,34 + 1").is_none());
        assert!(evaluate("1 + 2 foo").is_none());
        assert!(evaluate(&"1+".repeat(70)).is_none());
    }

    #[test]
    fn converts_length_mass_volume_time_and_temperature() {
        assert_eq!(evaluate("5 km to m").unwrap().display, "5,000 m");
        assert_eq!(evaluate("5公里转成米").unwrap().display, "5,000 m");
        assert_eq!(evaluate("1 千米 到 厘米").unwrap().display, "100,000 cm");
        assert_eq!(evaluate("10 in to cm").unwrap().display, "25.4 cm");
        assert_eq!(evaluate("100 cm in m").unwrap().display, "1 m");
        assert_eq!(evaluate("100毫米转换为米").unwrap().display, "0.1 m");
        assert_eq!(evaluate("1 mi to ft").unwrap().display, "5,280 ft");

        assert_eq!(evaluate("2 kg to g").unwrap().display, "2,000 g");
        assert_eq!(evaluate("1 公斤 到 毫克").unwrap().display, "1,000,000 mg");
        assert_eq!(evaluate("16 oz to lb").unwrap().display, "1 lb");
        assert_eq!(evaluate("1 磅 转成 盎司").unwrap().display, "16 oz");

        assert_eq!(evaluate("2.5 L to mL").unwrap().display, "2,500 mL");
        assert_eq!(
            evaluate("1 美制加仑 到 升").unwrap().display,
            "3.785411784 L"
        );
        assert_eq!(evaluate("1 gal in mL").unwrap().display, "3,785.411784 mL");

        assert_eq!(evaluate("2 h to min").unwrap().display, "120 min");
        assert_eq!(evaluate("3 分钟 到 秒").unwrap().display, "180 s");

        assert_eq!(evaluate("100 C to F").unwrap().display, "212 °F");
        assert_eq!(evaluate("32°F到°C").unwrap().display, "0 °C");
        assert_eq!(evaluate("-40 C to F").unwrap().display, "-40 °F");
        assert_eq!(evaluate("0 K to C").unwrap().display, "-273.15 °C");
        assert_eq!(
            evaluate("273.15开尔文转换为摄氏度").unwrap().display,
            "0 °C"
        );

        // Incompatible dimensions must return None.
        assert!(evaluate("10 km to kg").is_none());
        assert!(evaluate("100 C to min").is_none());
        assert!(evaluate("10 unknown to m").is_none());
    }

    #[test]
    fn converts_currencies_with_symbols_chinese_aliases_and_defaults() {
        let usd_cny = evaluate("$100 to cny").expect("$100 to cny");
        assert_eq!(usd_cny.display, "724.00 CNY");
        assert_eq!(usd_cny.copy_value, "724.00");
        assert!(
            usd_cny
                .detail
                .as_deref()
                .unwrap()
                .contains("1 USD = 7.24 CNY")
        );

        let usd_in_cny = evaluate("100 usd in cny").expect("100 usd in cny");
        assert_eq!(usd_in_cny.display, "724.00 CNY");

        let rmb_usd = evaluate("500 rmb to usd").expect("500 rmb to usd");
        assert_eq!(rmb_usd.display, "69.06 USD");
        assert_eq!(rmb_usd.copy_value, "69.06");

        let jpy_cny = evaluate("1000日元 转 人民币").expect("1000日元 转 人民币");
        assert_eq!(jpy_cny.display, "46.86 CNY");

        let bare_usd = evaluate("100 usd").expect("100 usd defaults to CNY");
        assert_eq!(bare_usd.display, "724.00 CNY");

        let bare_cny = evaluate("724 cny").expect("724 cny defaults to USD");
        assert_eq!(bare_cny.display, "100.00 USD");

        let eur_arrow = evaluate("€50 -> cny").expect("€50 -> cny");
        assert_eq!(eur_arrow.display, "381.05 CNY");

        // All 31 currencies resolve cleanly with custom live snapshots.
        let mut custom = CurrencyRateSnapshot::fallback();
        custom.is_fallback = false;
        custom.updated_date = "2026-12-02".to_string();
        custom.rates.insert("CNY".to_string(), 7.0);
        let live = evaluate_with_rates("100 usd to cny", &custom).expect("live rate");
        assert_eq!(live.display, "700.00 CNY");
        assert!(live.detail.as_deref().unwrap().ends_with("2026-12-02"));

        for code in custom.rates.keys() {
            let target = if code == "CNY" { "USD" } else { "CNY" };
            let query = format!("100 {code} to {target}");
            assert!(
                evaluate_with_rates(&query, &custom).is_some(),
                "currency query failed for {code}"
            );
        }

        assert!(evaluate("100 usd to").is_none());
        assert!(evaluate("100 foo to usd").is_none());
    }
}
