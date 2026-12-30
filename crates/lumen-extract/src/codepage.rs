//! Cross-platform Windows codepage decoder for legacy Office documents (OLE2 / RTF).

/// Decode a Windows codepage byte slice (e.g. 936 GBK, 950 Big5, 932 Shift-JIS,
/// 1252 Windows-1252) to UTF-8 via CoreFoundation on macOS.
#[cfg(target_os = "macos")]
pub fn decode_codepage(codepage: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    use std::ffi::c_void;
    type Cf = *const c_void;
    #[repr(C)]
    struct CfRange {
        location: isize,
        length: isize,
    }
    const K_CF_STRING_ENCODING_INVALID_ID: u32 = 0xffff_ffff;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringConvertWindowsCodepageToEncoding(codepage: u32) -> u32;
        fn CFStringCreateWithBytes(
            allocator: Cf,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external: u8,
        ) -> Cf;
        fn CFStringGetLength(text: Cf) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetBytes(
            text: Cf,
            range: CfRange,
            encoding: u32,
            loss_byte: u8,
            is_external: u8,
            buffer: *mut u8,
            max_buf_len: isize,
            used_buf_len: *mut isize,
        ) -> isize;
        fn CFRelease(object: Cf);
    }
    let encoding = unsafe { CFStringConvertWindowsCodepageToEncoding(codepage) };
    if encoding == K_CF_STRING_ENCODING_INVALID_ID {
        return None;
    }
    let len = isize::try_from(bytes.len()).ok()?;
    let cf = unsafe { CFStringCreateWithBytes(std::ptr::null(), bytes.as_ptr(), len, encoding, 0) };
    if cf.is_null() {
        return None;
    }
    let cf_len = unsafe { CFStringGetLength(cf) };
    if cf_len == 0 {
        unsafe { CFRelease(cf) };
        return Some(String::new());
    }
    if cf_len < 0 {
        unsafe { CFRelease(cf) };
        return None;
    }
    let max_size = unsafe { CFStringGetMaximumSizeForEncoding(cf_len, K_CF_STRING_ENCODING_UTF8) };
    if max_size < 0 {
        unsafe { CFRelease(cf) };
        return None;
    }
    let cap = usize::try_from(max_size).ok()?;
    let mut buf = vec![0u8; cap];
    let mut used_len: isize = 0;
    let converted = unsafe {
        let converted = CFStringGetBytes(
            cf,
            CfRange {
                location: 0,
                length: cf_len,
            },
            K_CF_STRING_ENCODING_UTF8,
            0,
            0,
            buf.as_mut_ptr(),
            buf.len() as isize,
            &mut used_len,
        );
        CFRelease(cf);
        converted
    };
    if converted != cf_len || used_len < 0 || (used_len as usize) > buf.len() {
        return None;
    }
    buf.truncate(used_len as usize);
    String::from_utf8(buf).ok()
}

#[cfg(windows)]
pub fn decode_codepage(codepage: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    if codepage == 65001 {
        return std::str::from_utf8(bytes).ok().map(str::to_owned);
    }
    if codepage == 1252 {
        return Some(
            bytes
                .iter()
                .map(|&b| crate::legacy_office::cp1252_byte(b))
                .collect(),
        );
    }
    let len = i32::try_from(bytes.len()).ok()?;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            flags: u32,
            multi_byte_str: *const u8,
            multi_byte_len: i32,
            wide_char_str: *mut u16,
            wide_char_len: i32,
        ) -> i32;
    }
    let wide_len =
        unsafe { MultiByteToWideChar(codepage, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0) };
    if wide_len <= 0 {
        return None;
    }
    let mut wide = vec![0u16; wide_len as usize];
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            0,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            wide_len,
        )
    };
    if written <= 0 {
        return None;
    }
    String::from_utf16(&wide[..written as usize]).ok()
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn decode_codepage(codepage: u32, bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return Some(String::new());
    }
    match codepage {
        65001 => std::str::from_utf8(bytes).ok().map(str::to_owned),
        1252 => Some(
            bytes
                .iter()
                .map(|&b| crate::legacy_office::cp1252_byte(b))
                .collect(),
        ),
        #[cfg(target_os = "linux")]
        932 | 936 | 949 | 950 => {
            // These Windows code pages are stateless. Even single-byte
            // half-width katakana require at most three UTF-8 bytes.
            let from = std::ffi::CString::new(format!("CP{codepage}")).ok()?;
            let mut output = vec![0u8; bytes.len().checked_mul(3)?];
            let mut src = bytes.as_ptr().cast_mut().cast();
            let mut dst = output.as_mut_ptr().cast();
            let mut left = bytes.len();
            let mut room = output.len();
            // SAFETY: iconv advances the pointers within the supplied bounds
            // without mutating the source. Each call owns its converter.
            let converted = unsafe {
                let cd = libc::iconv_open(c"UTF-8".as_ptr(), from.as_ptr());
                if cd == (-1isize) as libc::iconv_t {
                    return None;
                }
                let n = libc::iconv(cd, &mut src, &mut left, &mut dst, &mut room);
                libc::iconv_close(cd);
                n
            };
            if converted != 0 || left != 0 {
                return None;
            }
            output.truncate(output.len() - room);
            String::from_utf8(output).ok()
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::decode_codepage;

    #[test]
    fn decode_codepage_handles_cjk_and_western_codepages() {
        // Empty input always succeeds.
        assert_eq!(decode_codepage(936, b"").as_deref(), Some(""));
        // Windows-1252: Euro sign + smart quotes + accented Latin.
        assert_eq!(
            decode_codepage(1252, &[0x80, b' ', 0x93, b'c', b'a', b'f', 0xE9, 0x94]).as_deref(),
            Some("€ “café”")
        );
        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            // GBK (936): "中文测试"
            assert_eq!(
                decode_codepage(936, &[0xD6, 0xD0, 0xCE, 0xC4, 0xB2, 0xE2, 0xCA, 0xD4]).as_deref(),
                Some("中文测试")
            );
            // Big5 (950): "繁體中文"
            assert_eq!(
                decode_codepage(950, &[0xC1, 0x63, 0xC5, 0xE9, 0xA4, 0xA4, 0xA4, 0xE5]).as_deref(),
                Some("繁體中文")
            );
            // Shift-JIS (932): "日本語"
            assert_eq!(
                decode_codepage(932, &[0x93, 0xFA, 0x96, 0x7B, 0x8C, 0xEA]).as_deref(),
                Some("日本語")
            );
        }
        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                decode_codepage(949, &[0xC7, 0xD1, 0xB1, 0xDB]).as_deref(),
                Some("한글")
            );
            assert_eq!(decode_codepage(936, &[0xD6]), None);
        }
        // Unknown Windows codepage returns None.
        assert_eq!(decode_codepage(999_999, b"abc"), None);
    }

    #[test]
    fn decode_codepage_preserves_embedded_nuls() {
        for codepage in [1252, 65001] {
            assert_eq!(
                decode_codepage(codepage, b"abc\0def").as_deref(),
                Some("abc\0def"),
                "codepage {codepage} truncated embedded NUL"
            );
            assert_eq!(
                decode_codepage(codepage, b"\0\0").as_deref(),
                Some("\0\0"),
                "codepage {codepage} truncated all-NUL input"
            );
            assert_eq!(
                decode_codepage(codepage, b"\0").as_deref(),
                Some("\0"),
                "codepage {codepage} truncated single-NUL input"
            );
        }
        assert_eq!(
            decode_codepage(1252, &[0x80, 0x00, b'a', 0xE9, 0x00, b'b']).as_deref(),
            Some("€\0aé\0b")
        );
        assert_eq!(
            decode_codepage(65001, "中文\0abc".as_bytes()).as_deref(),
            Some("中文\0abc")
        );

        #[cfg(any(target_os = "macos", target_os = "linux", windows))]
        {
            for codepage in [936, 950, 932] {
                assert_eq!(
                    decode_codepage(codepage, b"abc\0def").as_deref(),
                    Some("abc\0def"),
                    "codepage {codepage} truncated embedded NUL"
                );
                assert_eq!(
                    decode_codepage(codepage, b"\0\0").as_deref(),
                    Some("\0\0"),
                    "codepage {codepage} truncated all-NUL input"
                );
            }
            // Mixed CJK + \0 + ASCII across GBK (936), Big5 (950), Shift-JIS (932).
            assert_eq!(
                decode_codepage(
                    936,
                    &[
                        0xD6, 0xD0, 0xCE, 0xC4, 0x00, b'A', b'B', 0xB2, 0xE2, 0xCA, 0xD4
                    ]
                )
                .as_deref(),
                Some("中文\0AB测试")
            );
            assert_eq!(
                decode_codepage(
                    950,
                    &[
                        0xC1, 0x63, 0xC5, 0xE9, 0x00, b'x', b'y', 0xA4, 0xA4, 0xA4, 0xE5
                    ]
                )
                .as_deref(),
                Some("繁體\0xy中文")
            );
            assert_eq!(
                decode_codepage(932, &[0x93, 0xFA, 0x96, 0x7B, 0x00, b'z', 0x8C, 0xEA]).as_deref(),
                Some("日本\0z語")
            );
        }
    }
}
