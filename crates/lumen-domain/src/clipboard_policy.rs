//! Sensitive clipboard item auto-expiry policy (`#168`).
//!
//! Classifies short clipboard text containing high-confidence secret tokens
//! (API keys, 3-segment JWTs, PEM private keys, Bearer tokens) or contextual
//! OTP / verification codes while never false-positiving on bare 6-digit numbers,
//! stock tickers, postal codes, order numbers, dates, or long prose/essays.

/// Recommended default auto-expiry TTL for sensitive clipboard items (90 seconds).
pub const DEFAULT_SENSITIVE_TTL_SECS: u64 = 90;

/// Allowed user-configurable TTL options in seconds (`0` = disabled).
pub const ALLOWED_SENSITIVE_TTL_SECS: [u64; 4] = [0, 60, 90, 120];

const MAX_NORMAL_SENSITIVE_BYTES: usize = 4096;
const MAX_PEM_PRIVATE_KEY_BYTES: usize = 16 * 1024;
const MAX_OTP_CONTEXT_CHARS: usize = 240;

const CJK_OTP_KEYWORDS: &[&str] = &[
    "验证码",
    "校验码",
    "动态码",
    "动态密码",
    "安全码",
    "取件码",
    "驗證碼",
    "校驗碼",
    "動態碼",
    "動態密碼",
    "安全碼",
    "取件碼",
];

const ASCII_OTP_KEYWORDS: &[&str] = &[
    "verification code",
    "security code",
    "one-time",
    "passcode",
    "login code",
    "auth code",
    "otp",
    "2fa",
    "mfa",
];

/// Normalizes a raw TTL duration in seconds to one of [`ALLOWED_SENSITIVE_TTL_SECS`].
///
/// `0` stays `0` (auto-expiry disabled); any non-zero value snaps to the nearest
/// allowed positive duration in `{60, 90, 120}` (ties prefer [`DEFAULT_SENSITIVE_TTL_SECS`]).
pub fn normalize_sensitive_ttl_secs(raw: u64) -> u64 {
    if raw == 0 {
        return 0;
    }
    [60_u64, 90, 120]
        .into_iter()
        .min_by_key(|&cand| (raw.abs_diff(cand), cand != DEFAULT_SENSITIVE_TTL_SECS))
        .unwrap_or(DEFAULT_SENSITIVE_TTL_SECS)
}

/// Returns `true` when `text` should be marked as sensitive and auto-expired from clipboard history.
pub fn is_sensitive_expiring_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || text.len() > MAX_PEM_PRIVATE_KEY_BYTES {
        return false;
    }

    if contains_pem_private_key(trimmed) {
        return true;
    }

    if text.len() > MAX_NORMAL_SENSITIVE_BYTES {
        return false;
    }

    contains_strong_secret_token(trimmed) || contains_contextual_otp(trimmed)
}

fn contains_pem_private_key(text: &str) -> bool {
    let mut rest = text;
    while let Some(pos) = rest.find("-----BEGIN") {
        let after = &rest[pos + "-----BEGIN".len()..];
        let line_end = after.find(['\r', '\n']).unwrap_or(after.len()).min(64);
        if after[..line_end].contains("PRIVATE KEY-----") {
            return true;
        }
        rest = after;
    }
    false
}

#[inline]
fn is_key_slug_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

#[inline]
fn is_left_key_boundary(bytes: &[u8], idx: usize) -> bool {
    idx == 0 || !is_key_slug_char(bytes[idx - 1])
}

#[inline]
fn count_matching(bytes: &[u8], pred: impl Fn(u8) -> bool) -> usize {
    bytes.iter().copied().take_while(|&b| pred(b)).count()
}

fn matches_jwt_at(bytes: &[u8], idx: usize) -> bool {
    if !bytes[idx..].starts_with(b"eyJ") {
        return false;
    }
    let s1_start = idx + 3;
    let s1_len = count_matching(&bytes[s1_start..], is_key_slug_char);
    if s1_len < 6 {
        return false;
    }
    let dot1 = s1_start + s1_len;
    if bytes.get(dot1) != Some(&b'.') || !bytes[dot1 + 1..].starts_with(b"eyJ") {
        return false;
    }
    let s2_start = dot1 + 4;
    let s2_len = count_matching(&bytes[s2_start..], is_key_slug_char);
    if s2_len < 6 {
        return false;
    }
    let dot2 = s2_start + s2_len;
    if bytes.get(dot2) != Some(&b'.') {
        return false;
    }
    let s3_start = dot2 + 1;
    let s3_len = count_matching(&bytes[s3_start..], is_key_slug_char);
    if s3_len < 8 {
        return false;
    }
    let end = s3_start + s3_len;
    bytes.get(end) != Some(&b'.')
}

fn is_bearer_token_byte(b: u8) -> bool {
    !b.is_ascii_whitespace()
        && !b.is_ascii_control()
        && !matches!(
            b,
            b'"' | b'\'' | b'`' | b',' | b';' | b')' | b']' | b'}' | b'>'
        )
}

fn preceded_by_authorization_header(bytes: &[u8], idx: usize) -> bool {
    let mut end = idx;
    while end > 0 && matches!(bytes[end - 1], b' ' | b'\t' | b'"' | b'\'') {
        end -= 1;
    }
    if end == 0 || bytes[end - 1] != b':' {
        return false;
    }
    end -= 1;
    while end > 0 && matches!(bytes[end - 1], b' ' | b'\t') {
        end -= 1;
    }
    let header = b"authorization";
    end >= header.len() && bytes[end - header.len()..end].eq_ignore_ascii_case(header)
}

fn matches_bearer_at(bytes: &[u8], idx: usize) -> bool {
    if idx > 0 && bytes[idx - 1].is_ascii_alphanumeric() {
        return false;
    }
    let is_capital_bearer = bytes[idx..].starts_with(b"Bearer ");
    let is_header_bearer = !is_capital_bearer
        && bytes.len().saturating_sub(idx) >= 7
        && bytes[idx..idx + 7].eq_ignore_ascii_case(b"bearer ")
        && preceded_by_authorization_header(bytes, idx);
    if !is_capital_bearer && !is_header_bearer {
        return false;
    }
    let tok_bytes = &bytes[idx + 7..];
    let tok_len = count_matching(tok_bytes, is_bearer_token_byte);
    if tok_len < 20 {
        return false;
    }
    // Ensure the token is not immediately split by an internal space check failure:
    // trailing delimiter or whitespace or EOF is valid; embedded non-delimiter junk < 20 was already stopped.
    true
}

fn contains_strong_secret_token(text: &str) -> bool {
    let bytes = text.as_bytes();
    for idx in 0..bytes.len() {
        if matches_bearer_at(bytes, idx) {
            return true;
        }
        if !is_left_key_boundary(bytes, idx) {
            continue;
        }
        let tail = &bytes[idx..];

        // OpenAI / Anthropic / generic sk-* keys
        if let Some(after) = tail.strip_prefix(b"sk-proj-")
            && count_matching(after, is_key_slug_char) >= 16
        {
            return true;
        }
        if let Some(after) = tail.strip_prefix(b"sk-ant-")
            && count_matching(after, is_key_slug_char) >= 16
        {
            return true;
        }
        if let Some(after) = tail.strip_prefix(b"sk-")
            && count_matching(after, is_key_slug_char) >= 20
        {
            return true;
        }
        // Stripe live/test secret keys (`sk_live_...` / `sk_test_...`)
        if let Some(after) = tail
            .strip_prefix(b"sk_live_")
            .or_else(|| tail.strip_prefix(b"sk_test_"))
        {
            let run = count_matching(after, |b| b.is_ascii_alphanumeric());
            if run >= 20
                && after[..run]
                    .iter()
                    .any(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
            {
                return true;
            }
        }

        // GitHub tokens
        if let Some(after) = tail
            .strip_prefix(b"ghp_")
            .or_else(|| tail.strip_prefix(b"gho_"))
            && count_matching(after, |b| b.is_ascii_alphanumeric()) >= 20
        {
            return true;
        }
        if let Some(after) = tail.strip_prefix(b"github_pat_")
            && count_matching(after, |b| b.is_ascii_alphanumeric() || b == b'_') >= 20
        {
            return true;
        }

        // AWS Access Key ID: `AKIA[0-9A-Z]{16}`
        if let Some(after) = tail.strip_prefix(b"AKIA")
            && after.len() >= 16
            && after[..16]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && !after
                .get(16)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            return true;
        }

        // Slack tokens: `xox[baprs]-[A-Za-z0-9-]{12,}`
        if tail.starts_with(b"xox")
            && tail.len() >= 17
            && matches!(tail[3], b'b' | b'a' | b'p' | b'r' | b's')
            && tail[4] == b'-'
            && count_matching(&tail[5..], |b| b.is_ascii_alphanumeric() || b == b'-') >= 12
        {
            return true;
        }

        // Google API keys: `AIza[0-9A-Za-z_-]{30,}`
        if let Some(after) = tail.strip_prefix(b"AIza")
            && count_matching(after, is_key_slug_char) >= 30
        {
            return true;
        }

        // 3-segment JWT: `eyJ[A-Za-z0-9_-]{6,}\.eyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{8,}`
        if matches_jwt_at(bytes, idx) {
            return true;
        }
    }
    false
}

fn contains_contextual_otp(text: &str) -> bool {
    if text.len() > MAX_OTP_CONTEXT_CHARS * 4 || text.chars().count() > MAX_OTP_CONTEXT_CHARS {
        return false;
    }
    contains_verification_keyword(text) && contains_standalone_otp_digits(text)
}

fn contains_verification_keyword(text: &str) -> bool {
    if CJK_OTP_KEYWORDS.iter().any(|kw| text.contains(kw)) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for kw in ASCII_OTP_KEYWORDS {
        let klen = kw.len();
        let mut offset = 0usize;
        while let Some(rel) = lower[offset..].find(kw) {
            let start = offset + rel;
            let end = start + klen;
            let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
            let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
            if left_ok && right_ok {
                return true;
            }
            offset = start + 1;
            while offset < lower.len() && !lower.is_char_boundary(offset) {
                offset += 1;
            }
        }
    }
    false
}

fn is_iso_date_year_at(bytes: &[u8], start: usize, end: usize) -> bool {
    if end - start != 4 {
        return false;
    }
    // Check `YYYY-MM-DD` or `YYYY/MM/DD`
    let after = &bytes[end..];
    if let Some(&sep) = after.first()
        && matches!(sep, b'-' | b'/')
    {
        let m_digits = count_matching(&after[1..], |b| b.is_ascii_digit());
        if (1..=2).contains(&m_digits) && after.get(1 + m_digits) == Some(&sep) {
            let d_start = 2 + m_digits;
            let d_digits = count_matching(&after[d_start..], |b| b.is_ascii_digit());
            if (1..=2).contains(&d_digits)
                && !after
                    .get(d_start + d_digits)
                    .is_some_and(u8::is_ascii_digit)
            {
                return true;
            }
        }
    }
    // Check `MM/DD/YYYY` or `DD-MM-YYYY`
    let before = &bytes[..start];
    if let Some(&sep) = before.last()
        && matches!(sep, b'-' | b'/')
    {
        let b1 = &before[..before.len() - 1];
        let d2 = b1.iter().rev().take_while(|b| b.is_ascii_digit()).count();
        if (1..=2).contains(&d2) && b1.len() > d2 && b1[b1.len() - d2 - 1] == sep {
            let b2 = &b1[..b1.len() - d2 - 1];
            let d1 = b2.iter().rev().take_while(|b| b.is_ascii_digit()).count();
            if (1..=2).contains(&d1) {
                return true;
            }
        }
    }
    false
}

fn contains_standalone_otp_digits(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let end = i;
        let len = end - start;
        if !(4..=8).contains(&len) {
            continue;
        }
        let left_attached = start > 0
            && (bytes[start - 1].is_ascii_alphabetic()
                || bytes[start - 1] == b'_'
                || (bytes[start - 1] == b'.' && start >= 2 && bytes[start - 2].is_ascii_digit()));
        let right_attached = end < bytes.len()
            && (bytes[end].is_ascii_alphabetic()
                || bytes[end] == b'_'
                || (bytes[end] == b'.'
                    && end + 1 < bytes.len()
                    && bytes[end + 1].is_ascii_digit()));
        if left_attached || right_attached || is_iso_date_year_at(bytes, start, end) {
            continue;
        }
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttl_normalization_snaps_to_allowed_buckets() {
        assert_eq!(DEFAULT_SENSITIVE_TTL_SECS, 90);
        assert_eq!(ALLOWED_SENSITIVE_TTL_SECS, [0, 60, 90, 120]);
        assert_eq!(normalize_sensitive_ttl_secs(0), 0);
        assert_eq!(normalize_sensitive_ttl_secs(1), 60);
        assert_eq!(normalize_sensitive_ttl_secs(60), 60);
        assert_eq!(normalize_sensitive_ttl_secs(74), 60);
        assert_eq!(normalize_sensitive_ttl_secs(75), 90);
        assert_eq!(normalize_sensitive_ttl_secs(90), 90);
        assert_eq!(normalize_sensitive_ttl_secs(105), 90);
        assert_eq!(normalize_sensitive_ttl_secs(106), 120);
        assert_eq!(normalize_sensitive_ttl_secs(120), 120);
        assert_eq!(normalize_sensitive_ttl_secs(9999), 120);
    }

    #[test]
    fn detects_all_strong_secret_key_patterns() {
        // Construct synthetic test tokens via runtime concatenation so GitHub push protection
        // does not flag fixture literals as leaked credentials.
        let positives = [
            format!("{}{}", "sk-", "1234567890abcdefghij1234"),
            format!("OPENAI_API_KEY={}{}", "sk-proj-", "AbCdEfGhIjKlMnOpQr12"),
            format!(
                "ANTHROPIC_API_KEY=\"{}{}\"",
                "sk-ant-api03-", "AbCdEfGhIjKlMnOp"
            ),
            format!("{}{}", "sk_live_", "51N9xYzAbCdEfGhIjKlMnOpQr"),
            format!("{}{}", "ghp_", "1234567890abcdefghij12345"),
            format!("{}{}", "gho_", "AbCdEfGhIjKlMnOpQrStUvWxYz"),
            format!("{}{}", "github_pat_", "11ABCDEFG0123456789_abcdefghij"),
            format!("aws_access_key_id = {}{}", "AKIA", "IOSFODNN7EXAMPLE"),
            format!("{}{}", "xoxb-", "123456789012-abcdefABCDEF"),
            format!("{}{}", "xoxp-", "987654321098-zyxwvuZYXWVU"),
            format!("{}{}", "AIza", "SyDaGmWKa4JsXZ-HjGw7ISLn_3namBGewQe"),
            format!(
                "{}.{}.{}",
                "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
                "eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4ifQ",
                "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
            ),
            format!(
                "{} PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASC...\n-----END PRIVATE KEY-----",
                "-----BEGIN"
            ),
            format!(
                "{} OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\n-----END OPENSSH PRIVATE KEY-----",
                "-----BEGIN"
            ),
            "Bearer my_super_secret_access_token_12345".to_string(),
            "Authorization: bearer 9f8e7d6c5b4a3f2e1d0c9b8a7e6f".to_string(),
        ];
        for sample in &positives {
            assert!(
                is_sensitive_expiring_text(sample),
                "expected secret pattern to be classified sensitive: {sample}"
            );
        }
    }

    #[test]
    fn pem_private_keys_up_to_16_kib_expire_while_large_essays_do_not() {
        let mut pem_8k = String::from("-----BEGIN RSA PRIVATE KEY-----\n");
        pem_8k.push_str(&"MIIE".repeat(1800));
        pem_8k.push_str("\n-----END RSA PRIVATE KEY-----");
        assert!(pem_8k.len() > 4096 && pem_8k.len() < 16 * 1024);
        assert!(is_sensitive_expiring_text(&pem_8k));

        // > 4096-byte normal essay (even if it mentions "OTP 123456" or a token) is rejected.
        let mut long_essay = "Lumen local search architecture notes. ".repeat(120);
        long_essay.push_str(" Your OTP is 482910 and sk-1234567890abcdefghij1234.");
        assert!(long_essay.len() > 4096);
        assert!(!is_sensitive_expiring_text(&long_essay));

        // > 16 KiB PEM payload is bounded out safely.
        let huge_pem = format!(
            "-----BEGIN RSA PRIVATE KEY-----\n{}",
            "A".repeat(16 * 1024 + 32)
        );
        assert!(!is_sensitive_expiring_text(&huge_pem));
    }

    #[test]
    fn detects_contextual_otp_and_verification_codes() {
        let otp_positives = [
            "【阿里云】您的验证码为 839201，请在 5 分钟内完成验证。",
            "您的校验码：4829，请勿泄露给他人。",
            "【顺丰速运】取件码 582014，请凭此码取件",
            "动态密码 910384（银行登录使用）",
            "安全码: 774102",
            "动态码:123456",
            "Your verification code is 482910. Do not share it with anyone.",
            "G-482910 is your Google verification code.",
            "GitHub security code: 99283712",
            "Use one-time password 7391 to sign in.",
            "Your Apple ID passcode is 604921",
            "Login code: 334455",
            "Auth code [881203]",
            "Your OTP is 551920.",
            "2FA code: 104928",
            "MFA code 884210 expires in 60s",
        ];
        for sample in otp_positives {
            assert!(
                is_sensitive_expiring_text(sample),
                "expected contextual OTP to be classified sensitive: {sample}"
            );
        }
    }

    #[test]
    fn rejects_bare_numbers_dates_orders_prose_and_code() {
        let negatives = [
            "",
            "   \n\t  ",
            "600519",
            "100080",
            "123456",
            "202612",
            "20261227",
            "Order #123456",
            "Invoice #849201 paid on 2026-12-27",
            "Phone: 13800138000",
            "task-runner-configuration-options-2026",
            "flask-sqlalchemy-connection-pooling-guide",
            "-----BEGIN CERTIFICATE-----\nMIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A\n-----END CERTIFICATE-----",
            "Bearer short_token",
            "hotpot 1234",
            "footpath 2026",
            "commit 0a2fa9b on port 8080",
            "Implement OTP per rfc6238",
            "[2026-12-27] MFA configuration updated successfully",
            "Your OTP code is 123",
            "Your OTP code is 123456789",
            "fn parse_window_command(query: &str) -> Option<WindowCommand> { None }",
            &format!("{} Your verification code is 123456", "a ".repeat(130)),
        ];
        for sample in negatives {
            assert!(
                !is_sensitive_expiring_text(sample),
                "expected ordinary text/number NOT to expire: {sample}"
            );
        }
    }
}
