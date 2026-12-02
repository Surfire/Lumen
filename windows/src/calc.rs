//! Inline calculator and unit-conversion evaluator.

/// Evaluated calculation or unit conversion result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalcResult {
    pub display: String,
    pub copy_value: String,
    pub detail: Option<String>,
}

/// Evaluates an arithmetic expression or unit conversion query when applicable.
pub fn evaluate(query: &str) -> Option<CalcResult> {
    let expression = normalize_input(query);
    let trimmed = expression.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return None;
    }

    if let Some(conversion) = convert_unit(trimmed) {
        return Some(conversion);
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
            if rest[idx..].len() < conn.len() {
                continue;
            }
            let slice = &rest[idx..idx + conn.len()];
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
}
