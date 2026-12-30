//! Low-level binary/XML format parsers (RTF, SVG, DOCX, image headers) and text helpers.

use super::cloud::l10n;
use super::registry::{PreviewResourceRegistry, generate_random_hex};
use super::{
    MAX_DOCUMENT_BYTES, MAX_DOCX_ATTACHMENT_BYTES, MAX_DOCX_ATTACHMENTS, MAX_DOCX_ENTRIES,
    MAX_DOCX_MAIN_XML, MAX_DOCX_PREVIEW_HTML_BYTES, MAX_DOCX_RELS_XML,
    MAX_DOCX_TOTAL_ATTACHMENT_BYTES, MAX_DOCX_TOTAL_XML, MAX_HIGHLIGHT_MARKS, MAX_RTF_BYTES,
    MAX_RTF_DEPTH, MAX_XML_DEPTH, is_render_cancelled,
};
use lumen_preview::escape_html;
use lumen_win_foundation::shared::PREVIEW_ORIGIN;
use quick_xml::{
    XmlVersion, escape::resolve_xml_entity, events::Event, name::ResolveResult, reader::NsReader,
};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::Path;
use std::sync::atomic::AtomicU64;
use zip::{CompressionMethod, ZipArchive};

fn sniff_heif_brand(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() < 16 || bytes.get(4..8)? != b"ftyp" {
        return None;
    }
    let (header, size) = match u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) {
        1 => (
            16,
            usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?,
        ),
        0 => (8, bytes.len()),
        size => (8, size as usize),
    };
    let size = size.min(bytes.len());
    let major = bytes.get(header..header + 4)?;
    let compatible = bytes.get(header + 8..size)?;
    let mut heif = false;
    for brand in std::iter::once(major).chain(compatible.as_chunks::<4>().0.iter().map(|c| &c[..]))
    {
        match brand {
            b"heic" | b"heix" | b"hevc" | b"hevx" => return Some("image/heic"),
            b"mif1" | b"msf1" => heif = true,
            _ => {}
        }
    }
    heif.then_some("image/heif")
}

pub(super) fn sniff_raster_image_mime(bytes: &[u8], ext: Option<&str>) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        return Some("image/bmp");
    }
    if bytes.len() >= 22
        && bytes[0..2] == [0, 0]
        && (bytes[2..4] == [1, 0] || bytes[2..4] == [2, 0])
    {
        return Some("image/x-icon");
    }
    if let Some(heif_mime) = sniff_heif_brand(bytes) {
        return Some(heif_mime);
    }
    let _ = ext;
    None
}

/// Decodes real `(width, height)` pixels from PNG, JPEG (SOF0..SOF15 + EXIF orientation), GIF, BMP, WebP, or ICO headers.
pub fn parse_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG IHDR
    if bytes.len() >= 24 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") && &bytes[12..16] == b"IHDR" {
        let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return (w > 0 && h > 0).then_some((w, h));
    }

    // GIF87a / GIF89a
    if bytes.len() >= 10 && (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        let w = u32::from(u16::from_le_bytes(bytes[6..8].try_into().ok()?));
        let h = u32::from(u16::from_le_bytes(bytes[8..10].try_into().ok()?));
        return (w > 0 && h > 0).then_some((w, h));
    }

    // BMP DIB
    if bytes.len() >= 26 && bytes.starts_with(b"BM") {
        let dib_size = u32::from_le_bytes(bytes[14..18].try_into().ok()?);
        if dib_size == 12 {
            let w = u32::from(u16::from_le_bytes(bytes[18..20].try_into().ok()?));
            let h = u32::from(u16::from_le_bytes(bytes[20..22].try_into().ok()?));
            return (w > 0 && h > 0).then_some((w, h));
        } else if dib_size >= 40 {
            let w = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
            let h = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
            let wu = u32::try_from(w).ok()?;
            let hu = h.unsigned_abs();
            return (wu > 0 && hu > 0).then_some((wu, hu));
        }
    }

    // WebP (VP8 / VP8L / VP8X)
    if bytes.len() >= 30 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        let chunk = &bytes[12..16];
        if chunk == b"VP8X" && bytes.len() >= 30 {
            let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            return (w > 0 && h > 0).then_some((w, h));
        }
        if chunk == b"VP8L" && bytes.len() >= 25 && bytes[20] == 0x2F {
            let packed = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let w = (packed & 0x3FFF) + 1;
            let h = ((packed >> 14) & 0x3FFF) + 1;
            return (w > 0 && h > 0).then_some((w, h));
        }
        if chunk == b"VP8 " && bytes.len() >= 30 {
            let payload = &bytes[20..];
            if payload.len() >= 10
                && (payload[0] & 0x01) == 0
                && payload[3] == 0x9D
                && payload[4] == 0x01
                && payload[5] == 0x2A
            {
                let w = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
                let h = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
                return (w > 0 && h > 0).then_some((w, h));
            }
        }
    }

    // ICO / CUR
    if bytes.len() >= 22
        && bytes[0..2] == [0, 0]
        && (bytes[2..4] == [1, 0] || bytes[2..4] == [2, 0])
    {
        let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
        let mut best: Option<(u32, u32)> = None;
        for idx in 0..count.min(64) {
            let off = 6 + idx * 16;
            let Some(entry) = bytes.get(off..off + 16) else {
                break;
            };
            let w = if entry[0] == 0 {
                256
            } else {
                u32::from(entry[0])
            };
            let h = if entry[1] == 0 {
                256
            } else {
                u32::from(entry[1])
            };
            if best.is_none_or(|(bw, bh)| w * h > bw * bh) {
                best = Some((w, h));
            }
        }
        return best;
    }

    // JPEG SOF0 / SOF2 (+ EXIF orientation)
    if bytes.len() >= 4 && bytes.starts_with(&[0xFF, 0xD8]) {
        return parse_jpeg_dimensions(bytes);
    }

    // HEIC / HEIF ISOBMFF `meta` -> `iprp` -> `ipco` -> `ispe`
    if sniff_heif_brand(bytes).is_some() {
        return parse_heif_dimensions(bytes);
    }

    None
}

fn next_isobmff_box(slice: &[u8], offset: usize) -> Option<([u8; 4], usize, usize)> {
    let raw_size = u32::from_be_bytes(slice.get(offset..offset + 4)?.try_into().ok()?);
    let box_type: [u8; 4] = slice.get(offset + 4..offset + 8)?.try_into().ok()?;
    let (hdr_len, total_len) = match raw_size {
        0 => (8usize, slice.len().saturating_sub(offset)),
        1 => {
            let ext = u64::from_be_bytes(slice.get(offset + 8..offset + 16)?.try_into().ok()?);
            let total = usize::try_from(ext).ok()?;
            if total < 16 {
                return None;
            }
            (16usize, total)
        }
        s => {
            let total = s as usize;
            if total < 8 {
                return None;
            }
            (8usize, total)
        }
    };
    let end = offset.checked_add(total_len)?;
    if end > slice.len() || offset + hdr_len > end {
        return None;
    }
    Some((box_type, offset + hdr_len, end))
}

fn scan_ipco_ispe(ipco: &[u8]) -> Option<(u32, u32)> {
    let mut off = 0usize;
    let mut best: Option<(u32, u32)> = None;
    let mut count = 0usize;
    while off < ipco.len() && count < 128 {
        count += 1;
        let (kind, payload_start, end) = next_isobmff_box(ipco, off)?;
        if &kind == b"ispe" && end.saturating_sub(payload_start) >= 12 {
            let w = u32::from_be_bytes(ipco[payload_start + 4..payload_start + 8].try_into().ok()?);
            let h = u32::from_be_bytes(
                ipco[payload_start + 8..payload_start + 12]
                    .try_into()
                    .ok()?,
            );
            if w > 0
                && h > 0
                && best.is_none_or(|(bw, bh)| {
                    u64::from(w) * u64::from(h) > u64::from(bw) * u64::from(bh)
                })
            {
                best = Some((w, h));
            }
        }
        off = end;
    }
    best
}

pub(super) fn parse_heif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut off = 0usize;
    let mut top_count = 0usize;
    while off < bytes.len() && top_count < 64 {
        top_count += 1;
        let (kind, payload_start, end) = next_isobmff_box(bytes, off)?;
        if &kind == b"meta" && end.saturating_sub(payload_start) > 4 {
            let meta_children = &bytes[payload_start + 4..end];
            let mut m_off = 0usize;
            let mut m_count = 0usize;
            while m_off < meta_children.len() && m_count < 64 {
                m_count += 1;
                let (m_kind, m_start, m_end) = next_isobmff_box(meta_children, m_off)?;
                if &m_kind == b"iprp" {
                    let iprp = &meta_children[m_start..m_end];
                    let mut p_off = 0usize;
                    let mut p_count = 0usize;
                    while p_off < iprp.len() && p_count < 64 {
                        p_count += 1;
                        let (p_kind, p_start, p_end) = next_isobmff_box(iprp, p_off)?;
                        if &p_kind == b"ipco"
                            && let Some(dims) = scan_ipco_ispe(&iprp[p_start..p_end])
                        {
                            return Some(dims);
                        }
                        p_off = p_end;
                    }
                }
                m_off = m_end;
            }
        }
        off = end;
    }
    None
}

fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    let mut swapped = false;
    while i < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        // Standalone markers with no length field
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        let len_bytes = bytes.get(i..i + 2)?;
        let seg_len = usize::from(u16::from_be_bytes([len_bytes[0], len_bytes[1]]));
        if seg_len < 2 || i + seg_len > bytes.len() {
            break;
        }
        let payload = &bytes[i + 2..i + seg_len];
        if marker == 0xE1
            && let Some(ori) = parse_exif_orientation(payload)
            && (5..=8).contains(&ori)
        {
            swapped = true;
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && payload.len() >= 5 {
            let h = u32::from(u16::from_be_bytes([payload[1], payload[2]]));
            let w = u32::from(u16::from_be_bytes([payload[3], payload[4]]));
            if w > 0 && h > 0 {
                return Some(if swapped { (h, w) } else { (w, h) });
            }
            return None;
        }
        i += seg_len;
    }
    None
}

pub(super) fn parse_exif_orientation(payload: &[u8]) -> Option<u16> {
    if !payload.starts_with(b"Exif\0\0") || payload.len() < 16 {
        return None;
    }
    let tiff = &payload[6..];
    let little = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let read_u16 = |slice: &[u8]| -> Option<u16> {
        let arr: [u8; 2] = slice.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        })
    };
    let read_u32 = |slice: &[u8]| -> Option<u32> {
        let arr: [u8; 4] = slice.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    };
    if read_u16(tiff.get(2..4)?)? != 42 {
        return None;
    }
    let ifd0_off = usize::try_from(read_u32(tiff.get(4..8)?)?).ok()?;
    let count = usize::from(read_u16(tiff.get(ifd0_off..ifd0_off + 2)?)?);
    for idx in 0..count.min(64) {
        let entry_off = ifd0_off + 2 + idx * 12;
        let entry = tiff.get(entry_off..entry_off + 12)?;
        if read_u16(&entry[0..2])? == 0x0112 {
            return read_u16(&entry[8..10]);
        }
    }
    None
}

// MARK: - RTF Text Extractor

#[derive(Clone, Copy)]
struct RtfGroupState {
    uc: usize,
    skip: bool,
    codepage: u32,
}

fn is_skipped_rtf_destination(word: &str) -> bool {
    matches!(
        word,
        "fonttbl"
            | "colortbl"
            | "stylesheet"
            | "pict"
            | "object"
            | "info"
            | "header"
            | "headerl"
            | "headerr"
            | "headerf"
            | "footer"
            | "footerl"
            | "footerr"
            | "footerf"
            | "fldinst"
            | "listtable"
            | "listoverridetable"
            | "revtbl"
            | "rsidtbl"
            | "generator"
            | "themedata"
            | "colorschememapping"
            | "datastore"
            | "latentstyles"
            | "pgdsctbl"
            | "xmlnstbl"
            | "datafield"
            | "objdata"
    )
}

fn rtf_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn rtf_cp1252_byte(b: u8) -> char {
    match b {
        0x80 => '€',
        0x82 => '‚',
        0x83 => 'ƒ',
        0x84 => '„',
        0x85 => '…',
        0x86 => '†',
        0x87 => '‡',
        0x88 => 'ˆ',
        0x89 => '‰',
        0x8A => 'Š',
        0x8B => '‹',
        0x8C => 'Œ',
        0x8E => 'Ž',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x95 => '•',
        0x96 => '–',
        0x97 => '—',
        0x98 => '˜',
        0x99 => '™',
        0x9A => 'š',
        0x9B => '›',
        0x9C => 'œ',
        0x9E => 'ž',
        0x9F => 'Ÿ',
        _ => char::from(b),
    }
}

fn decode_rtf_codepage(codepage: u32, bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if codepage == 65001 {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    #[cfg(windows)]
    if codepage != 1252
        && let Ok(len) = i32::try_from(bytes.len())
    {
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
        let wide_len = unsafe {
            MultiByteToWideChar(codepage, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0)
        };
        if wide_len > 0 {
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
            if written > 0
                && let Ok(decoded) = String::from_utf16(&wide[..written as usize])
            {
                return decoded;
            }
        }
    }
    bytes.iter().map(|&b| rtf_cp1252_byte(b)).collect()
}

fn rtf_push_bounded(out: &mut String, text: &str) -> bool {
    if out.len() >= MAX_DOCUMENT_BYTES {
        return false;
    }
    let remaining = MAX_DOCUMENT_BYTES - out.len();
    if text.len() <= remaining {
        out.push_str(text);
        true
    } else {
        let mut end = remaining;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        out.push_str(&text[..end]);
        false
    }
}

fn rtf_push_char_bounded(out: &mut String, ch: char) -> bool {
    if out.len() + ch.len_utf8() > MAX_DOCUMENT_BYTES {
        return false;
    }
    out.push(ch);
    true
}

fn flush_rtf_hex_run(hex_buf: &mut Vec<u8>, codepage: u32, out: &mut String) -> bool {
    if hex_buf.is_empty() {
        return true;
    }
    let decoded = decode_rtf_codepage(codepage, hex_buf);
    hex_buf.clear();
    rtf_push_bounded(out, &decoded)
}

/// Extracts bounded plain text from an RTF document (`{\rtf...}`), skipping non-body
/// destinations and decoding `\uN` Unicode escapes and codepage `\'hh` runs safely.
pub fn extract_rtf_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_RTF_BYTES {
        return Err("RTF exceeds size limit".to_string());
    }
    let Some(start) = bytes.iter().position(|b| !b.is_ascii_whitespace()) else {
        return Err("empty RTF document".to_string());
    };
    if !bytes[start..].starts_with(b"{\\rtf") {
        return Err("invalid RTF header signature".to_string());
    }

    let mut stack = Vec::<RtfGroupState>::new();
    let mut doc_codepage = 1252u32;
    let mut hex_buf = Vec::<u8>::new();
    let mut pending_surrogate: Option<u16> = None;
    let mut out = String::new();
    let mut i = start;
    let mut at_group_start = false;

    let flush_surrogate = |surrogate: &mut Option<u16>, out: &mut String| -> bool {
        if surrogate.take().is_some() {
            return rtf_push_char_bounded(out, '\u{FFFD}');
        }
        true
    };

    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                if let Some(top) = stack.last()
                    && !top.skip
                {
                    if !flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                } else {
                    hex_buf.clear();
                    pending_surrogate = None;
                }
                if stack.len() >= MAX_RTF_DEPTH {
                    return Err("RTF group nesting exceeds limit".to_string());
                }
                let next = stack.last().copied().unwrap_or(RtfGroupState {
                    uc: 1,
                    skip: false,
                    codepage: doc_codepage,
                });
                stack.push(next);
                at_group_start = true;
                i += 1;
            }
            b'}' => {
                if let Some(top) = stack.last()
                    && !top.skip
                {
                    if !flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                } else {
                    hex_buf.clear();
                    pending_surrogate = None;
                }
                if stack.pop().is_none() {
                    return Err("unbalanced RTF closing brace".to_string());
                }
                at_group_start = false;
                i += 1;
                if stack.is_empty() {
                    break;
                }
            }
            b'\r' | b'\n' => {
                i += 1;
            }
            b'\\' => {
                i += 1;
                let Some(&next) = bytes.get(i) else {
                    break;
                };
                if next == b'\'' {
                    if let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
                        && let (Some(h), Some(l)) = (rtf_hex_nibble(hi), rtf_hex_nibble(lo))
                    {
                        if stack.last().is_some_and(|g| !g.skip) {
                            if !flush_surrogate(&mut pending_surrogate, &mut out) {
                                break;
                            }
                            hex_buf.push((h << 4) | l);
                        }
                        i += 3;
                    } else {
                        i += 1;
                    }
                    at_group_start = false;
                    continue;
                }

                let skip = stack.last().is_none_or(|g| g.skip);
                let cp = stack.last().map_or(doc_codepage, |g| g.codepage);

                if !next.is_ascii_alphabetic() {
                    if !skip {
                        if !flush_rtf_hex_run(&mut hex_buf, cp, &mut out)
                            || !flush_surrogate(&mut pending_surrogate, &mut out)
                        {
                            break;
                        }
                    } else {
                        hex_buf.clear();
                        pending_surrogate = None;
                    }
                    match next {
                        b'*' => {
                            if let Some(top) = stack.last_mut()
                                && at_group_start
                            {
                                top.skip = true;
                            }
                        }
                        b'\\' | b'{' | b'}' if !skip => {
                            if !rtf_push_char_bounded(&mut out, next as char) {
                                break;
                            }
                        }
                        b'~' if !skip => {
                            if !rtf_push_char_bounded(&mut out, ' ') {
                                break;
                            }
                        }
                        b'_' if !skip => {
                            if !rtf_push_char_bounded(&mut out, '-') {
                                break;
                            }
                        }
                        b'\r' | b'\n' if !skip && !rtf_push_char_bounded(&mut out, '\n') => {
                            break;
                        }
                        _ => {}
                    }
                    i += 1;
                    at_group_start = false;
                    continue;
                }

                let word_start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = std::str::from_utf8(&bytes[word_start..i]).unwrap_or("");
                let param_start = i;
                if i < bytes.len() && bytes[i] == b'-' {
                    i += 1;
                }
                let digits_start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let param: Option<i32> = if i > digits_start {
                    std::str::from_utf8(&bytes[param_start..i])
                        .ok()
                        .and_then(|s| s.parse::<i32>().ok())
                } else {
                    i = param_start;
                    None
                };
                if bytes.get(i) == Some(&b' ') {
                    i += 1;
                }

                if word == "bin" {
                    let n = param.unwrap_or(0).max(0) as usize;
                    i = i.saturating_add(n).min(bytes.len());
                    at_group_start = false;
                    continue;
                }

                if word == "ansicpg"
                    && let Some(cpg) = param
                    && cpg > 0
                {
                    doc_codepage = cpg as u32;
                    for group in &mut stack {
                        group.codepage = doc_codepage;
                    }
                } else if word == "uc"
                    && let Some(uc) = param
                    && let Some(top) = stack.last_mut()
                {
                    top.uc = uc.clamp(0, 16) as usize;
                } else if is_skipped_rtf_destination(word)
                    && let Some(top) = stack.last_mut()
                {
                    top.skip = true;
                    hex_buf.clear();
                    pending_surrogate = None;
                    at_group_start = false;
                    continue;
                }

                if word == "u"
                    && let Some(raw_val) = param
                {
                    if !skip {
                        if !flush_rtf_hex_run(&mut hex_buf, cp, &mut out) {
                            break;
                        }
                        let unit = (raw_val & 0xFFFF) as u16;
                        if (0xD800..=0xDBFF).contains(&unit) {
                            if !flush_surrogate(&mut pending_surrogate, &mut out) {
                                break;
                            }
                            pending_surrogate = Some(unit);
                        } else if (0xDC00..=0xDFFF).contains(&unit) {
                            let ch = if let Some(hi) = pending_surrogate.take() {
                                let code = 0x10000
                                    + (((hi as u32 - 0xD800) << 10) | (unit as u32 - 0xDC00));
                                char::from_u32(code).unwrap_or('\u{FFFD}')
                            } else {
                                '\u{FFFD}'
                            };
                            if !rtf_push_char_bounded(&mut out, ch) {
                                break;
                            }
                        } else {
                            if !flush_surrogate(&mut pending_surrogate, &mut out) {
                                break;
                            }
                            if let Some(ch) = char::from_u32(unit as u32)
                                && !rtf_push_char_bounded(&mut out, ch)
                            {
                                break;
                            }
                        }
                    }
                    let mut to_skip = stack.last().map_or(1, |g| g.uc);
                    while to_skip > 0 && i < bytes.len() {
                        match bytes[i] {
                            b'\r' | b'\n' => i += 1,
                            b'{' | b'}' => break,
                            b'\\' => {
                                if bytes.get(i + 1) == Some(&b'\'')
                                    && bytes
                                        .get(i + 2)
                                        .is_some_and(|&c| rtf_hex_nibble(c).is_some())
                                    && bytes
                                        .get(i + 3)
                                        .is_some_and(|&c| rtf_hex_nibble(c).is_some())
                                {
                                    i += 4;
                                    to_skip -= 1;
                                } else if bytes.get(i + 1).is_some_and(|c| !c.is_ascii_alphabetic())
                                {
                                    i += 2;
                                    to_skip -= 1;
                                } else {
                                    break;
                                }
                            }
                            _ => {
                                i += 1;
                                to_skip -= 1;
                            }
                        }
                    }
                    at_group_start = false;
                    continue;
                }

                if !skip {
                    if !flush_rtf_hex_run(&mut hex_buf, cp, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                    let emit = match word {
                        "par" | "line" => Some('\n'),
                        "tab" => Some('\t'),
                        "emdash" => Some('—'),
                        "endash" => Some('–'),
                        "lquote" => Some('‘'),
                        "rquote" => Some('’'),
                        "ldblquote" => Some('“'),
                        "rdblquote" => Some('”'),
                        "bullet" => Some('•'),
                        _ => None,
                    };
                    if let Some(ch) = emit
                        && !rtf_push_char_bounded(&mut out, ch)
                    {
                        break;
                    }
                }
                at_group_start = false;
            }
            other => {
                if let Some(top) = stack.last()
                    && !top.skip
                {
                    if !flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out)
                        || !flush_surrogate(&mut pending_surrogate, &mut out)
                    {
                        break;
                    }
                    if !rtf_push_char_bounded(&mut out, rtf_cp1252_byte(other)) {
                        break;
                    }
                }
                at_group_start = false;
                i += 1;
            }
        }
    }

    if let Some(top) = stack.last()
        && !top.skip
    {
        let _ = flush_rtf_hex_run(&mut hex_buf, top.codepage, &mut out);
        let _ = flush_surrogate(&mut pending_surrogate, &mut out);
    }

    Ok(out.trim().to_owned())
}

// MARK: - Strict Zero-Script SVG Sanitizer

const DROPPED_SVG_SUBTREE_TAGS: &[&str] = &[
    "script",
    "foreignobject",
    "iframe",
    "frame",
    "frameset",
    "object",
    "embed",
    "applet",
    "audio",
    "video",
    "canvas",
    "form",
    "input",
    "button",
    "textarea",
    "select",
    "option",
    "meta",
    "link",
    "base",
    "handler",
    "listener",
    "feimage",
    "metadata",
];

fn canonical_allowed_svg_tag(lower: &str) -> Option<&'static str> {
    match lower {
        "svg" => Some("svg"),
        "g" => Some("g"),
        "defs" => Some("defs"),
        "symbol" => Some("symbol"),
        "use" => Some("use"),
        "switch" => Some("switch"),
        "a" => Some("a"),
        "title" => Some("title"),
        "desc" => Some("desc"),
        "style" => Some("style"),
        "path" => Some("path"),
        "rect" => Some("rect"),
        "circle" => Some("circle"),
        "ellipse" => Some("ellipse"),
        "line" => Some("line"),
        "polyline" => Some("polyline"),
        "polygon" => Some("polygon"),
        "text" => Some("text"),
        "tspan" => Some("tspan"),
        "textpath" => Some("textPath"),
        "image" => Some("image"),
        "clippath" => Some("clipPath"),
        "mask" => Some("mask"),
        "pattern" => Some("pattern"),
        "marker" => Some("marker"),
        "lineargradient" => Some("linearGradient"),
        "radialgradient" => Some("radialGradient"),
        "stop" => Some("stop"),
        "filter" => Some("filter"),
        "feblend" => Some("feBlend"),
        "fecolormatrix" => Some("feColorMatrix"),
        "fecomponenttransfer" => Some("feComponentTransfer"),
        "fecomposite" => Some("feComposite"),
        "feconvolvematrix" => Some("feConvolveMatrix"),
        "fediffuselighting" => Some("feDiffuseLighting"),
        "fedisplacementmap" => Some("feDisplacementMap"),
        "fedistantlight" => Some("feDistantLight"),
        "fedropshadow" => Some("feDropShadow"),
        "feflood" => Some("feFlood"),
        "fefunca" => Some("feFuncA"),
        "fefuncb" => Some("feFuncB"),
        "fefuncg" => Some("feFuncG"),
        "fefuncr" => Some("feFuncR"),
        "fegaussianblur" => Some("feGaussianBlur"),
        "femerge" => Some("feMerge"),
        "femergenode" => Some("feMergeNode"),
        "femorphology" => Some("feMorphology"),
        "feoffset" => Some("feOffset"),
        "fepointlight" => Some("fePointLight"),
        "fespecularlighting" => Some("feSpecularLighting"),
        "fespotlight" => Some("feSpotLight"),
        "fetile" => Some("feTile"),
        "feturbulence" => Some("feTurbulence"),
        "animate" => Some("animate"),
        "animatemotion" => Some("animateMotion"),
        "animatetransform" => Some("animateTransform"),
        "set" => Some("set"),
        "mpath" => Some("mpath"),
        _ => None,
    }
}

fn is_safe_svg_fragment_ref(value: &str) -> bool {
    let decoded = decode_html_entities(value);
    let trimmed = decoded.trim();
    let Some(id) = trimmed.strip_prefix('#') else {
        return false;
    };
    !id.is_empty()
        && id.len() <= 128
        && !id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
}

fn contains_unsafe_svg_scheme(value: &str) -> bool {
    let decoded = decode_html_entities(value);
    let compact: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    compact.contains("javascript:")
        || compact.contains("vbscript:")
        || compact.contains("data:text/html")
        || compact.contains("data:image/svg")
        || compact.contains("http://")
        || compact.contains("https://")
        || compact.contains("file://")
        || compact.starts_with("//")
}

fn sanitize_svg_css_urls(raw: &str) -> Option<String> {
    let decoded = decode_html_entities(raw);
    let compact: String = decoded
        .chars()
        .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    if compact.contains("@import")
        || compact.contains("expression(")
        || compact.contains("javascript:")
        || compact.contains("vbscript:")
        || compact.contains("-moz-binding")
        || compact.contains("behavior:")
    {
        return None;
    }

    let lower = decoded.to_ascii_lowercase();
    let mut scan = 0usize;
    while let Some(rel) = lower[scan..].find("url(") {
        let paren_start = scan + rel + 4;
        let close_rel = lower[paren_start..].find(')')?;
        let inner = decoded[paren_start..paren_start + close_rel]
            .trim()
            .trim_matches(['"', '\''])
            .trim();
        if !is_safe_svg_fragment_ref(inner) {
            return None;
        }
        scan = paren_start + close_rel + 1;
    }
    Some(decoded)
}

fn sanitize_svg_attr(
    tag: &str,
    raw_name: &str,
    local_name: &str,
    raw_val: &str,
) -> Option<(String, String)> {
    let lower_raw = raw_name.to_ascii_lowercase();
    let lower_local = local_name.to_ascii_lowercase();
    if lower_raw.starts_with("on") || lower_local.starts_with("on") {
        return None;
    }
    if matches!(
        lower_local.as_str(),
        "srcdoc" | "action" | "formaction" | "ping"
    ) {
        return None;
    }
    if !raw_name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
    {
        return None;
    }

    let decoded_val = decode_html_entities(raw_val);

    if lower_local == "href"
        || lower_raw == "xlink:href"
        || matches!(lower_local.as_str(), "src" | "data" | "poster")
    {
        let trimmed = decoded_val.trim();
        let allowed = if tag == "image" {
            is_safe_svg_fragment_ref(trimmed) || is_safe_raster_data_uri(trimmed)
        } else {
            is_safe_svg_fragment_ref(trimmed)
        };
        if !allowed {
            return None;
        }
        let emit_name = if lower_raw == "xlink:href" {
            "xlink:href"
        } else {
            "href"
        };
        return Some((emit_name.to_string(), trimmed.to_string()));
    }

    if matches!(
        tag,
        "animate" | "animateMotion" | "animateTransform" | "set"
    ) {
        if lower_local == "attributename" {
            let target = decoded_val.trim().to_ascii_lowercase();
            if target.starts_with("on")
                || matches!(
                    target.as_str(),
                    "href" | "xlink:href" | "src" | "data" | "action" | "formaction"
                )
            {
                return None;
            }
        }
        if matches!(lower_local.as_str(), "from" | "to" | "by" | "values")
            && contains_unsafe_svg_scheme(&decoded_val)
        {
            return None;
        }
    }

    if lower_local == "style"
        || matches!(
            lower_local.as_str(),
            "fill"
                | "stroke"
                | "clip-path"
                | "mask"
                | "filter"
                | "marker-start"
                | "marker-mid"
                | "marker-end"
                | "cursor"
        )
    {
        let clean_css = sanitize_svg_css_urls(&decoded_val)?;
        return Some((raw_name.to_string(), clean_css));
    }

    if contains_unsafe_svg_scheme(&decoded_val) {
        return None;
    }

    Some((raw_name.to_string(), decoded_val))
}

fn parse_svg_length_px(raw: &str) -> Option<u32> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let num_str = trimmed.strip_suffix("px").unwrap_or(&trimmed);
    let val: f64 = num_str.parse().ok()?;
    if val.is_finite() && val > 0.0 && val <= 16384.0 {
        Some(val.round().max(1.0) as u32)
    } else {
        None
    }
}

fn parse_svg_viewbox_dims(raw: &str) -> Option<(u32, u32)> {
    let nums: Vec<f64> = raw
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if nums.len() == 4
        && nums[2].is_finite()
        && nums[3].is_finite()
        && nums[2] > 0.0
        && nums[3] > 0.0
    {
        Some((
            nums[2].round().clamp(1.0, 16384.0) as u32,
            nums[3].round().clamp(1.0, 16384.0) as u32,
        ))
    } else {
        None
    }
}

/// Strictly sanitizes an SVG document: removes `<script>`, `<foreignObject>`, `<iframe>`,
/// `<object>`, `<embed>`, all `on*` event attributes, unsafe `javascript:`/`vbscript:`/`data:text/html`
/// URIs, and external `http://`/`https://` references while preserving safe `#id` fragments and geometry.
pub fn sanitize_svg(raw_svg: &str) -> Option<String> {
    sanitize_svg_with_dims(raw_svg).map(|(svg, _)| svg)
}

pub(super) fn sanitize_svg_with_dims(raw_svg: &str) -> Option<(String, Option<(u32, u32)>)> {
    let mut reader = quick_xml::Reader::from_str(raw_svg);
    reader.config_mut().trim_text(false);
    let mut out = String::with_capacity(raw_svg.len());
    let mut depth = 0usize;
    let mut skip_depth = 0usize;
    let mut in_style = false;
    let mut style_buf = String::new();
    let mut saw_root_svg = false;
    let mut dims: Option<(u32, u32)> = None;
    let mut open_stack: Vec<Option<&'static str>> = Vec::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(node)) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return None;
                }
                if skip_depth > 0 {
                    skip_depth += 1;
                    continue;
                }
                let qname = node.name();
                let raw_tag = qname.as_ref();
                let local_tag = raw_tag
                    .rsplit_once(':')
                    .map(|(_, l)| l)
                    .unwrap_or(raw_tag)
                    .to_ascii_lowercase();
                if DROPPED_SVG_SUBTREE_TAGS.contains(&local_tag.as_str()) {
                    skip_depth = 1;
                    continue;
                }
                let Some(canonical) = canonical_allowed_svg_tag(&local_tag) else {
                    open_stack.push(None);
                    continue;
                };
                if canonical == "svg" {
                    saw_root_svg = true;
                }
                if canonical == "style" {
                    in_style = true;
                    style_buf.clear();
                    open_stack.push(Some("style"));
                    out.push_str("<style>");
                    continue;
                }
                open_stack.push(Some(canonical));
                emit_sanitized_svg_tag(&mut out, canonical, &node, false, &mut dims);
            }
            Ok(Event::Empty(node)) => {
                if skip_depth > 0 {
                    continue;
                }
                let qname = node.name();
                let raw_tag = qname.as_ref();
                let local_tag = raw_tag
                    .rsplit_once(':')
                    .map(|(_, l)| l)
                    .unwrap_or(raw_tag)
                    .to_ascii_lowercase();
                if DROPPED_SVG_SUBTREE_TAGS.contains(&local_tag.as_str()) {
                    continue;
                }
                let Some(canonical) = canonical_allowed_svg_tag(&local_tag) else {
                    continue;
                };
                if canonical == "svg" {
                    saw_root_svg = true;
                }
                emit_sanitized_svg_tag(&mut out, canonical, &node, true, &mut dims);
            }
            Ok(Event::End(_)) => {
                depth = depth.saturating_sub(1);
                if skip_depth > 0 {
                    skip_depth -= 1;
                    continue;
                }
                if let Some(Some(canonical)) = open_stack.pop() {
                    if canonical == "style" && in_style {
                        if let Some(clean_css) = sanitize_svg_css_urls(&style_buf) {
                            out.push_str(&escape_html(&clean_css));
                        }
                        in_style = false;
                        style_buf.clear();
                    }
                    out.push_str(&format!("</{canonical}>"));
                }
            }
            Ok(Event::Text(text)) => {
                if skip_depth > 0 {
                    continue;
                }
                let content = text.xml10_content();
                if in_style {
                    style_buf.push_str(&content);
                } else {
                    out.push_str(&escape_html(&content));
                }
            }
            Ok(Event::CData(text)) => {
                if skip_depth > 0 {
                    continue;
                }
                let content = text.xml10_content();
                if in_style {
                    style_buf.push_str(&content);
                } else {
                    out.push_str(&escape_html(&content));
                }
            }
            Ok(Event::GeneralRef(reference)) => {
                if skip_depth > 0 {
                    continue;
                }
                if let Some(ch) = reference.resolve_char_ref().ok().flatten() {
                    let mut tmp = [0u8; 4];
                    let s = ch.encode_utf8(&mut tmp);
                    if in_style {
                        style_buf.push_str(s);
                    } else {
                        out.push_str(&escape_html(s));
                    }
                } else {
                    let name = reference.into_inner();
                    if let Some(resolved) = resolve_xml_entity(&name) {
                        if in_style {
                            style_buf.push_str(resolved);
                        } else {
                            out.push_str(&escape_html(resolved));
                        }
                    }
                }
            }
            Ok(Event::DocType(_) | Event::Comment(_) | Event::PI(_) | Event::Decl(_)) => {}
            Ok(Event::Eof) => break,
            Err(_) => return None,
        }
    }

    (saw_root_svg && !out.trim().is_empty()).then_some((out, dims))
}

fn emit_sanitized_svg_tag(
    out: &mut String,
    canonical: &str,
    node: &quick_xml::events::BytesStart<'_>,
    self_closing: bool,
    dims: &mut Option<(u32, u32)>,
) {
    out.push('<');
    out.push_str(canonical);
    let mut has_xmlns = false;
    let mut attr_w: Option<u32> = None;
    let mut attr_h: Option<u32> = None;
    let mut viewbox_dims: Option<(u32, u32)> = None;

    for attr in node.attributes().flatten() {
        let raw_name = attr.key.as_ref();
        let local_name = raw_name
            .rsplit_once(':')
            .map(|(_, l)| l)
            .unwrap_or(raw_name);
        let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        if raw_name.eq_ignore_ascii_case("xmlns") {
            has_xmlns = true;
            out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
            continue;
        }
        if raw_name.eq_ignore_ascii_case("xmlns:xlink") {
            out.push_str(" xmlns:xlink=\"http://www.w3.org/1999/xlink\"");
            continue;
        }
        let Some((clean_name, clean_val)) =
            sanitize_svg_attr(canonical, raw_name, local_name, &val)
        else {
            continue;
        };
        if canonical == "svg" {
            if clean_name.eq_ignore_ascii_case("width") {
                attr_w = parse_svg_length_px(&clean_val);
            } else if clean_name.eq_ignore_ascii_case("height") {
                attr_h = parse_svg_length_px(&clean_val);
            } else if clean_name.eq_ignore_ascii_case("viewBox") {
                viewbox_dims = parse_svg_viewbox_dims(&clean_val);
            }
        }
        out.push(' ');
        out.push_str(&clean_name);
        out.push_str("=\"");
        out.push_str(&escape_html(&clean_val));
        out.push('"');
    }

    if canonical == "svg" {
        if !has_xmlns {
            out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
        }
        if dims.is_none() {
            *dims = match (attr_w, attr_h) {
                (Some(w), Some(h)) => Some((w, h)),
                _ => viewbox_dims,
            };
        }
    }

    if self_closing {
        out.push_str("/>");
    } else {
        out.push('>');
    }
}

// MARK: - DOCX Extraction

pub(super) fn extract_docx_html_cancellable(
    bytes: &[u8],
    is_zh: bool,
    registry: &mut PreviewResourceRegistry,
    cancel: Option<(&AtomicU64, u64)>,
) -> Result<String, String> {
    if is_render_cancelled(cancel) {
        return Err("__cancelled__".to_string());
    }
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("invalid zip: {e}"))?;
    if archive.len() > MAX_DOCX_ENTRIES {
        return Err("DOCX contains too many archive parts".to_string());
    }

    let mut remaining_xml = MAX_DOCX_TOTAL_XML;
    let rels_xml = read_zip_utf8_optional(
        &mut archive,
        "_rels/.rels",
        MAX_DOCX_RELS_XML,
        &mut remaining_xml,
    )?;
    let main_part = rels_xml
        .as_deref()
        .and_then(find_main_document_part)
        .unwrap_or_else(|| "word/document.xml".to_string());

    let doc_rels_name = {
        let p = Path::new(&main_part);
        let dir = p.parent().and_then(|d| d.to_str()).unwrap_or("");
        let file = p
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("document.xml");
        if dir.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{dir}/_rels/{file}.rels")
        }
    };
    let doc_rels_xml = read_zip_utf8_optional(
        &mut archive,
        &doc_rels_name,
        MAX_DOCX_RELS_XML,
        &mut remaining_xml,
    )?;
    let media_map = doc_rels_xml
        .as_deref()
        .map(|xml| parse_docx_media_rels(xml, &main_part))
        .unwrap_or_default();

    let doc_xml = read_zip_utf8_optional(
        &mut archive,
        &main_part,
        MAX_DOCX_MAIN_XML,
        &mut remaining_xml,
    )?
    .ok_or_else(|| format!("missing {main_part}"))?;
    if is_render_cancelled(cancel) {
        return Err("__cancelled__".to_string());
    }

    let mut registered_media: HashMap<String, String> = HashMap::new();
    let mut att_count = 0usize;
    let mut att_total_bytes = 0usize;

    let mut register_media = |rel_id: &str| -> Option<String> {
        if is_render_cancelled(cancel) {
            return None;
        }
        if let Some(existing) = registered_media.get(rel_id) {
            return Some(existing.clone());
        }
        let target_part = media_map.get(rel_id)?;
        if att_count >= MAX_DOCX_ATTACHMENTS {
            return None;
        }
        let img_bytes =
            read_zip_bytes_optional(&mut archive, target_part, MAX_DOCX_ATTACHMENT_BYTES as u64)
                .ok()??;
        if img_bytes.is_empty()
            || att_total_bytes + img_bytes.len() > MAX_DOCX_TOTAL_ATTACHMENT_BYTES
        {
            return None;
        }
        let ext = Path::new(target_part)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        let mime = sniff_raster_image_mime(&img_bytes, Some(ext))?;
        att_count += 1;
        att_total_bytes += img_bytes.len();
        let tok = generate_random_hex(12);
        let key = format!("res/{tok}");
        registry.insert(key, mime.to_string(), img_bytes);
        let url = format!("{PREVIEW_ORIGIN}/res/{tok}");
        registered_media.insert(rel_id.to_string(), url.clone());
        Some(url)
    };

    render_word_xml_to_html_cancellable(&doc_xml, is_zh, &mut register_media, &|| {
        is_render_cancelled(cancel)
    })
}

fn read_zip_bytes_optional<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Option<Vec<u8>>, String> {
    let file = match archive.by_name(name) {
        Ok(f) => f,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => return Err(format!("open zip part {name}: {err}")),
    };
    if !file.is_file()
        || !matches!(
            file.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
        || file.size() > limit
    {
        return Ok(None);
    }
    let mut bytes = Vec::with_capacity((file.size() as usize).min(limit as usize));
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("read zip part {name}: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("zip part {name} exceeded decompression cap"));
    }
    Ok(Some(bytes))
}

pub(super) fn read_zip_utf8_optional<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
    remaining: &mut u64,
) -> Result<Option<String>, String> {
    let effective = limit.min(*remaining);
    let Some(bytes) = read_zip_bytes_optional(archive, name, effective)? else {
        return Ok(None);
    };
    *remaining = remaining.saturating_sub(bytes.len() as u64);
    Ok(decode_html_text(&bytes))
}

fn find_main_document_part(rels_xml: &str) -> Option<String> {
    let mut reader = NsReader::from_str(rels_xml);
    reader.config_mut().expand_empty_elements = true;
    loop {
        let (_, event) = reader.read_resolved_event().ok()?;
        match event {
            Event::Start(node) if node.local_name().as_ref() == "Relationship" => {
                let mut rel_type = None;
                let mut target = None;
                let mut external = false;
                for attr in node.attributes().flatten() {
                    let key = attr.key.local_name();
                    let val = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .ok()
                        .map(|s| s.into_owned());
                    if key.as_ref() == "Type" {
                        rel_type = val;
                    } else if key.as_ref() == "Target" {
                        target = val;
                    } else if key.as_ref() == "TargetMode"
                        && val.as_deref().is_some_and(|v| v != "Internal")
                    {
                        external = true;
                    }
                }
                if !external
                    && matches!(
                        rel_type.as_deref(),
                        Some(
                            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"
                                | "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
                        )
                    )
                    && let Some(t) = target
                    && let Some(clean) = normalize_zip_rel_path("", &t)
                {
                    return Some(clean);
                }
            }
            Event::DocType(_) => return None,
            Event::Eof => break,
            _ => {}
        }
    }
    None
}

fn parse_docx_media_rels(rels_xml: &str, main_part: &str) -> HashMap<String, String> {
    let base_dir = Path::new(main_part)
        .parent()
        .and_then(|p| p.to_str())
        .unwrap_or("word");
    let mut map = HashMap::new();
    let mut reader = NsReader::from_str(rels_xml);
    reader.config_mut().expand_empty_elements = true;
    while let Ok((_, event)) = reader.read_resolved_event() {
        match event {
            Event::Start(node) if node.local_name().as_ref() == "Relationship" => {
                let mut id = None;
                let mut target = None;
                let mut rel_type = None;
                let mut external = false;
                for attr in node.attributes().flatten() {
                    let key = attr.key.local_name();
                    let val = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .ok()
                        .map(|s| s.into_owned());
                    match key.as_ref() {
                        "Id" => id = val,
                        "Target" => target = val,
                        "Type" => rel_type = val,
                        "TargetMode" if val.as_deref().is_some_and(|v| v != "Internal") => {
                            external = true;
                        }
                        _ => {}
                    }
                }
                if !external
                    && rel_type.as_deref().is_some_and(|t| t.ends_with("/image"))
                    && let (Some(id), Some(t)) = (id, target)
                    && let Some(norm) = normalize_zip_rel_path(base_dir, &t)
                {
                    map.insert(id, norm);
                }
            }
            Event::DocType(_) | Event::Eof => break,
            _ => {}
        }
    }
    map
}

fn normalize_zip_rel_path(base_dir: &str, target: &str) -> Option<String> {
    if target.contains(['\\', ':', '#', '?']) || target.chars().any(char::is_control) {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    let raw = if let Some(stripped) = target.strip_prefix('/') {
        stripped
    } else {
        for seg in base_dir.split('/').filter(|s| !s.is_empty()) {
            parts.push(seg);
        }
        target
    };
    for seg in raw.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if seg == ".." {
            parts.pop()?;
        } else {
            parts.push(seg);
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[derive(Default)]
struct RunStyle {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
}

pub(super) fn render_word_xml_to_html_cancellable(
    xml: &str,
    is_zh: bool,
    register_media: &mut dyn FnMut(&str) -> Option<String>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<String, String> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;

    let mut out = String::new();
    let mut depth = 0usize;
    let mut in_body = false;
    let mut in_paragraph = false;
    let mut in_ppr = false;
    let mut in_run = false;
    let mut in_rpr = false;
    let mut in_text = false;
    let mut in_list = false;
    let mut is_list_item = false;
    let mut table_depth = 0usize;
    let mut in_tr = false;
    let mut in_tc = false;
    let mut truncated = false;
    let mut event_ticks = 0usize;
    let mut p_tag = String::from("p");
    let mut p_buf = String::new();
    let mut run_style = RunStyle::default();
    let mut run_buf = String::new();

    let flush_run = |p_buf: &mut String, run_buf: &mut String, style: &RunStyle| {
        if run_buf.is_empty() {
            return;
        }
        let mut snippet = std::mem::take(run_buf);
        if style.bold {
            snippet = format!("<strong>{snippet}</strong>");
        }
        if style.italic {
            snippet = format!("<em>{snippet}</em>");
        }
        if style.underline {
            snippet = format!("<u>{snippet}</u>");
        }
        if style.strike {
            snippet = format!("<del>{snippet}</del>");
        }
        p_buf.push_str(&snippet);
    };

    loop {
        event_ticks = event_ticks.wrapping_add(1);
        if (event_ticks & 0xFF) == 0 && is_cancelled() {
            return Err("__cancelled__".to_string());
        }
        let (ns, event) = reader
            .read_resolved_event()
            .map_err(|e| format!("XML error: {e}"))?;
        let is_word = matches!(
            ns,
            ResolveResult::Bound(uri)
                if uri.0 == "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                    || uri.0 == "http://purl.oclc.org/ooxml/wordprocessingml/main"
        );
        match event {
            Event::Start(node) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err("DOCX XML nesting exceeded limit".to_string());
                }
                let local = node.local_name();
                if is_word && local.as_ref() == "body" {
                    in_body = true;
                    continue;
                }
                if !in_body {
                    continue;
                }
                if is_word {
                    match local.as_ref() {
                        "tbl" => {
                            if in_list {
                                out.push_str("</ul>");
                                in_list = false;
                            }
                            table_depth += 1;
                            out.push_str("<div class=\"lumen-table-wrap\"><table><tbody>");
                        }
                        "tr" => {
                            in_tr = true;
                            out.push_str("<tr>");
                        }
                        "tc" => {
                            in_tc = true;
                            out.push_str("<td>");
                        }
                        "p" => {
                            in_paragraph = true;
                            p_tag = "p".to_string();
                            is_list_item = false;
                            p_buf.clear();
                        }
                        "pPr" if in_paragraph => in_ppr = true,
                        "pStyle" if in_ppr => {
                            for attr in node.attributes().flatten() {
                                if attr.key.local_name().as_ref() == "val"
                                    && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
                                {
                                    p_tag = docx_style_to_tag(&val);
                                }
                            }
                        }
                        "numPr" if in_ppr => {
                            is_list_item = true;
                        }
                        "r" if in_paragraph => {
                            in_run = true;
                            run_style = RunStyle::default();
                            run_buf.clear();
                        }
                        "rPr" if in_run => in_rpr = true,
                        "b" if in_rpr => run_style.bold = docx_toggle_attr(&node),
                        "i" if in_rpr => run_style.italic = docx_toggle_attr(&node),
                        "u" if in_rpr => {
                            let val = node
                                .attributes()
                                .flatten()
                                .find(|a| a.key.local_name().as_ref() == "val")
                                .and_then(|a| a.normalized_value(XmlVersion::Implicit1_0).ok());
                            run_style.underline = val.as_deref() != Some("none");
                        }
                        "strike" | "dstrike" if in_rpr => {
                            run_style.strike = docx_toggle_attr(&node);
                        }
                        "t" if in_run => in_text = true,
                        "tab" if in_run => run_buf.push_str("&emsp;"),
                        "br" | "cr" if in_run => run_buf.push_str("<br>"),
                        _ => {}
                    }
                } else if in_paragraph {
                    // DrawingML `<a:blip r:embed="rId...">` or VML `<v:imagedata r:id="rId...">`
                    let lname = local.as_ref();
                    if lname == "blip" || lname == "imagedata" {
                        let mut rel_id = None;
                        for attr in node.attributes().flatten() {
                            let key = attr.key.local_name();
                            if (key.as_ref() == "embed" || key.as_ref() == "id")
                                && let Ok(v) = attr.normalized_value(XmlVersion::Implicit1_0)
                            {
                                rel_id = Some(v.into_owned());
                                break;
                            }
                        }
                        if let Some(id) = rel_id {
                            let img_alt = l10n(is_zh, "图片", "Image");
                            if let Some(url) = register_media(&id) {
                                run_buf.push_str(&format!(
                                    "<img class=\"lumen-docx-img\" src=\"{}\" alt=\"{img_alt}\">",
                                    escape_html(&url)
                                ));
                            } else {
                                run_buf.push_str(&format!(
                                    "<span class=\"lumen-img-fallback\">{img_alt}</span>"
                                ));
                            }
                        }
                    }
                }
            }
            Event::End(node) => {
                let local = node.local_name();
                if in_body && is_word {
                    match local.as_ref() {
                        "body" => in_body = false,
                        "t" => in_text = false,
                        "rPr" => in_rpr = false,
                        "r" => {
                            flush_run(&mut p_buf, &mut run_buf, &run_style);
                            in_run = false;
                        }
                        "pPr" => in_ppr = false,
                        "p" => {
                            if is_list_item && p_tag == "p" {
                                if !in_list {
                                    out.push_str("<ul>");
                                    in_list = true;
                                }
                                out.push_str("<li>");
                                out.push_str(&p_buf);
                                out.push_str("</li>");
                            } else {
                                if in_list {
                                    out.push_str("</ul>");
                                    in_list = false;
                                }
                                let content = if p_buf.is_empty() { "&nbsp;" } else { &p_buf };
                                out.push_str(&format!("<{p_tag}>{content}</{p_tag}>"));
                            }
                            in_paragraph = false;
                            if out.len() >= MAX_DOCX_PREVIEW_HTML_BYTES {
                                truncated = true;
                                break;
                            }
                        }
                        "tc" => {
                            if in_list {
                                out.push_str("</ul>");
                                in_list = false;
                            }
                            in_tc = false;
                            out.push_str("</td>");
                        }
                        "tr" => {
                            in_tr = false;
                            out.push_str("</tr>");
                        }
                        "tbl" => {
                            table_depth = table_depth.saturating_sub(1);
                            out.push_str("</tbody></table></div>");
                        }
                        _ => {}
                    }
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(text) if in_text => {
                run_buf.push_str(&escape_html(&text.xml10_content()));
            }
            Event::CData(text) if in_text => {
                run_buf.push_str(&escape_html(&text.xml10_content()));
            }
            Event::GeneralRef(reference) if in_text => {
                if let Some(ch) = reference
                    .resolve_char_ref()
                    .map_err(|e| format!("invalid XML char ref: {e}"))?
                {
                    let mut tmp = [0u8; 4];
                    run_buf.push_str(&escape_html(ch.encode_utf8(&mut tmp)));
                } else {
                    let name = reference.into_inner();
                    let resolved = resolve_xml_entity(&name)
                        .ok_or_else(|| "custom XML entities are forbidden".to_string())?;
                    run_buf.push_str(&escape_html(resolved));
                }
            }
            Event::DocType(_) => return Err("DTD is forbidden in DOCX XML".to_string()),
            Event::Eof => break,
            _ => {}
        }
    }
    if in_list {
        out.push_str("</ul>");
    }
    if in_tc {
        out.push_str("</td>");
    }
    if in_tr {
        out.push_str("</tr>");
    }
    for _ in 0..table_depth {
        out.push_str("</tbody></table></div>");
    }
    if truncated {
        let note = l10n(
            is_zh,
            "文档较长，已展示前段内容，按 Enter 使用 Word 查看完整文档",
            "Document is long; showing opening section. Press Enter to open in Word.",
        );
        out.push_str(&format!("<div class=\"lumen-truncated-note\">{note}</div>"));
    }
    Ok(out)
}

fn docx_toggle_attr(node: &quick_xml::events::BytesStart<'_>) -> bool {
    for attr in node.attributes().flatten() {
        if attr.key.local_name().as_ref() == "val"
            && let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0)
        {
            return !matches!(val.as_ref(), "0" | "false" | "off");
        }
    }
    true
}

fn docx_style_to_tag(style: &str) -> String {
    let lower = style.to_ascii_lowercase();
    if lower == "title" {
        return "h1".to_string();
    }
    if lower == "subtitle" {
        return "h2".to_string();
    }
    for lvl in 1..=6 {
        if lower == format!("heading{lvl}")
            || lower == format!("heading {lvl}")
            || lower == format!("h{lvl}")
        {
            return format!("h{lvl}");
        }
    }
    "p".to_string()
}

pub(super) fn is_safe_raster_data_uri(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    let allowed = [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/jpg;base64,",
        "data:image/gif;base64,",
        "data:image/webp;base64,",
        "data:image/bmp;base64,",
    ];
    let Some(prefix) = allowed.iter().find(|&&p| lower.starts_with(p)) else {
        return false;
    };
    let payload = &uri[prefix.len()..];
    !payload.is_empty()
        && payload
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '\r' | '\n'))
}

pub(super) fn file_display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

pub(super) fn decode_utf8_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.contains(&0) {
        return None;
    }
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    std::str::from_utf8(slice).ok().map(str::to_string)
}

pub(super) fn decode_html_text(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let decoded = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        String::from_utf16(&units).ok()?
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes)
            .collect();
        String::from_utf16(&units).ok()?
    } else {
        let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        String::from_utf8_lossy(slice).into_owned()
    };
    let clean = decoded.replace('\0', "");
    (!clean.trim().is_empty()).then_some(clean)
}

pub(super) fn decode_html_entities(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&'
            && let Some(semi) = bytes[i..]
                .iter()
                .position(|&b| b == b';')
                .filter(|&p| p <= 12)
        {
            let entity = &value[i + 1..i + semi];
            if let Some(decoded) = match entity {
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "lt" => Some('<'),
                "gt" => Some('>'),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            } {
                out.push(decoded);
                i += semi + 1;
                continue;
            }
        }
        let ch = value[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub(super) fn percent_decode(input: &str) -> String {
    let mut out = Vec::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(super) fn url_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("//"))?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.is_empty()).then_some(host)
}

pub(super) fn extract_query_needles(query: Option<&str>) -> Vec<String> {
    let Some(raw) = query.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let mut tokens: Vec<String> = raw
        .split_whitespace()
        .map(|w| w.trim_matches(['"', '\'', '“', '”', '‘', '’']).to_string())
        .filter(|t| {
            let l = t.to_ascii_lowercase();
            !l.is_empty()
                && !l.starts_with("kind:")
                && !l.starts_with("path:")
                && !l.starts_with("ext:")
                && !t.starts_with('/')
                && !t.starts_with("~/")
        })
        .collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let phrase = tokens.join(" ");
    if phrase.chars().count() >= 2 || contains_cjk(&phrase) {
        let key = phrase.to_lowercase();
        if seen.insert(key) {
            out.push(phrase);
        }
    }
    tokens.sort_by_key(|t| std::cmp::Reverse(t.len()));
    for tok in tokens {
        let min_chars = if contains_cjk(&tok) { 1 } else { 2 };
        if tok.chars().count() >= min_chars && seen.insert(tok.to_lowercase()) && out.len() < 16 {
            out.push(tok);
        }
    }
    out
}

fn contains_cjk(s: &str) -> bool {
    s.chars().any(|ch| {
        matches!(
            ch as u32,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
        )
    })
}

pub(super) fn highlight_text_to_html(
    text: &str,
    needles: &[String],
    match_count: &mut usize,
    active_set: &mut bool,
) -> String {
    if needles.is_empty() || *match_count >= MAX_HIGHLIGHT_MARKS {
        return escape_html(text);
    }
    let lower = text.to_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for needle in needles {
        let nl = needle.to_lowercase();
        if nl.is_empty() {
            continue;
        }
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find(&nl) {
            let start = pos + rel;
            let end = start + nl.len();
            if text.is_char_boundary(start)
                && text.is_char_boundary(end)
                && !ranges.iter().any(|&(s, e)| start < e && end > s)
            {
                ranges.push((start, end));
            }
            pos = end;
        }
    }
    if ranges.is_empty() {
        return escape_html(text);
    }
    ranges.sort_by_key(|r| r.0);

    let mut out = String::with_capacity(text.len() + ranges.len() * 32);
    let mut cursor = 0usize;
    for (start, end) in ranges {
        if *match_count >= MAX_HIGHLIGHT_MARKS {
            break;
        }
        if start > cursor {
            out.push_str(&escape_html(&text[cursor..start]));
        }
        let cls = if !*active_set {
            *active_set = true;
            "lumen-hit lumen-hit-active"
        } else {
            "lumen-hit"
        };
        out.push_str(&format!(
            "<mark class=\"{cls}\">{}</mark>",
            escape_html(&text[start..end])
        ));
        *match_count += 1;
        cursor = end;
    }
    if cursor < text.len() {
        out.push_str(&escape_html(&text[cursor..]));
    }
    out
}

pub(super) fn count_html_text_matches(html: &str, needles: &[String]) -> usize {
    if needles.is_empty() {
        return 0;
    }
    let mut plain = String::with_capacity(html.len());
    let mut in_tag = false;
    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
            plain.push(' ');
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            plain.push(ch);
        }
    }
    let decoded = decode_html_entities(&plain);
    let lower = decoded.to_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for needle in needles {
        let nl = needle.to_lowercase();
        if nl.is_empty() {
            continue;
        }
        let mut pos = 0usize;
        while let Some(rel) = lower[pos..].find(&nl) {
            let start = pos + rel;
            let end = start + nl.len();
            if !ranges.iter().any(|&(s, e)| start < e && end > s) {
                ranges.push((start, end));
                if ranges.len() >= MAX_HIGHLIGHT_MARKS {
                    return ranges.len();
                }
            }
            pos = end;
        }
    }
    ranges.len()
}

pub(super) fn encode_json_string_array(values: &[String]) -> String {
    serde_json::to_string(values)
        .unwrap_or_else(|_| "[]".to_string())
        .replace("</", "<\\/")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub(super) fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
