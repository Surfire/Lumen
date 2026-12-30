//! Zero-SQLite document text extraction (OOXML, built-in PDF, legacy OLE2 Office, RTF, subtitles).

pub mod codepage;
pub mod docx;
pub mod legacy_office;
pub mod pdf_text;

pub const MAX_DOCUMENT: u64 = 2 * 1024 * 1024;

pub struct Extracted {
    pub body: String,
    pub pages: Vec<PageSpan>,
}

#[derive(Clone, Copy)]
pub struct PageSpan {
    pub number: u32,
    pub start: usize,
    pub end: usize,
}
