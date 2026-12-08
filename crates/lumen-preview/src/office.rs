//! Safe pure-Rust OOXML extractors for DOCX structured previews and XLSX spreadsheet
//! preview models (eliminating `preview_xlsx_via_ffi` in Wave 2).

use anyhow::{Context, Result, bail, ensure};
use quick_xml::{
    XmlVersion, escape::resolve_xml_entity, events::Event, name::ResolveResult, reader::NsReader,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, SeekFrom};
use zip::{CompressionMethod, ZipArchive, result::ZipError};

const MAX_ARCHIVE: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_XML_BYTES: u64 = 32 * 1024 * 1024;
const MAX_RELATIONSHIPS: u64 = 128 * 1024;
const MAX_MAIN_XML: u64 = 8 * 1024 * 1024;
const MAX_SHARED_STRINGS_XML: u64 = 16 * 1024 * 1024;
const MAX_SHEET_XML: u64 = 16 * 1024 * 1024;
const MAX_WORKBOOK_XML: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_XML_DEPTH: usize = 128;
const MAX_OFFICE_PARTS: usize = 128;

const MAX_DOCX_BLOCKS: usize = 4_000;
const MAX_DOCX_TEXT_BYTES: usize = 2 * 1024 * 1024;

const MAX_PREVIEW_SHEETS: usize = 24;
const MAX_PREVIEW_ROWS: usize = 1500;
const MAX_PREVIEW_COLS: usize = 64;
const MAX_CELL_CHARS: usize = 500;
const MAX_TOTAL_CELLS: usize = 40_000;

const PACKAGE_RELATIONSHIPS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const OFFICE_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
const STRICT_OFFICE_DOCUMENT: &str =
    "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument";
const WORD: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const STRICT_WORD: &str = "http://purl.oclc.org/ooxml/wordprocessingml/main";

/// Structured block extracted from a DOCX main document body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DocxBlock {
    Heading { level: u8, text: String },
    Paragraph { text: String },
    Table { rows: Vec<Vec<String>> },
}

/// Structured preview model extracted from a `.docx` package.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocxPreview {
    pub blocks: Vec<DocxBlock>,
    pub plain_text: String,
    pub truncated: bool,
}

/// Safe Rust spreadsheet preview model for `.xlsx` workbooks.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XlsxPreviewModel {
    pub sheets: Vec<XlsxPreviewSheet>,
}

/// Single worksheet in [`XlsxPreviewModel`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct XlsxPreviewSheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

#[derive(Default)]
struct XmlScratch {
    bytes: Vec<u8>,
    utf16: Vec<u16>,
    xml: String,
}

fn stream_len<R: Seek>(reader: &mut R) -> Result<u64> {
    let len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    Ok(len)
}

fn xml_reader(xml: &str) -> NsReader<&[u8]> {
    let mut reader = NsReader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    reader
}

fn xml_part_str<'a, R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
    remaining_xml: &mut u64,
    scratch: &'a mut XmlScratch,
) -> Result<&'a str> {
    let file = archive.by_name(name).context("missing Office XML part")?;
    decode_xml_entry_str(file, limit, remaining_xml, scratch)
}

fn optional_xml_part_str<'a, R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
    remaining_xml: &mut u64,
    scratch: &'a mut XmlScratch,
) -> Result<Option<&'a str>> {
    match archive.by_name(name) {
        Ok(file) => decode_xml_entry_str(file, limit, remaining_xml, scratch).map(Some),
        Err(ZipError::FileNotFound) => Ok(None),
        Err(error) => Err(error).context("open Office XML part"),
    }
}

fn decode_xml_entry_str<'a, R: Read>(
    file: zip::read::ZipFile<'_, R>,
    limit: u64,
    remaining_xml: &mut u64,
    scratch: &'a mut XmlScratch,
) -> Result<&'a str> {
    ensure!(
        file.is_file()
            && matches!(
                file.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
            && file.size() <= limit,
        "unsupported Office part or XML size exceeds limit"
    );
    ensure!(
        file.size() <= *remaining_xml,
        "Office XML exceeds aggregate decompression budget"
    );
    let cap = limit.min(*remaining_xml);
    scratch.bytes.clear();
    let reserve_hint = usize::try_from(file.size().min(cap))
        .unwrap_or(0)
        .min(1024 * 1024);
    if scratch.bytes.capacity() < reserve_hint {
        scratch
            .bytes
            .reserve(reserve_hint - scratch.bytes.capacity());
    }
    file.take(cap + 1).read_to_end(&mut scratch.bytes)?;
    ensure!(
        scratch.bytes.len() as u64 <= limit,
        "Office XML exceeds decompression limit"
    );
    ensure!(
        scratch.bytes.len() as u64 <= *remaining_xml,
        "Office XML exceeds aggregate decompression budget"
    );
    *remaining_xml -= scratch.bytes.len() as u64;

    if let Some(marker) = scratch.bytes.first_chunk::<2>() {
        let decode = match marker {
            [0xff, 0xfe] => Some(u16::from_le_bytes as fn([u8; 2]) -> u16),
            [0xfe, 0xff] => Some(u16::from_be_bytes as fn([u8; 2]) -> u16),
            _ => None,
        };
        if let Some(decode) = decode {
            let (units, remainder) = scratch.bytes[2..].as_chunks::<2>();
            ensure!(remainder.is_empty(), "truncated UTF-16 Office XML");
            scratch.utf16.clear();
            scratch.utf16.extend(units.iter().copied().map(decode));
            scratch.xml.clear();
            for ch in char::decode_utf16(scratch.utf16.iter().copied()) {
                scratch.xml.push(ch?);
            }
            return Ok(scratch.xml.as_str());
        }
    }
    Ok(std::str::from_utf8(&scratch.bytes)?)
}

fn push_xml_ref(out: &mut String, reference: quick_xml::events::BytesRef<'_>) -> Result<()> {
    if let Some(ch) = reference.resolve_char_ref()? {
        out.push(ch);
    } else {
        let name = reference.into_inner();
        let value =
            resolve_xml_entity(&name).context("custom XML entities are forbidden in Office XML")?;
        out.push_str(value);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// DOCX Structured Preview Extractor
// ---------------------------------------------------------------------------

/// Extracts structured headings, paragraphs, tables, and bounded plain text from a `.docx` slice.
pub fn extract_docx_preview(bytes: &[u8]) -> Result<DocxPreview> {
    ensure!(
        bytes.len() as u64 <= MAX_ARCHIVE,
        "DOCX exceeds the archive limit"
    );
    extract_docx_preview_from_reader(Cursor::new(bytes))
}

/// Extracts a structured [`DocxPreview`] directly from a seekable reader.
pub fn extract_docx_preview_from_reader<R: Read + Seek>(mut reader: R) -> Result<DocxPreview> {
    ensure!(
        stream_len(&mut reader)? <= MAX_ARCHIVE,
        "DOCX exceeds the archive limit"
    );
    let mut archive = ZipArchive::new(reader).context("open DOCX archive")?;
    ensure!(archive.len() <= MAX_ENTRIES, "DOCX has too many parts");
    let mut remaining_xml = MAX_TOTAL_XML_BYTES;
    let mut scratch = XmlScratch::default();
    let main = {
        let relationships = xml_part_str(
            &mut archive,
            "_rels/.rels",
            MAX_RELATIONSHIPS,
            &mut remaining_xml,
            &mut scratch,
        )?;
        docx_main_part(relationships)?
    };
    let xml = xml_part_str(
        &mut archive,
        &main,
        MAX_MAIN_XML,
        &mut remaining_xml,
        &mut scratch,
    )?;
    parse_docx_document(xml)
}

fn docx_main_part(xml: &str) -> Result<String> {
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut root = false;
    let mut main = None;
    loop {
        let (namespace, event) = reader.read_resolved_event()?;
        let package =
            matches!(namespace, ResolveResult::Bound(ns) if ns.0 == PACKAGE_RELATIONSHIPS);
        match event {
            Event::Start(node) => {
                depth += 1;
                ensure!(depth <= MAX_XML_DEPTH, "DOCX XML nesting exceeds limit");
                let name = node.local_name();
                if depth == 1 {
                    ensure!(
                        !root && package && name.as_ref() == "Relationships",
                        "invalid DOCX package relationships"
                    );
                    root = true;
                }
                if depth == 2 && package && name.as_ref() == "Relationship" {
                    let attr_val = |key: &str| -> Result<Option<String>> {
                        node.try_get_attribute(key)?
                            .map(|value| {
                                value
                                    .normalized_value(XmlVersion::Implicit1_0)
                                    .map(|s| s.into_owned())
                                    .map_err(Into::into)
                            })
                            .transpose()
                    };
                    if matches!(
                        attr_val("Type")?.as_deref(),
                        Some(OFFICE_DOCUMENT | STRICT_OFFICE_DOCUMENT)
                    ) {
                        ensure!(main.is_none(), "ambiguous DOCX main document relationship");
                        ensure!(
                            matches!(attr_val("TargetMode")?.as_deref(), None | Some("Internal")),
                            "external DOCX main document relationship"
                        );
                        let target =
                            attr_val("Target")?.context("missing DOCX main document target")?;
                        let part = target.strip_prefix('/').unwrap_or(&target);
                        ensure!(
                            !part.contains(['\\', ':', '#', '?'])
                                && !part.chars().any(char::is_control)
                                && part.split('/').all(|c| !matches!(c, "" | "." | "..")),
                            "invalid DOCX main document target"
                        );
                        main = Some(part.to_owned());
                    }
                }
            }
            Event::End(_) => depth -= 1,
            Event::DocType(_) => bail!("DTD is forbidden in DOCX XML"),
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(depth == 0, "unclosed DOCX package relationships");
    main.context("missing DOCX main document relationship")
}

fn heading_level_from_style(style_val: &str) -> Option<u8> {
    let lower = style_val.trim().to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("heading") {
        let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u8>()
            && (1..=6).contains(&n)
        {
            return Some(n);
        }
    } else if lower == "title" {
        return Some(1);
    } else if lower == "subtitle" {
        return Some(2);
    }
    None
}

fn parse_docx_document(xml: &str) -> Result<DocxPreview> {
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut root = false;
    let mut seen_body = false;
    let mut in_body = false;

    let mut in_table = false;
    let mut table_depth = 0usize;
    let mut current_table: Vec<Vec<String>> = Vec::new();
    let mut current_row: Vec<String> = Vec::new();
    let mut current_cell = String::new();
    let mut in_cell = false;

    let mut paragraph_depth = 0usize;
    let mut current_para = String::new();
    let mut current_heading: Option<u8> = None;
    let mut reading_text = false;

    let mut blocks: Vec<DocxBlock> = Vec::new();
    let mut plain_text = String::new();
    let mut truncated = false;

    let append_plain = |plain: &mut String, piece: &str, truncated: &mut bool| {
        if piece.is_empty() || *truncated {
            return;
        }
        let sep = if plain.is_empty() { "" } else { "\n\n" };
        if plain.len() + sep.len() + piece.len() > MAX_DOCX_TEXT_BYTES {
            *truncated = true;
            return;
        }
        plain.push_str(sep);
        plain.push_str(piece);
    };

    loop {
        let (namespace, event) = reader.read_resolved_event()?;
        let word =
            matches!(namespace, ResolveResult::Bound(ns) if matches!(ns.0, WORD | STRICT_WORD));
        match event {
            Event::Start(node) => {
                depth += 1;
                ensure!(
                    depth <= MAX_XML_DEPTH && !reading_text,
                    "invalid DOCX text element or nesting"
                );
                let name = node.local_name();
                if depth == 1 {
                    ensure!(
                        !root && word && name.as_ref() == "document",
                        "invalid DOCX main document"
                    );
                    root = true;
                }
                if depth == 2 && word && name.as_ref() == "body" {
                    ensure!(!seen_body, "duplicate DOCX body");
                    seen_body = true;
                    in_body = true;
                }
                if in_body && word {
                    match name.as_ref() {
                        "tbl" if !in_table => {
                            in_table = true;
                            table_depth = depth;
                            current_table.clear();
                        }
                        "tr" if in_table => {
                            current_row.clear();
                        }
                        "tc" if in_table => {
                            in_cell = true;
                            current_cell.clear();
                        }
                        "p" => {
                            paragraph_depth += 1;
                            if paragraph_depth == 1 {
                                current_para.clear();
                                current_heading = None;
                            }
                        }
                        "pStyle" if paragraph_depth == 1 && !in_cell => {
                            for attr in node.attributes().flatten() {
                                if attr.key.local_name().as_ref() == "val"
                                    && let Ok(v) = attr.normalized_value(XmlVersion::Implicit1_0)
                                    && let Some(lvl) = heading_level_from_style(&v)
                                {
                                    current_heading = Some(lvl);
                                }
                            }
                        }
                        "t" if paragraph_depth > 0 => reading_text = true,
                        "tab" if paragraph_depth > 0 => current_para.push('\t'),
                        "br" | "cr" if paragraph_depth > 0 => current_para.push('\n'),
                        _ => {}
                    }
                }
            }
            Event::End(node) => {
                if in_body && word {
                    match node.local_name().as_ref() {
                        "body" if depth == 2 => in_body = false,
                        "t" => reading_text = false,
                        "p" if paragraph_depth > 0 => {
                            paragraph_depth -= 1;
                            if paragraph_depth == 0 {
                                let text = current_para.trim().to_string();
                                if in_cell {
                                    if !text.is_empty() {
                                        if !current_cell.is_empty() {
                                            current_cell.push('\n');
                                        }
                                        current_cell.push_str(&text);
                                    }
                                } else if !text.is_empty() {
                                    append_plain(&mut plain_text, &text, &mut truncated);
                                    if blocks.len() < MAX_DOCX_BLOCKS {
                                        if let Some(level) = current_heading {
                                            blocks.push(DocxBlock::Heading { level, text });
                                        } else {
                                            blocks.push(DocxBlock::Paragraph { text });
                                        }
                                    } else {
                                        truncated = true;
                                    }
                                }
                                current_para.clear();
                                current_heading = None;
                            }
                        }
                        "tc" if in_table && in_cell => {
                            in_cell = false;
                            current_row.push(std::mem::take(&mut current_cell));
                        }
                        "tr" if in_table => {
                            if !current_row.is_empty() {
                                let row_text = current_row.join("\t");
                                append_plain(&mut plain_text, &row_text, &mut truncated);
                                current_table.push(std::mem::take(&mut current_row));
                            }
                        }
                        "tbl" if in_table && depth == table_depth => {
                            in_table = false;
                            if !current_table.is_empty() {
                                if blocks.len() < MAX_DOCX_BLOCKS {
                                    blocks.push(DocxBlock::Table {
                                        rows: std::mem::take(&mut current_table),
                                    });
                                } else {
                                    current_table.clear();
                                    truncated = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                depth -= 1;
            }
            Event::Text(text) if reading_text => {
                current_para.push_str(&text.xml10_content());
            }
            Event::CData(text) if reading_text => {
                current_para.push_str(&text.xml10_content());
            }
            Event::GeneralRef(reference) if reading_text => {
                push_xml_ref(&mut current_para, reference)?;
            }
            Event::DocType(_) => bail!("DTD is forbidden in DOCX XML"),
            Event::Eof => break,
            _ => {}
        }
    }
    ensure!(depth == 0 && seen_body, "missing or unclosed DOCX body");
    Ok(DocxPreview {
        blocks,
        plain_text,
        truncated,
    })
}

// ---------------------------------------------------------------------------
// Safe Rust XLSX Preview Model Extractor
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum CellType {
    Other,
    Shared,
    Boolean,
    InlineStr,
}

impl CellType {
    fn from_attr(value: &str) -> Self {
        match value {
            "s" => Self::Shared,
            "b" => Self::Boolean,
            "inlineStr" => Self::InlineStr,
            _ => Self::Other,
        }
    }
}

fn numbered_parts<R: Read + Seek>(
    archive: &ZipArchive<R>,
    prefix: &str,
    suffix: &str,
) -> Vec<String> {
    let mut parts: Vec<(u32, String)> = archive
        .file_names()
        .filter_map(|name| {
            let name = name.ok()?;
            let middle = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
            let number = middle.parse::<u32>().ok()?;
            Some((number, name.into_owned()))
        })
        .collect();
    parts.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    parts
        .into_iter()
        .take(MAX_OFFICE_PARTS)
        .map(|(_, name)| name)
        .collect()
}

fn parse_shared_strings(xml: &str) -> Result<Vec<String>> {
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut in_si = false;
    let mut in_t = false;
    let mut current = String::new();
    let mut strings = Vec::new();
    loop {
        let (_, event) = reader.read_resolved_event()?;
        match event {
            Event::Start(node) => {
                depth += 1;
                ensure!(depth <= MAX_XML_DEPTH, "XLSX XML nesting exceeds limit");
                match node.local_name().as_ref() {
                    "si" => {
                        in_si = true;
                        current.clear();
                    }
                    "t" if in_si => in_t = true,
                    _ => {}
                }
            }
            Event::End(node) => {
                match node.local_name().as_ref() {
                    "t" => in_t = false,
                    "si" if in_si => {
                        in_si = false;
                        strings.push(std::mem::take(&mut current));
                    }
                    _ => {}
                }
                depth -= 1;
            }
            Event::Text(text) if in_t => current.push_str(&text.xml10_content()),
            Event::CData(text) if in_t => current.push_str(&text.xml10_content()),
            Event::GeneralRef(reference) if in_t => push_xml_ref(&mut current, reference)?,
            Event::DocType(_) => bail!("DTD is forbidden in XLSX XML"),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(strings)
}

fn normalize_workbook_target(target: &str) -> Option<String> {
    let trimmed = target.trim().strip_prefix('/').unwrap_or(target.trim());
    if trimmed.is_empty()
        || trimmed.contains(['\\', ':', '#', '?'])
        || trimmed.chars().any(char::is_control)
        || trimmed
            .split('/')
            .any(|component| matches!(component, "" | "." | ".."))
    {
        return None;
    }
    if trimmed.starts_with("xl/") {
        Some(trimmed.to_owned())
    } else {
        Some(format!("xl/{trimmed}"))
    }
}

fn parse_workbook_rels(xml: &str) -> Result<HashMap<String, String>> {
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut rels = HashMap::new();
    loop {
        let (_, event) = reader.read_resolved_event()?;
        match event {
            Event::Start(node) => {
                depth += 1;
                ensure!(depth <= MAX_XML_DEPTH, "XLSX XML nesting exceeds limit");
                if node.local_name().as_ref() == "Relationship" {
                    let mut id = None;
                    let mut target = None;
                    let mut target_mode = None;
                    for attr in node.attributes() {
                        let attr = attr?;
                        match attr.key.local_name().as_ref() {
                            "Id" => {
                                id = Some(
                                    attr.normalized_value(XmlVersion::Implicit1_0)?.into_owned(),
                                );
                            }
                            "Target" => {
                                target = Some(
                                    attr.normalized_value(XmlVersion::Implicit1_0)?.into_owned(),
                                );
                            }
                            "TargetMode" => {
                                target_mode = Some(
                                    attr.normalized_value(XmlVersion::Implicit1_0)?.into_owned(),
                                );
                            }
                            _ => {}
                        }
                    }
                    if matches!(target_mode.as_deref(), None | Some("Internal"))
                        && let (Some(id), Some(target)) = (id, target)
                        && let Some(normalized) = normalize_workbook_target(&target)
                    {
                        rels.insert(id, normalized);
                    }
                }
            }
            Event::End(_) => depth -= 1,
            Event::DocType(_) => bail!("DTD is forbidden in XLSX XML"),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(rels)
}

fn parse_workbook_sheets(xml: &str) -> Result<Vec<(String, String)>> {
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut sheets = Vec::new();
    loop {
        let (_, event) = reader.read_resolved_event()?;
        match event {
            Event::Start(node) => {
                depth += 1;
                ensure!(depth <= MAX_XML_DEPTH, "XLSX XML nesting exceeds limit");
                if node.local_name().as_ref() == "sheet" {
                    let mut name = None;
                    let mut rel_id = None;
                    for attr in node.attributes() {
                        let attr = attr?;
                        match attr.key.local_name().as_ref() {
                            "name" => {
                                name = Some(
                                    attr.normalized_value(XmlVersion::Implicit1_0)?.into_owned(),
                                );
                            }
                            "id" => {
                                rel_id = Some(
                                    attr.normalized_value(XmlVersion::Implicit1_0)?.into_owned(),
                                );
                            }
                            _ => {}
                        }
                    }
                    if let Some(rel_id) = rel_id {
                        let sheet_name = name
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| format!("Sheet {}", sheets.len() + 1));
                        sheets.push((sheet_name, rel_id));
                    }
                }
            }
            Event::End(_) => depth -= 1,
            Event::DocType(_) => bail!("DTD is forbidden in XLSX XML"),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(sheets)
}

fn resolve_xlsx_sheets<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    remaining_xml: &mut u64,
    scratch: &mut XmlScratch,
) -> Result<Vec<(String, String)>> {
    let workbook_sheets = optional_xml_part_str(
        archive,
        "xl/workbook.xml",
        MAX_WORKBOOK_XML,
        remaining_xml,
        scratch,
    )?
    .map(parse_workbook_sheets)
    .transpose()?;
    let workbook_rels = optional_xml_part_str(
        archive,
        "xl/_rels/workbook.xml.rels",
        MAX_RELATIONSHIPS,
        remaining_xml,
        scratch,
    )?
    .map(parse_workbook_rels)
    .transpose()?;

    let mut resolved = Vec::new();
    if let (Some(sheets), Some(rels)) = (workbook_sheets, workbook_rels) {
        for (name, rel_id) in sheets {
            if let Some(target) = rels.get(&rel_id)
                && archive.index_for_name(target).is_some()
            {
                resolved.push((name, target.clone()));
            }
        }
    }
    if resolved.is_empty() {
        resolved = numbered_parts(archive, "xl/worksheets/sheet", ".xml")
            .into_iter()
            .enumerate()
            .map(|(idx, part)| (format!("Sheet {}", idx + 1), part))
            .collect();
    }
    ensure!(!resolved.is_empty(), "XLSX has no worksheets");
    Ok(resolved)
}

fn parse_cell_col(reference: &str) -> Option<usize> {
    let mut col = 0usize;
    let mut seen_letter = false;
    for b in reference.bytes() {
        match b {
            b'$' if !seen_letter => continue,
            b'A'..=b'Z' => {
                seen_letter = true;
                col = col
                    .saturating_mul(26)
                    .saturating_add((b - b'A' + 1) as usize);
            }
            b'a'..=b'z' => {
                seen_letter = true;
                col = col
                    .saturating_mul(26)
                    .saturating_add((b - b'a' + 1) as usize);
            }
            _ => break,
        }
    }
    seen_letter.then(|| col - 1)
}

fn truncate_cell_text(text: &str) -> String {
    match text.char_indices().nth(MAX_CELL_CHARS) {
        Some((byte_idx, _)) => {
            let mut out = String::with_capacity(byte_idx + '…'.len_utf8());
            out.push_str(&text[..byte_idx]);
            out.push('…');
            out
        }
        None => text.to_owned(),
    }
}

#[derive(Default)]
struct SheetScratch {
    current_row: Vec<String>,
    v_buf: String,
    is_buf: String,
}

fn parse_preview_sheet(
    xml: &str,
    shared: &[String],
    total_cells: &mut usize,
    initial_truncated: bool,
    scratch: &mut SheetScratch,
) -> Result<(Vec<Vec<String>>, bool)> {
    let mut reader = xml_reader(xml);
    let mut depth = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::new();
    scratch.current_row.clear();
    scratch.v_buf.clear();
    scratch.is_buf.clear();
    let mut in_row = false;
    let mut next_col = 0usize;
    let mut in_c = false;
    let mut cell_col = 0usize;
    let mut cell_type = CellType::Other;
    let mut in_v = false;
    let mut in_is = false;
    let mut in_is_t = false;
    let mut truncated = initial_truncated;

    loop {
        let (_, event) = reader.read_resolved_event()?;
        match event {
            Event::Start(node) => {
                depth += 1;
                ensure!(depth <= MAX_XML_DEPTH, "XLSX XML nesting exceeds limit");
                match node.local_name().as_ref() {
                    "row" => {
                        in_row = true;
                        scratch.current_row.clear();
                        next_col = 0;
                    }
                    "c" if in_row => {
                        in_c = true;
                        in_v = false;
                        in_is = false;
                        in_is_t = false;
                        cell_type = CellType::Other;
                        scratch.v_buf.clear();
                        scratch.is_buf.clear();
                        let mut parsed_col = None;
                        for attr in node.attributes() {
                            let attr = attr?;
                            match attr.key.local_name().as_ref() {
                                "t" => {
                                    let raw = attr.normalized_value(XmlVersion::Implicit1_0)?;
                                    cell_type = CellType::from_attr(&raw);
                                }
                                "r" => {
                                    let r_val = attr.normalized_value(XmlVersion::Implicit1_0)?;
                                    parsed_col = parse_cell_col(&r_val);
                                }
                                _ => {}
                            }
                        }
                        cell_col = parsed_col.unwrap_or(next_col);
                        next_col = cell_col.saturating_add(1);
                    }
                    "v" if in_c => {
                        in_v = true;
                        scratch.v_buf.clear();
                    }
                    "is" if in_c => in_is = true,
                    "t" if in_c && (in_is || cell_type == CellType::InlineStr) => in_is_t = true,
                    _ => {}
                }
            }
            Event::End(node) => {
                match node.local_name().as_ref() {
                    "v" if in_v => in_v = false,
                    "t" if in_is_t => in_is_t = false,
                    "is" if in_is => {
                        in_is = false;
                        in_is_t = false;
                    }
                    "c" if in_c => {
                        in_c = false;
                        in_v = false;
                        in_is = false;
                        in_is_t = false;
                        let resolved =
                            if cell_type == CellType::InlineStr || !scratch.is_buf.is_empty() {
                                scratch.is_buf.trim()
                            } else if cell_type == CellType::Shared {
                                scratch
                                    .v_buf
                                    .trim()
                                    .parse::<usize>()
                                    .ok()
                                    .and_then(|idx| shared.get(idx))
                                    .map(String::as_str)
                                    .map(str::trim)
                                    .unwrap_or("")
                            } else if cell_type == CellType::Boolean {
                                match scratch.v_buf.trim() {
                                    "1" | "true" | "TRUE" => "TRUE",
                                    "0" | "false" | "FALSE" => "FALSE",
                                    other => other,
                                }
                            } else {
                                scratch.v_buf.trim()
                            };
                        if !resolved.is_empty() {
                            if cell_col >= MAX_PREVIEW_COLS {
                                truncated = true;
                            } else {
                                if scratch.current_row.len() <= cell_col {
                                    scratch.current_row.resize_with(cell_col + 1, String::new);
                                }
                                scratch.current_row[cell_col] = truncate_cell_text(resolved);
                            }
                        } else if cell_col >= MAX_PREVIEW_COLS {
                            truncated = true;
                        }
                        cell_type = CellType::Other;
                    }
                    "row" if in_row => {
                        in_row = false;
                        while scratch.current_row.last().is_some_and(String::is_empty) {
                            scratch.current_row.pop();
                        }
                        if !scratch.current_row.is_empty() {
                            if rows.len() >= MAX_PREVIEW_ROWS || *total_cells >= MAX_TOTAL_CELLS {
                                truncated = true;
                            } else {
                                let remaining_cells = MAX_TOTAL_CELLS - *total_cells;
                                if scratch.current_row.len() > remaining_cells {
                                    scratch.current_row.truncate(remaining_cells);
                                    truncated = true;
                                }
                                *total_cells += scratch.current_row.len();
                                rows.push(std::mem::take(&mut scratch.current_row));
                            }
                        }
                    }
                    _ => {}
                }
                depth -= 1;
            }
            Event::Text(text) if in_v || in_is_t => {
                let target = if in_v {
                    &mut scratch.v_buf
                } else {
                    &mut scratch.is_buf
                };
                target.push_str(&text.xml10_content());
            }
            Event::CData(text) if in_v || in_is_t => {
                let target = if in_v {
                    &mut scratch.v_buf
                } else {
                    &mut scratch.is_buf
                };
                target.push_str(&text.xml10_content());
            }
            Event::GeneralRef(reference) if in_v || in_is_t => {
                let target = if in_v {
                    &mut scratch.v_buf
                } else {
                    &mut scratch.is_buf
                };
                push_xml_ref(target, reference)?;
            }
            Event::DocType(_) => bail!("DTD is forbidden in XLSX XML"),
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((rows, truncated))
}

/// Extracts a safe Rust [`XlsxPreviewModel`] from an `.xlsx` byte slice.
pub fn extract_xlsx_preview_model(bytes: &[u8]) -> Result<XlsxPreviewModel> {
    ensure!(
        bytes.len() as u64 <= MAX_ARCHIVE,
        "XLSX exceeds the archive limit"
    );
    extract_xlsx_preview_model_from_reader(Cursor::new(bytes))
}

/// Extracts a safe Rust [`XlsxPreviewModel`] from a seekable reader.
pub fn extract_xlsx_preview_model_from_reader<R: Read + Seek>(
    mut reader: R,
) -> Result<XlsxPreviewModel> {
    ensure!(
        stream_len(&mut reader)? <= MAX_ARCHIVE,
        "XLSX exceeds the archive limit"
    );
    let mut archive = ZipArchive::new(reader).context("open XLSX archive")?;
    ensure!(archive.len() <= MAX_ENTRIES, "XLSX has too many parts");
    let mut remaining_xml = MAX_TOTAL_XML_BYTES;
    let mut xml_scratch = XmlScratch::default();
    let shared = match optional_xml_part_str(
        &mut archive,
        "xl/sharedStrings.xml",
        MAX_SHARED_STRINGS_XML,
        &mut remaining_xml,
        &mut xml_scratch,
    )? {
        Some(xml) => parse_shared_strings(xml)?,
        None => Vec::new(),
    };

    let mut resolved = resolve_xlsx_sheets(&mut archive, &mut remaining_xml, &mut xml_scratch)?;
    let sheets_truncated = resolved.len() > MAX_PREVIEW_SHEETS;
    if sheets_truncated {
        resolved.truncate(MAX_PREVIEW_SHEETS);
    }

    let mut total_cells = 0usize;
    let mut sheets = Vec::with_capacity(resolved.len());
    let mut sheet_scratch = SheetScratch::default();
    for (sheet_name, part_name) in resolved {
        let xml = xml_part_str(
            &mut archive,
            &part_name,
            MAX_SHEET_XML,
            &mut remaining_xml,
            &mut xml_scratch,
        )?;
        let (rows, truncated) = parse_preview_sheet(
            xml,
            &shared,
            &mut total_cells,
            sheets_truncated,
            &mut sheet_scratch,
        )?;
        sheets.push(XlsxPreviewSheet {
            name: truncate_cell_text(&sheet_name),
            rows,
            truncated,
        });
    }

    Ok(XlsxPreviewModel { sheets })
}

/// Convenience JSON serializer matching `XlsxPreviewModel` for native/WebView consumers.
pub fn extract_xlsx_preview_json(bytes: &[u8]) -> Result<String> {
    let model = extract_xlsx_preview_model(bytes)?;
    Ok(serde_json::to_string(&model)?)
}
