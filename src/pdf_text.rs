use crate::MAX_DOCUMENT;
use crate::content::{Extracted, PageSpan};
use anyhow::{Context, Result, bail, ensure};
use flate2::read::ZlibDecoder;
use std::collections::{HashMap, HashSet};
use std::io::Read;

const MAX_PDF_BYTES: usize = 24 * 1024 * 1024;
const MAX_PAGES: usize = 350;
const MAX_STREAM_DECOMPRESSED: usize = 4 * 1024 * 1024;
const MAX_TOTAL_DECOMPRESSED: usize = 16 * 1024 * 1024;
const MAX_XREF_CHAIN: usize = 32;
const MAX_XREF_ENTRIES: usize = 500_000;
const MAX_PAGES_DEPTH: usize = 64;
const MAX_REF_DEPTH: usize = 32;
const MAX_OBJ_DEPTH: usize = 64;
const MAX_CMAP_ENTRIES: usize = 65_536;
const MAX_FORM_DEPTH: usize = 8;
const MAX_BODY_BYTES: usize = MAX_DOCUMENT as usize;

pub(crate) fn extract(bytes: &[u8]) -> Result<Extracted> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_PDF_BYTES,
        "PDF file is empty or exceeds size limit"
    );
    let header_window = &bytes[..bytes.len().min(1024)];
    ensure!(
        header_window.windows(5).any(|w| w == b"%PDF-"),
        "missing %PDF- header"
    );

    let mut doc = PdfDoc::open(bytes)?;
    let page_list = doc.collect_pages()?;
    ensure!(!page_list.is_empty(), "invalid PDF page count");

    let mut output = Extracted {
        body: String::new(),
        pages: Vec::with_capacity(page_list.len()),
    };
    let mut has_non_whitespace = false;

    for (index, page) in page_list.iter().enumerate() {
        let page_text = doc.extract_page_text(page)?;
        if page_text.is_empty() {
            continue;
        }
        let start = output.body.len();
        // Reserve 1 byte for trailing '\n' so `output.body.len() <= MAX_BODY_BYTES` (INV-42).
        let remaining = MAX_BODY_BYTES.saturating_sub(start + 1);
        if remaining == 0 {
            break;
        }
        let slice = if page_text.len() <= remaining {
            page_text.as_str()
        } else {
            let mut cut = remaining.min(page_text.len());
            while cut > 0 && !page_text.is_char_boundary(cut) {
                cut -= 1;
            }
            let prefix = page_text[..cut].trim_end();
            if prefix.is_empty() {
                break;
            }
            prefix
        };
        if !slice.trim().is_empty() {
            has_non_whitespace = true;
        }
        output.body.push_str(slice);
        output.pages.push(PageSpan {
            number: (index + 1) as u32,
            start,
            end: output.body.len(),
        });
        output.body.push('\n');
        if page_text.len() > remaining {
            break;
        }
    }

    ensure!(
        has_non_whitespace && !output.pages.is_empty(),
        "PDF contains no extractable text"
    );
    Ok(output)
}

#[derive(Clone, Debug)]
enum PdfObj {
    Null,
    Bool,
    Int(i64),
    Real(f64),
    Name(Vec<u8>),
    Str,
    Array(Vec<PdfObj>),
    Dict(HashMap<Vec<u8>, PdfObj>),
    Stream {
        dict: HashMap<Vec<u8>, PdfObj>,
        range: (usize, usize),
    },
    Ref(u32),
}

impl PdfObj {
    fn as_dict(&self) -> Option<&HashMap<Vec<u8>, PdfObj>> {
        match self {
            Self::Dict(d) | Self::Stream { dict: d, .. } => Some(d),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[PdfObj]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    fn as_name(&self) -> Option<&[u8]> {
        match self {
            Self::Name(name) => Some(name),
            _ => None,
        }
    }

    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    fn as_ref(&self) -> Option<u32> {
        match self {
            Self::Ref(num) => Some(*num),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum XrefEntry {
    Free,
    Uncompressed { offset: usize },
    Compressed { obj_stm: u32 },
}

#[derive(Clone)]
struct PageNode {
    contents: Option<PdfObj>,
    resources: Option<PdfObj>,
}

struct PdfDoc<'a> {
    bytes: &'a [u8],
    xref: HashMap<u32, XrefEntry>,
    root_ref: Option<u32>,
    budget: usize,
    obj_stm_cache: HashMap<u32, HashMap<u32, PdfObj>>,
    font_cache: HashMap<u32, FontDecoder>,
}

impl<'a> PdfDoc<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self> {
        let startxref = find_startxref(bytes).context("locate PDF startxref")?;
        let mut doc = Self {
            bytes,
            xref: HashMap::new(),
            root_ref: None,
            budget: MAX_TOTAL_DECOMPRESSED,
            obj_stm_cache: HashMap::new(),
            font_cache: HashMap::new(),
        };
        doc.load_xref_chain(startxref)?;
        ensure!(doc.root_ref.is_some(), "missing PDF trailer /Root");
        Ok(doc)
    }

    fn load_xref_chain(&mut self, initial_offset: usize) -> Result<()> {
        let mut offset = Some(initial_offset);
        let mut visited = HashSet::new();
        for _ in 0..MAX_XREF_CHAIN {
            let Some(off) = offset else {
                return Ok(());
            };
            ensure!(visited.insert(off), "cyclic PDF /Prev xref pointer");
            ensure!(off < self.bytes.len(), "PDF xref offset out of bounds");
            let mut lexer = Lexer::new(self.bytes, off);
            lexer.skip_ws_and_comments();
            if lexer.starts_with(b"xref")
                && lexer
                    .bytes
                    .get(lexer.pos + 4)
                    .is_none_or(|b| is_ws(*b) || *b == b'%')
            {
                offset = self.parse_classic_xref(lexer.pos)?;
            } else {
                offset = self.parse_xref_stream(lexer.pos)?;
            }
        }
        bail!("PDF xref chain exceeded maximum depth");
    }

    fn parse_classic_xref(&mut self, start: usize) -> Result<Option<usize>> {
        let mut pos = start + 4;
        skip_ws_only(self.bytes, &mut pos);
        loop {
            skip_ws_only(self.bytes, &mut pos);
            if pos >= self.bytes.len() {
                bail!("unexpected EOF in PDF xref table");
            }
            if self.bytes[pos..].starts_with(b"trailer") {
                pos += 7;
                break;
            }
            let first = read_uint(self.bytes, &mut pos)?;
            let count = read_uint(self.bytes, &mut pos)?;
            ensure!(
                self.xref.len().saturating_add(count as usize) <= MAX_XREF_ENTRIES,
                "PDF xref entry count exceeded limit"
            );
            for i in 0..count {
                let entry_offset = read_uint(self.bytes, &mut pos)?;
                let _gen = read_uint(self.bytes, &mut pos)?;
                skip_ws_only(self.bytes, &mut pos);
                let flag = *self.bytes.get(pos).context("truncated xref entry")?;
                pos += 1;
                let obj_num = u32::try_from(first + i).context("xref object number overflow")?;
                match flag {
                    b'n' => {
                        self.xref.entry(obj_num).or_insert(XrefEntry::Uncompressed {
                            offset: entry_offset as usize,
                        });
                    }
                    b'f' => {
                        self.xref.entry(obj_num).or_insert(XrefEntry::Free);
                    }
                    _ => bail!("invalid PDF xref entry flag"),
                }
            }
        }
        let mut lexer = Lexer::new(self.bytes, pos);
        let trailer = lexer.parse_obj(0)?;
        let dict = trailer.as_dict().context("PDF trailer is not a dict")?;
        ensure!(
            !dict.contains_key(b"Encrypt".as_slice()),
            "encrypted PDF is not supported"
        );
        if self.root_ref.is_none() {
            self.root_ref = dict.get(b"Root".as_slice()).and_then(PdfObj::as_ref);
        }
        if let Some(xref_stm) = dict.get(b"XRefStm".as_slice()).and_then(PdfObj::as_i64)
            && xref_stm >= 0
            && (xref_stm as usize) < self.bytes.len()
        {
            let _ = self.parse_xref_stream(xref_stm as usize)?;
        }
        Ok(dict
            .get(b"Prev".as_slice())
            .and_then(PdfObj::as_i64)
            .and_then(|v| usize::try_from(v).ok()))
    }

    fn parse_xref_stream(&mut self, offset: usize) -> Result<Option<usize>> {
        let mut lexer = Lexer::new(self.bytes, offset);
        let _num = lexer.parse_int()?;
        let _gen = lexer.parse_int()?;
        lexer.expect_keyword(b"obj")?;
        let obj = lexer.parse_obj(0)?;
        let PdfObj::Stream { dict, range } = obj else {
            bail!("PDF xref offset does not point to an /XRef stream");
        };
        ensure!(
            dict.get(b"Type".as_slice()).and_then(PdfObj::as_name) == Some(b"XRef".as_slice()),
            "expected /Type /XRef stream"
        );
        ensure!(
            !dict.contains_key(b"Encrypt".as_slice()),
            "encrypted PDF is not supported"
        );
        if self.root_ref.is_none() {
            self.root_ref = dict.get(b"Root".as_slice()).and_then(PdfObj::as_ref);
        }
        let prev = dict
            .get(b"Prev".as_slice())
            .and_then(PdfObj::as_i64)
            .and_then(|v| usize::try_from(v).ok());

        let size = dict
            .get(b"Size".as_slice())
            .and_then(PdfObj::as_i64)
            .context("missing /Size in /XRef stream")?;
        ensure!(
            size >= 0 && (size as usize) <= MAX_XREF_ENTRIES,
            "PDF /XRef /Size exceeds limit"
        );
        let w_arr = dict
            .get(b"W".as_slice())
            .and_then(PdfObj::as_array)
            .context("missing /W in /XRef stream")?;
        ensure!(w_arr.len() == 3, "invalid /W array in /XRef stream");
        let w = [
            usize::try_from(w_arr[0].as_i64().context("non-int /W[0]")?)?,
            usize::try_from(w_arr[1].as_i64().context("non-int /W[1]")?)?,
            usize::try_from(w_arr[2].as_i64().context("non-int /W[2]")?)?,
        ];
        let entry_size = w[0] + w[1] + w[2];
        ensure!(entry_size > 0 && entry_size <= 24, "invalid /XRef /W width");

        let index_pairs: Vec<(u64, u64)> =
            if let Some(idx_arr) = dict.get(b"Index".as_slice()).and_then(PdfObj::as_array) {
                ensure!(idx_arr.len() % 2 == 0, "odd /Index array in /XRef stream");
                let mut pairs = Vec::with_capacity(idx_arr.len() / 2);
                for pair in idx_arr.as_chunks::<2>().0 {
                    let first = u64::try_from(pair[0].as_i64().context("bad /Index start")?)?;
                    let count = u64::try_from(pair[1].as_i64().context("bad /Index count")?)?;
                    pairs.push((first, count));
                }
                pairs
            } else {
                vec![(0, size as u64)]
            };

        let raw = &self.bytes[range.0..range.1];
        let decoded = decode_stream(&dict, raw, &mut self.budget)?;
        let mut cursor = 0usize;
        for (first, count) in index_pairs {
            ensure!(
                self.xref.len().saturating_add(count as usize) <= MAX_XREF_ENTRIES,
                "PDF xref entry count exceeded limit"
            );
            for i in 0..count {
                ensure!(
                    cursor + entry_size <= decoded.len(),
                    "truncated /XRef stream data"
                );
                let slice = &decoded[cursor..cursor + entry_size];
                cursor += entry_size;
                let typ = if w[0] == 0 {
                    1
                } else {
                    read_be_uint(&slice[..w[0]])
                };
                let f1 = read_be_uint(&slice[w[0]..w[0] + w[1]]);
                let _f2 = read_be_uint(&slice[w[0] + w[1]..]);
                let obj_num = u32::try_from(first + i).context("xref object number overflow")?;
                match typ {
                    0 => {
                        self.xref.entry(obj_num).or_insert(XrefEntry::Free);
                    }
                    1 => {
                        self.xref.entry(obj_num).or_insert(XrefEntry::Uncompressed {
                            offset: f1 as usize,
                        });
                    }
                    2 => {
                        let stm = u32::try_from(f1).context("ObjStm object number overflow")?;
                        self.xref
                            .entry(obj_num)
                            .or_insert(XrefEntry::Compressed { obj_stm: stm });
                    }
                    _ => {}
                }
            }
        }
        Ok(prev)
    }

    fn resolve_obj(&mut self, obj_num: u32, depth: usize) -> Result<PdfObj> {
        ensure!(
            depth <= MAX_REF_DEPTH,
            "PDF indirect reference cycle/depth exceeded"
        );
        let Some(&entry) = self.xref.get(&obj_num) else {
            return Ok(PdfObj::Null);
        };
        match entry {
            XrefEntry::Free => Ok(PdfObj::Null),
            XrefEntry::Uncompressed { offset } => {
                ensure!(offset < self.bytes.len(), "PDF object offset out of bounds");
                let mut lexer = Lexer::new(self.bytes, offset);
                let _num = lexer.parse_int()?;
                let _gen = lexer.parse_int()?;
                lexer.expect_keyword(b"obj")?;
                let mut obj = lexer.parse_obj(0)?;
                if let PdfObj::Stream {
                    ref dict,
                    ref mut range,
                } = obj
                    && let Some(PdfObj::Ref(len_id)) = dict.get(b"Length".as_slice())
                    && depth < MAX_REF_DEPTH
                    && let Ok(PdfObj::Int(len)) = self.resolve_obj(*len_id, depth + 1)
                    && let Ok(len) = usize::try_from(len)
                    && range
                        .0
                        .checked_add(len)
                        .is_some_and(|end| end <= self.bytes.len())
                {
                    range.1 = range.0 + len;
                }
                Ok(obj)
            }
            XrefEntry::Compressed { obj_stm } => {
                if !self.obj_stm_cache.contains_key(&obj_stm) {
                    let loaded = self.load_obj_stm(obj_stm, depth + 1)?;
                    self.obj_stm_cache.insert(obj_stm, loaded);
                }
                Ok(self
                    .obj_stm_cache
                    .get(&obj_stm)
                    .and_then(|map| map.get(&obj_num))
                    .cloned()
                    .unwrap_or(PdfObj::Null))
            }
        }
    }

    fn load_obj_stm(&mut self, obj_stm: u32, depth: usize) -> Result<HashMap<u32, PdfObj>> {
        let obj = self.resolve_obj(obj_stm, depth)?;
        let PdfObj::Stream { dict, range } = obj else {
            bail!("expected /ObjStm stream object");
        };
        let n = dict
            .get(b"N".as_slice())
            .and_then(PdfObj::as_i64)
            .context("missing /N in /ObjStm")?;
        let first = dict
            .get(b"First".as_slice())
            .and_then(PdfObj::as_i64)
            .context("missing /First in /ObjStm")?;
        ensure!(n >= 0 && first >= 0, "invalid /ObjStm header");
        let n = n as usize;
        let first = first as usize;
        let data = decode_stream(&dict, &self.bytes[range.0..range.1], &mut self.budget)?;
        ensure!(first <= data.len(), "/ObjStm /First out of bounds");

        let mut hdr_lexer = Lexer::new(&data[..first], 0);
        let mut offsets = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            let id = u32::try_from(hdr_lexer.parse_int()?)?;
            let rel = usize::try_from(hdr_lexer.parse_int()?)?;
            offsets.push((id, rel));
        }

        let mut map = HashMap::with_capacity(offsets.len());
        for (id, rel) in offsets {
            let abs = first
                .checked_add(rel)
                .filter(|&off| off < data.len())
                .context("/ObjStm object offset out of bounds")?;
            let mut obj_lexer = Lexer::new(&data, abs);
            let parsed = obj_lexer.parse_obj(0)?;
            map.insert(id, parsed);
        }
        Ok(map)
    }

    fn resolve(&mut self, obj: PdfObj, depth: usize) -> Result<PdfObj> {
        let mut current = obj;
        for step in 0..MAX_REF_DEPTH {
            match current {
                PdfObj::Ref(num) => current = self.resolve_obj(num, depth + step)?,
                other => return Ok(other),
            }
        }
        bail!("PDF reference chain exceeded limit")
    }

    fn collect_pages(&mut self) -> Result<Vec<PageNode>> {
        let root_id = self.root_ref.context("missing PDF /Root")?;
        let catalog = self.resolve_obj(root_id, 0)?;
        let catalog_dict = catalog.as_dict().context("PDF /Root is not a dictionary")?;
        let pages_ref = catalog_dict
            .get(b"Pages".as_slice())
            .context("missing /Pages in PDF catalog")?
            .clone();
        let mut pages = Vec::new();
        let mut visited = HashSet::new();
        self.walk_pages(pages_ref, None, 0, &mut visited, &mut pages)?;
        Ok(pages)
    }

    fn walk_pages(
        &mut self,
        node_ref: PdfObj,
        inherited_resources: Option<PdfObj>,
        depth: usize,
        visited: &mut HashSet<u32>,
        out: &mut Vec<PageNode>,
    ) -> Result<()> {
        ensure!(depth <= MAX_PAGES_DEPTH, "PDF /Pages tree depth exceeded");
        if out.len() >= MAX_PAGES {
            return Ok(());
        }
        if let Some(id) = node_ref.as_ref() {
            ensure!(visited.insert(id), "cycle detected in PDF /Pages tree");
        }
        let node = self.resolve(node_ref, 0)?;
        let Some(dict) = node.as_dict() else {
            return Ok(());
        };
        let resources = dict
            .get(b"Resources".as_slice())
            .cloned()
            .or(inherited_resources);
        if let Some(kids) = dict.get(b"Kids".as_slice()).cloned() {
            let kids_resolved = self.resolve(kids, 0)?;
            if let Some(arr) = kids_resolved.as_array() {
                for kid in arr {
                    if out.len() >= MAX_PAGES {
                        break;
                    }
                    self.walk_pages(kid.clone(), resources.clone(), depth + 1, visited, out)?;
                }
                return Ok(());
            }
        }
        let is_page = dict.get(b"Type".as_slice()).and_then(PdfObj::as_name)
            == Some(b"Page".as_slice())
            || dict.contains_key(b"Contents".as_slice());
        if is_page && out.len() < MAX_PAGES {
            out.push(PageNode {
                contents: dict.get(b"Contents".as_slice()).cloned(),
                resources,
            });
        }
        Ok(())
    }

    fn extract_page_text(&mut self, page: &PageNode) -> Result<String> {
        let Some(contents) = page.contents.clone() else {
            return Ok(String::new());
        };
        let content_bytes = self.collect_content_bytes(contents)?;
        if content_bytes.is_empty() {
            return Ok(String::new());
        }
        let resources = match page.resources.clone() {
            Some(res) => Some(self.resolve(res, 0)?),
            None => None,
        };
        let mut out = String::new();
        self.interpret_content(&content_bytes, resources.as_ref(), 0, &mut out)?;
        Ok(clean_page_text(&out))
    }

    fn collect_content_bytes(&mut self, contents: PdfObj) -> Result<Vec<u8>> {
        let resolved = self.resolve(contents, 0)?;
        match resolved {
            PdfObj::Stream { dict, range } => {
                decode_stream(&dict, &self.bytes[range.0..range.1], &mut self.budget)
            }
            PdfObj::Array(items) => {
                let mut combined = Vec::new();
                for item in items {
                    let part = self.resolve(item, 0)?;
                    if let PdfObj::Stream { dict, range } = part {
                        let decoded =
                            decode_stream(&dict, &self.bytes[range.0..range.1], &mut self.budget)?;
                        if !combined.is_empty() {
                            combined.push(b'\n');
                        }
                        ensure!(
                            combined.len() + decoded.len() <= MAX_STREAM_DECOMPRESSED,
                            "combined page content streams exceeded limit"
                        );
                        combined.extend_from_slice(&decoded);
                    }
                }
                Ok(combined)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn load_fonts(&mut self, resources: Option<&PdfObj>) -> Result<HashMap<Vec<u8>, FontDecoder>> {
        let mut fonts = HashMap::new();
        let Some(res_dict) = resources.and_then(PdfObj::as_dict) else {
            return Ok(fonts);
        };
        let Some(font_entry) = res_dict.get(b"Font".as_slice()).cloned() else {
            return Ok(fonts);
        };
        let font_resolved = self.resolve(font_entry, 0)?;
        let Some(font_map) = font_resolved.as_dict() else {
            return Ok(fonts);
        };
        for (name, val) in font_map {
            let decoder = match val.as_ref() {
                Some(id) => {
                    if let Some(cached) = self.font_cache.get(&id) {
                        cached.clone()
                    } else {
                        let resolved = self.resolve_obj(id, 0)?;
                        let built = self.build_font_decoder(&resolved)?;
                        self.font_cache.insert(id, built.clone());
                        built
                    }
                }
                None => self.build_font_decoder(val)?,
            };
            fonts.insert(name.clone(), decoder);
        }
        Ok(fonts)
    }

    fn build_font_decoder(&mut self, font_obj: &PdfObj) -> Result<FontDecoder> {
        let Some(dict) = font_obj.as_dict() else {
            return Ok(FontDecoder::default());
        };
        let to_unicode = if let Some(tu) = dict.get(b"ToUnicode".as_slice()).cloned() {
            match self.resolve(tu, 0)? {
                PdfObj::Stream { dict: sdict, range } => {
                    let bytes =
                        decode_stream(&sdict, &self.bytes[range.0..range.1], &mut self.budget)?;
                    Some(CMap::parse(&bytes))
                }
                _ => None,
            }
        } else {
            None
        };

        let mut encoding = BaseEncoding::WinAnsi;
        let mut differences = HashMap::new();
        if let Some(enc_obj) = dict.get(b"Encoding".as_slice()).cloned() {
            let resolved_enc = self.resolve(enc_obj, 0)?;
            match resolved_enc {
                PdfObj::Name(name) => encoding = base_encoding_from_name(&name),
                PdfObj::Dict(enc_dict) => {
                    if let Some(base) = enc_dict
                        .get(b"BaseEncoding".as_slice())
                        .and_then(PdfObj::as_name)
                    {
                        encoding = base_encoding_from_name(base);
                    }
                    if let Some(diff) = enc_dict
                        .get(b"Differences".as_slice())
                        .and_then(PdfObj::as_array)
                    {
                        let mut code: u32 = 0;
                        for item in diff {
                            match item {
                                PdfObj::Int(n) if *n >= 0 => code = *n as u32,
                                PdfObj::Name(gname) => {
                                    if code <= 255
                                        && let Some(ch) = glyph_name_to_char(gname)
                                    {
                                        differences.insert(code as u8, ch);
                                    }
                                    code = code.saturating_add(1);
                                }
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        Ok(FontDecoder {
            to_unicode,
            encoding,
            differences,
        })
    }

    fn interpret_content(
        &mut self,
        stream: &[u8],
        resources: Option<&PdfObj>,
        form_depth: usize,
        out: &mut String,
    ) -> Result<()> {
        ensure!(
            form_depth <= MAX_FORM_DEPTH,
            "PDF Form XObject nesting exceeded limit"
        );
        let fonts = self.load_fonts(resources)?;
        let default_font = FontDecoder::default();
        let tokens = tokenize_content(stream);

        #[derive(Clone, Default)]
        struct TextState {
            font: Option<Vec<u8>>,
            font_size: f64,
            text_x: Option<f64>,
            text_y: Option<f64>,
        }

        let mut stack: Vec<ContentToken> = Vec::new();
        let mut state_stack: Vec<TextState> = Vec::new();
        let mut state = TextState {
            font: None,
            font_size: 12.0,
            text_x: None,
            text_y: None,
        };
        let mut in_text = false;

        for tok in tokens {
            match tok {
                ContentToken::Op(op) => {
                    match op.as_slice() {
                        b"q" => {
                            if state_stack.len() < 64 {
                                state_stack.push(state.clone());
                            }
                        }
                        b"Q" => {
                            if let Some(prev) = state_stack.pop() {
                                state = prev;
                            }
                        }
                        b"BT" => {
                            in_text = true;
                            state.text_x = Some(0.0);
                            state.text_y = Some(0.0);
                        }
                        b"ET" => {
                            if in_text {
                                push_newline(out);
                            }
                            in_text = false;
                        }
                        b"Tf" => {
                            let size = pop_num(&mut stack).unwrap_or(12.0);
                            let name = pop_name(&mut stack);
                            if let Some(n) = name {
                                state.font = Some(n);
                            }
                            if size.is_finite() && size != 0.0 {
                                state.font_size = size;
                            }
                        }
                        b"Td" | b"TD" => {
                            let ty = pop_num(&mut stack).unwrap_or(0.0);
                            let tx = pop_num(&mut stack).unwrap_or(0.0);
                            if ty.abs() > 0.1 {
                                push_newline(out);
                            } else if tx > 0.25 && tx * state.font_size.abs().max(1.0) > 1.5 {
                                push_space(out);
                            }
                            state.text_x = state.text_x.map(|x| x + tx);
                            state.text_y = state.text_y.map(|y| y + ty);
                        }
                        b"T*" => {
                            push_newline(out);
                        }
                        b"Tm" => {
                            let f = pop_num(&mut stack).unwrap_or(0.0);
                            let e = pop_num(&mut stack).unwrap_or(0.0);
                            let _d = pop_num(&mut stack);
                            let _c = pop_num(&mut stack);
                            let _b = pop_num(&mut stack);
                            let _a = pop_num(&mut stack);
                            if let Some(prev_y) = state.text_y
                                && (f - prev_y).abs() > 1.0
                            {
                                push_newline(out);
                            } else if let Some(prev_x) = state.text_x
                                && (e - prev_x) > state.font_size.abs().max(1.0) * 0.2
                            {
                                push_space(out);
                            }
                            state.text_x = Some(e);
                            state.text_y = Some(f);
                        }
                        b"Tj" => {
                            if let Some(bytes) = pop_str(&mut stack) {
                                let decoder = state
                                    .font
                                    .as_ref()
                                    .and_then(|n| fonts.get(n))
                                    .unwrap_or(&default_font);
                                decoder.decode_into(&bytes, out);
                            }
                        }
                        b"'" => {
                            push_newline(out);
                            if let Some(bytes) = pop_str(&mut stack) {
                                let decoder = state
                                    .font
                                    .as_ref()
                                    .and_then(|n| fonts.get(n))
                                    .unwrap_or(&default_font);
                                decoder.decode_into(&bytes, out);
                            }
                        }
                        b"\"" => {
                            let bytes = pop_str(&mut stack);
                            let _ac = pop_num(&mut stack);
                            let _aw = pop_num(&mut stack);
                            push_newline(out);
                            if let Some(bytes) = bytes {
                                let decoder = state
                                    .font
                                    .as_ref()
                                    .and_then(|n| fonts.get(n))
                                    .unwrap_or(&default_font);
                                decoder.decode_into(&bytes, out);
                            }
                        }
                        b"TJ" => {
                            if let Some(ContentToken::Array(items)) = stack.pop() {
                                let decoder = state
                                    .font
                                    .as_ref()
                                    .and_then(|n| fonts.get(n))
                                    .unwrap_or(&default_font);
                                for item in items {
                                    match item {
                                        ContentToken::Str(bytes) => {
                                            decoder.decode_into(&bytes, out);
                                        }
                                        ContentToken::Num(adj) if adj <= -120.0 => {
                                            push_space(out);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        b"Do" => {
                            if let Some(xname) = pop_name(&mut stack)
                                && form_depth < MAX_FORM_DEPTH
                                && let Some(res_dict) = resources.and_then(PdfObj::as_dict)
                                && let Some(xobj_entry) =
                                    res_dict.get(b"XObject".as_slice()).cloned()
                                && let Ok(xobj_map) = self.resolve(xobj_entry, 0)
                                && let Some(xdict) = xobj_map.as_dict()
                                && let Some(target) = xdict.get(&xname).cloned()
                                && let Ok(PdfObj::Stream { dict, range }) = self.resolve(target, 0)
                                && dict.get(b"Subtype".as_slice()).and_then(PdfObj::as_name)
                                    == Some(b"Form".as_slice())
                            {
                                let form_bytes = decode_stream(
                                    &dict,
                                    &self.bytes[range.0..range.1],
                                    &mut self.budget,
                                )?;
                                let form_res = match dict.get(b"Resources".as_slice()).cloned() {
                                    Some(r) => Some(self.resolve(r, 0)?),
                                    None => resources.cloned(),
                                };
                                self.interpret_content(
                                    &form_bytes,
                                    form_res.as_ref(),
                                    form_depth + 1,
                                    out,
                                )?;
                            }
                        }
                        _ => {}
                    }
                    stack.clear();
                }
                other => {
                    if stack.len() < 4096 {
                        stack.push(other);
                    }
                }
            }
            if out.len() >= MAX_BODY_BYTES {
                break;
            }
        }
        Ok(())
    }
}

fn push_space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(|c: char| c.is_whitespace()) {
        out.push(' ');
    }
}

fn push_newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        if out.ends_with(' ') {
            out.pop();
        }
        out.push('\n');
    }
}

fn clean_page_text(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for line in raw.lines() {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            continue;
        }
        if !cleaned.is_empty() {
            cleaned.push('\n');
        }
        cleaned.push_str(trimmed);
    }
    cleaned
}

fn find_startxref(bytes: &[u8]) -> Option<usize> {
    let tail_start = bytes.len().saturating_sub(4096);
    let tail = &bytes[tail_start..];
    let marker = b"startxref";
    let rel = tail.windows(marker.len()).rposition(|w| w == marker)?;
    let mut pos = tail_start + rel + marker.len();
    skip_ws_only(bytes, &mut pos);
    read_uint(bytes, &mut pos).ok().map(|v| v as usize)
}

fn read_be_uint(slice: &[u8]) -> u64 {
    let mut val = 0_u64;
    for &b in slice.iter().take(8) {
        val = (val << 8) | u64::from(b);
    }
    val
}

fn is_ws(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

fn is_delim(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

fn skip_ws_only(bytes: &[u8], pos: &mut usize) {
    while *pos < bytes.len() && is_ws(bytes[*pos]) {
        *pos += 1;
    }
}

fn read_uint(bytes: &[u8], pos: &mut usize) -> Result<u64> {
    skip_ws_only(bytes, pos);
    let start = *pos;
    while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
        *pos += 1;
    }
    ensure!(*pos > start, "expected unsigned integer in PDF");
    std::str::from_utf8(&bytes[start..*pos])?
        .parse::<u64>()
        .context("parse PDF integer")
}

struct Lexer<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn new(bytes: &'a [u8], pos: usize) -> Self {
        Self { bytes, pos }
    }

    fn starts_with(&self, pat: &[u8]) -> bool {
        self.bytes
            .get(self.pos..)
            .is_some_and(|s| s.starts_with(pat))
    }

    fn skip_ws_and_comments(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if is_ws(b) {
                self.pos += 1;
            } else if b == b'%' {
                self.pos += 1;
                while self.pos < self.bytes.len()
                    && self.bytes[self.pos] != b'\n'
                    && self.bytes[self.pos] != b'\r'
                {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn parse_int(&mut self) -> Result<i64> {
        self.skip_ws_and_comments();
        let start = self.pos;
        if self
            .bytes
            .get(self.pos)
            .is_some_and(|&b| b == b'+' || b == b'-')
        {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        ensure!(self.pos > digits_start, "expected integer in PDF");
        std::str::from_utf8(&self.bytes[start..self.pos])?
            .parse::<i64>()
            .context("parse PDF integer")
    }

    fn expect_keyword(&mut self, kw: &[u8]) -> Result<()> {
        self.skip_ws_and_comments();
        let word = self.read_keyword();
        ensure!(word.as_slice() == kw, "unexpected PDF keyword");
        Ok(())
    }

    fn read_keyword(&mut self) -> Vec<u8> {
        let start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if is_ws(b) || is_delim(b) {
                break;
            }
            self.pos += 1;
        }
        self.bytes[start..self.pos].to_vec()
    }

    fn parse_obj(&mut self, depth: usize) -> Result<PdfObj> {
        ensure!(depth <= MAX_OBJ_DEPTH, "PDF object nesting exceeded limit");
        self.skip_ws_and_comments();
        let b = *self.bytes.get(self.pos).context("unexpected EOF in PDF")?;
        match b {
            b'<' => {
                if self.starts_with(b"<<") {
                    self.parse_dict_or_stream(depth)
                } else {
                    let _ = self.parse_hex_string()?;
                    Ok(PdfObj::Str)
                }
            }
            b'(' => {
                let _ = self.parse_literal_string()?;
                Ok(PdfObj::Str)
            }
            b'[' => self.parse_array(depth),
            b'/' => Ok(PdfObj::Name(self.parse_name())),
            b'+' | b'-' | b'.' | b'0'..=b'9' => self.parse_number_or_ref(),
            _ => {
                let kw = self.read_keyword();
                match kw.as_slice() {
                    b"true" | b"false" => Ok(PdfObj::Bool),
                    _ => Ok(PdfObj::Null),
                }
            }
        }
    }

    fn parse_number_or_ref(&mut self) -> Result<PdfObj> {
        let num = self.parse_number()?;
        if let PdfObj::Int(n) = num
            && n >= 0
            && let Ok(obj_id) = u32::try_from(n)
        {
            let saved = self.pos;
            self.skip_ws_and_comments();
            if let Ok(PdfObj::Int(g)) = self.parse_number()
                && u16::try_from(g).is_ok()
            {
                self.skip_ws_and_comments();
                let kw = self.read_keyword();
                if kw.as_slice() == b"R" {
                    return Ok(PdfObj::Ref(obj_id));
                }
            }
            self.pos = saved;
        }
        Ok(num)
    }

    fn parse_number(&mut self) -> Result<PdfObj> {
        self.skip_ws_and_comments();
        let start = self.pos;
        let mut is_real = false;
        if self
            .bytes
            .get(self.pos)
            .is_some_and(|&b| b == b'+' || b == b'-')
        {
            self.pos += 1;
        }
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'.' {
                is_real = true;
                self.pos += 1;
            } else if b.is_ascii_digit() {
                self.pos += 1;
            } else {
                break;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])?;
        if is_real {
            Ok(PdfObj::Real(s.parse::<f64>().unwrap_or(0.0)))
        } else if let Ok(v) = s.parse::<i64>() {
            Ok(PdfObj::Int(v))
        } else {
            Ok(PdfObj::Real(s.parse::<f64>().unwrap_or(0.0)))
        }
    }

    fn parse_name(&mut self) -> Vec<u8> {
        self.pos += 1; // '/'
        let mut out = Vec::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if is_ws(b) || is_delim(b) {
                break;
            }
            if b == b'#'
                && self.pos + 2 < self.bytes.len()
                && let Some(hi) = hex_val(self.bytes[self.pos + 1])
                && let Some(lo) = hex_val(self.bytes[self.pos + 2])
            {
                out.push((hi << 4) | lo);
                self.pos += 3;
                continue;
            }
            out.push(b);
            self.pos += 1;
        }
        out
    }

    fn parse_hex_string(&mut self) -> Result<Vec<u8>> {
        self.pos += 1; // '<'
        let mut out = Vec::new();
        let mut high: Option<u8> = None;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'>' {
                if let Some(hi) = high {
                    out.push(hi << 4);
                }
                return Ok(out);
            }
            if is_ws(b) {
                continue;
            }
            if let Some(val) = hex_val(b) {
                if let Some(hi) = high.take() {
                    out.push((hi << 4) | val);
                } else {
                    high = Some(val);
                }
            }
        }
        Ok(out)
    }

    fn parse_literal_string(&mut self) -> Result<Vec<u8>> {
        self.pos += 1; // '('
        let mut out = Vec::new();
        let mut depth = 1usize;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'(' => {
                    depth += 1;
                    ensure!(depth <= 256, "PDF string parenthesis depth exceeded");
                    out.push(b'(');
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Ok(out);
                    }
                    out.push(b')');
                }
                b'\\' => {
                    let Some(&esc) = self.bytes.get(self.pos) else {
                        break;
                    };
                    self.pos += 1;
                    match esc {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'(' => out.push(b'('),
                        b')' => out.push(b')'),
                        b'\\' => out.push(b'\\'),
                        b'\n' => {}
                        b'\r' => {
                            if self.bytes.get(self.pos) == Some(&b'\n') {
                                self.pos += 1;
                            }
                        }
                        b'0'..=b'7' => {
                            let mut val = esc - b'0';
                            for _ in 0..2 {
                                if let Some(&d) = self.bytes.get(self.pos)
                                    && (b'0'..=b'7').contains(&d)
                                {
                                    val = val.wrapping_mul(8).wrapping_add(d - b'0');
                                    self.pos += 1;
                                } else {
                                    break;
                                }
                            }
                            out.push(val);
                        }
                        other => out.push(other),
                    }
                }
                b'\r' => {
                    if self.bytes.get(self.pos) == Some(&b'\n') {
                        self.pos += 1;
                    }
                    out.push(b'\n');
                }
                other => out.push(other),
            }
        }
        Ok(out)
    }

    fn parse_array(&mut self, depth: usize) -> Result<PdfObj> {
        self.pos += 1; // '['
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments();
            ensure!(self.pos < self.bytes.len(), "unterminated PDF array");
            if self.bytes[self.pos] == b']' {
                self.pos += 1;
                return Ok(PdfObj::Array(items));
            }
            items.push(self.parse_obj(depth + 1)?);
        }
    }

    fn parse_dict_or_stream(&mut self, depth: usize) -> Result<PdfObj> {
        self.pos += 2; // "<<"
        let mut dict = HashMap::new();
        loop {
            self.skip_ws_and_comments();
            ensure!(self.pos < self.bytes.len(), "unterminated PDF dictionary");
            if self.starts_with(b">>") {
                self.pos += 2;
                break;
            }
            ensure!(self.bytes[self.pos] == b'/', "expected PDF dictionary key");
            let key = self.parse_name();
            let val = self.parse_obj(depth + 1)?;
            dict.insert(key, val);
        }
        let saved = self.pos;
        self.skip_ws_and_comments();
        if self.starts_with(b"stream")
            && self
                .bytes
                .get(self.pos + 6)
                .is_some_and(|&b| b == b'\r' || b == b'\n')
        {
            self.pos += 6;
            if self.bytes.get(self.pos) == Some(&b'\r') {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) == Some(&b'\n') {
                self.pos += 1;
            }
            let stream_start = self.pos;
            let declared_len = match dict.get(b"Length".as_slice()) {
                Some(PdfObj::Int(n)) if *n >= 0 => usize::try_from(*n).ok(),
                _ => None,
            };
            let stream_end = if let Some(len) = declared_len
                && stream_start
                    .checked_add(len)
                    .is_some_and(|end| end <= self.bytes.len())
            {
                stream_start + len
            } else {
                find_endstream(self.bytes, stream_start)?
            };
            return Ok(PdfObj::Stream {
                dict,
                range: (stream_start, stream_end),
            });
        }
        self.pos = saved;
        Ok(PdfObj::Dict(dict))
    }
}

fn find_endstream(bytes: &[u8], start: usize) -> Result<usize> {
    let hay = &bytes[start..];
    let marker = b"endstream";
    let mut off = 0usize;
    while let Some(rel) = hay[off..].windows(marker.len()).position(|w| w == marker) {
        let abs = start + off + rel;
        let before_ok = abs == start || matches!(bytes[abs - 1], b'\n' | b'\r' | b' ');
        let after_ok = bytes
            .get(abs + marker.len())
            .is_none_or(|&b| is_ws(b) || b == b'e');
        if before_ok && after_ok {
            let mut end = abs;
            if end > start && bytes[end - 1] == b'\n' {
                end -= 1;
            }
            if end > start && bytes[end - 1] == b'\r' {
                end -= 1;
            }
            return Ok(end);
        }
        off += rel + 1;
    }
    bail!("unterminated PDF stream");
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_stream(
    dict: &HashMap<Vec<u8>, PdfObj>,
    raw: &[u8],
    budget: &mut usize,
) -> Result<Vec<u8>> {
    let filters: Vec<&[u8]> = match dict.get(b"Filter".as_slice()) {
        None => Vec::new(),
        Some(PdfObj::Name(name)) => vec![name.as_slice()],
        Some(PdfObj::Array(arr)) => arr.iter().filter_map(PdfObj::as_name).collect(),
        _ => bail!("invalid PDF stream /Filter"),
    };

    if filters.is_empty() {
        let cap = MAX_STREAM_DECOMPRESSED.min(*budget);
        ensure!(raw.len() <= cap, "PDF raw stream exceeded budget");
        *budget -= raw.len();
        return Ok(raw.to_vec());
    }

    let mut current = raw.to_vec();
    for (idx, filter) in filters.iter().enumerate() {
        let cap = MAX_STREAM_DECOMPRESSED.min(*budget);
        current = match *filter {
            b"FlateDecode" | b"Fl" => decompress_flate(&current, cap)?,
            b"ASCIIHexDecode" | b"AHx" => decode_ascii_hex(&current, cap)?,
            b"ASCII85Decode" | b"A85" => decode_ascii_85(&current, cap)?,
            _ => bail!("unsupported PDF stream filter"),
        };
        if let Some(parms) = decode_parms_at(dict.get(b"DecodeParms".as_slice()), idx) {
            current = apply_predictor(&current, parms)?;
        }
    }
    ensure!(
        current.len() <= *budget && current.len() <= MAX_STREAM_DECOMPRESSED,
        "PDF decoded stream exceeded budget"
    );
    *budget -= current.len();
    Ok(current)
}

fn decode_parms_at(obj: Option<&PdfObj>, idx: usize) -> Option<&HashMap<Vec<u8>, PdfObj>> {
    match obj {
        Some(PdfObj::Dict(d)) if idx == 0 => Some(d),
        Some(PdfObj::Array(arr)) => arr.get(idx).and_then(PdfObj::as_dict),
        _ => None,
    }
}

fn decompress_flate(raw: &[u8], cap: usize) -> Result<Vec<u8>> {
    let decoder = ZlibDecoder::new(raw);
    let mut out = Vec::new();
    decoder
        .take((cap + 1) as u64)
        .read_to_end(&mut out)
        .context("decompress PDF FlateDecode stream")?;
    ensure!(out.len() <= cap, "PDF FlateDecode stream exceeded size cap");
    Ok(out)
}

fn decode_ascii_hex(raw: &[u8], cap: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut high = None;
    for &b in raw {
        if b == b'>' {
            break;
        }
        if is_ws(b) {
            continue;
        }
        if let Some(v) = hex_val(b) {
            if let Some(hi) = high.take() {
                ensure!(out.len() < cap, "ASCIIHexDecode exceeded cap");
                out.push((hi << 4) | v);
            } else {
                high = Some(v);
            }
        }
    }
    if let Some(hi) = high {
        ensure!(out.len() < cap, "ASCIIHexDecode exceeded cap");
        out.push(hi << 4);
    }
    Ok(out)
}

fn decode_ascii_85(raw: &[u8], cap: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut tuple = [0_u32; 5];
    let mut count = 0usize;
    let mut i = 0usize;
    while i < raw.len() {
        let b = raw[i];
        i += 1;
        if is_ws(b) {
            continue;
        }
        if b == b'~' && raw.get(i) == Some(&b'>') {
            break;
        }
        if b == b'z' && count == 0 {
            ensure!(out.len() + 4 <= cap, "ASCII85Decode exceeded cap");
            out.extend_from_slice(&[0; 4]);
            continue;
        }
        if !(b'!'..=b'u').contains(&b) {
            continue;
        }
        tuple[count] = u32::from(b - b'!');
        count += 1;
        if count == 5 {
            let mut val: u64 = 0;
            for &d in &tuple {
                val = val * 85 + u64::from(d);
            }
            ensure!(val <= u64::from(u32::MAX), "invalid ASCII85 tuple");
            ensure!(out.len() + 4 <= cap, "ASCII85Decode exceeded cap");
            out.extend_from_slice(&(val as u32).to_be_bytes());
            count = 0;
        }
    }
    if count >= 2 {
        for slot in &mut tuple[count..] {
            *slot = 84;
        }
        let mut val: u64 = 0;
        for &d in &tuple {
            val = val * 85 + u64::from(d);
        }
        let bytes = (val as u32).to_be_bytes();
        let take = count - 1;
        ensure!(out.len() + take <= cap, "ASCII85Decode exceeded cap");
        out.extend_from_slice(&bytes[..take]);
    }
    Ok(out)
}

fn apply_predictor(data: &[u8], parms: &HashMap<Vec<u8>, PdfObj>) -> Result<Vec<u8>> {
    let predictor = parms
        .get(b"Predictor".as_slice())
        .and_then(PdfObj::as_i64)
        .unwrap_or(1);
    if predictor <= 1 {
        return Ok(data.to_vec());
    }
    let columns = usize::try_from(
        parms
            .get(b"Columns".as_slice())
            .and_then(PdfObj::as_i64)
            .unwrap_or(1)
            .max(1),
    )?;
    let colors = usize::try_from(
        parms
            .get(b"Colors".as_slice())
            .and_then(PdfObj::as_i64)
            .unwrap_or(1)
            .max(1),
    )?;
    let bpc = usize::try_from(
        parms
            .get(b"BitsPerComponent".as_slice())
            .and_then(PdfObj::as_i64)
            .unwrap_or(8)
            .max(1),
    )?;
    let bpp = (colors * bpc).div_ceil(8);
    let row_len = (columns * colors * bpc).div_ceil(8);
    ensure!(
        row_len > 0 && row_len <= MAX_STREAM_DECOMPRESSED,
        "invalid predictor row size"
    );

    if predictor == 2 {
        ensure!(bpc == 8, "unsupported TIFF predictor BitsPerComponent");
        let mut out = data.to_vec();
        for row in out.chunks_mut(row_len) {
            for i in bpp..row.len() {
                row[i] = row[i].wrapping_add(row[i - bpp]);
            }
        }
        return Ok(out);
    }

    if predictor >= 10 {
        let stride = row_len + 1;
        let rows = data.len() / stride;
        let mut out = Vec::with_capacity(rows * row_len);
        let mut prev = vec![0_u8; row_len];
        for row_idx in 0..rows {
            let chunk = &data[row_idx * stride..(row_idx + 1) * stride];
            let filter = chunk[0];
            let src = &chunk[1..];
            let mut cur = vec![0_u8; row_len];
            match filter {
                0 => cur.copy_from_slice(src),
                1 => {
                    for i in 0..row_len {
                        let left = if i >= bpp { cur[i - bpp] } else { 0 };
                        cur[i] = src[i].wrapping_add(left);
                    }
                }
                2 => {
                    for i in 0..row_len {
                        cur[i] = src[i].wrapping_add(prev[i]);
                    }
                }
                3 => {
                    for i in 0..row_len {
                        let left = if i >= bpp { u16::from(cur[i - bpp]) } else { 0 };
                        let up = u16::from(prev[i]);
                        cur[i] = src[i].wrapping_add(((left + up) / 2) as u8);
                    }
                }
                4 => {
                    for i in 0..row_len {
                        let a = if i >= bpp { cur[i - bpp] } else { 0 };
                        let b = prev[i];
                        let c = if i >= bpp { prev[i - bpp] } else { 0 };
                        cur[i] = src[i].wrapping_add(paeth(a, b, c));
                    }
                }
                _ => bail!("unsupported PNG predictor row filter"),
            }
            out.extend_from_slice(&cur);
            prev = cur;
        }
        return Ok(out);
    }
    Ok(data.to_vec())
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let a = i32::from(a);
    let b = i32::from(b);
    let c = i32::from(c);
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

#[derive(Clone, Default)]
struct CMap {
    lengths_mask: u8,
    map: HashMap<(u8, u32), String>,
}

impl CMap {
    fn parse(bytes: &[u8]) -> Self {
        let mut cmap = Self::default();
        let tokens = tokenize_cmap(bytes);
        let mut i = 0usize;
        while i < tokens.len() {
            match tokens[i].as_slice() {
                b"begincodespacerange" => {
                    i += 1;
                    while i + 1 < tokens.len() && tokens[i] != b"endcodespacerange" {
                        if let Some(lo) = parse_cmap_hex(&tokens[i]) {
                            let len = lo.len().min(4) as u8;
                            if len > 0 {
                                cmap.lengths_mask |= 1 << (len - 1);
                            }
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
                b"beginbfchar" => {
                    i += 1;
                    while i + 1 < tokens.len() && tokens[i] != b"endbfchar" {
                        if let (Some(src), Some(dst)) =
                            (parse_cmap_hex(&tokens[i]), parse_cmap_hex(&tokens[i + 1]))
                        {
                            if cmap.map.len() < MAX_CMAP_ENTRIES
                                && !src.is_empty()
                                && src.len() <= 4
                            {
                                let key_len = src.len() as u8;
                                cmap.lengths_mask |= 1 << (key_len - 1);
                                let key_val = read_be_uint(&src) as u32;
                                let text = decode_cmap_dst(&dst);
                                if !text.is_empty() {
                                    cmap.map.insert((key_len, key_val), text);
                                }
                            }
                            i += 2;
                        } else {
                            i += 1;
                        }
                    }
                }
                b"beginbfrange" => {
                    i += 1;
                    while i + 2 < tokens.len() && tokens[i] != b"endbfrange" {
                        if let (Some(lo_bytes), Some(hi_bytes)) =
                            (parse_cmap_hex(&tokens[i]), parse_cmap_hex(&tokens[i + 1]))
                            && lo_bytes.len() == hi_bytes.len()
                            && !lo_bytes.is_empty()
                            && lo_bytes.len() <= 4
                        {
                            let key_len = lo_bytes.len() as u8;
                            cmap.lengths_mask |= 1 << (key_len - 1);
                            let lo = read_be_uint(&lo_bytes) as u32;
                            let hi = read_be_uint(&hi_bytes) as u32;
                            if tokens[i + 2] == b"[" {
                                i += 3;
                                let mut code = lo;
                                while i < tokens.len() && tokens[i] != b"]" {
                                    if code <= hi
                                        && cmap.map.len() < MAX_CMAP_ENTRIES
                                        && let Some(dst) = parse_cmap_hex(&tokens[i])
                                    {
                                        let text = decode_cmap_dst(&dst);
                                        if !text.is_empty() {
                                            cmap.map.insert((key_len, code), text);
                                        }
                                    }
                                    code = code.saturating_add(1);
                                    i += 1;
                                }
                                if i < tokens.len() && tokens[i] == b"]" {
                                    i += 1;
                                }
                            } else if let Some(mut dst) = parse_cmap_hex(&tokens[i + 2]) {
                                let count = hi.saturating_sub(lo).min(MAX_CMAP_ENTRIES as u32);
                                for offset in 0..=count {
                                    if cmap.map.len() >= MAX_CMAP_ENTRIES {
                                        break;
                                    }
                                    let text = decode_cmap_dst(&dst);
                                    if !text.is_empty() {
                                        cmap.map.insert((key_len, lo + offset), text);
                                    }
                                    if !increment_be_bytes(&mut dst) {
                                        break;
                                    }
                                }
                                i += 3;
                            } else {
                                i += 3;
                            }
                        } else {
                            i += 1;
                        }
                    }
                }
                _ => i += 1,
            }
        }
        cmap
    }

    fn decode(&self, bytes: &[u8], out: &mut String) -> bool {
        if self.map.is_empty() {
            return false;
        }
        let mut pos = 0usize;
        let mut matched_any = false;
        let try_two_first = (self.lengths_mask & 0b0010) != 0;
        while pos < bytes.len() {
            let mut decoded = false;
            if try_two_first && pos + 2 <= bytes.len() {
                let code = u32::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
                if let Some(s) = self.map.get(&(2, code)) {
                    out.push_str(s);
                    pos += 2;
                    matched_any = true;
                    decoded = true;
                }
            }
            if !decoded && (self.lengths_mask & 0b0001) != 0 {
                let code = u32::from(bytes[pos]);
                if let Some(s) = self.map.get(&(1, code)) {
                    out.push_str(s);
                    pos += 1;
                    matched_any = true;
                    decoded = true;
                }
            }
            if !decoded && !try_two_first && pos + 2 <= bytes.len() {
                let code = u32::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
                if let Some(s) = self.map.get(&(2, code)) {
                    out.push_str(s);
                    pos += 2;
                    matched_any = true;
                    decoded = true;
                }
            }
            if !decoded {
                // Consume 2 bytes when exclusively 2-byte codespace, else 1 byte.
                if self.lengths_mask == 0b0010 && pos + 2 <= bytes.len() {
                    pos += 2;
                } else {
                    let b = bytes[pos];
                    if (0x20..=0x7E).contains(&b) {
                        out.push(char::from(b));
                    }
                    pos += 1;
                }
            }
        }
        matched_any
    }
}

fn tokenize_cmap(bytes: &[u8]) -> Vec<Vec<u8>> {
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if is_ws(b) {
            i += 1;
        } else if b == b'%' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
        } else if b == b'<' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'>' {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            tokens.push(bytes[start..i].to_vec());
        } else if b == b'[' || b == b']' {
            tokens.push(vec![b]);
            i += 1;
        } else {
            let start = i;
            while i < bytes.len() && !is_ws(bytes[i]) && !is_delim(bytes[i]) {
                i += 1;
            }
            if i == start {
                i += 1;
            } else {
                tokens.push(bytes[start..i].to_vec());
            }
        }
    }
    tokens
}

fn parse_cmap_hex(tok: &[u8]) -> Option<Vec<u8>> {
    if tok.len() < 2 || tok[0] != b'<' || tok[tok.len() - 1] != b'>' {
        return None;
    }
    let mut out = Vec::new();
    let mut high = None;
    for &b in &tok[1..tok.len() - 1] {
        if is_ws(b) {
            continue;
        }
        let val = hex_val(b)?;
        if let Some(hi) = high.take() {
            out.push((hi << 4) | val);
        } else {
            high = Some(val);
        }
    }
    if let Some(hi) = high {
        out.push(hi << 4);
    }
    Some(out)
}

fn decode_cmap_dst(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes.len().is_multiple_of(2) {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        char::decode_utf16(units)
            .filter_map(Result::ok)
            .filter(|&c| c != '\0')
            .collect()
    } else if bytes.len() == 1 && bytes[0] != 0 {
        String::from(char::from(bytes[0]))
    } else {
        String::new()
    }
}

fn increment_be_bytes(bytes: &mut [u8]) -> bool {
    for b in bytes.iter_mut().rev() {
        if *b < u8::MAX {
            *b += 1;
            return true;
        }
        *b = 0;
    }
    false
}

#[derive(Clone, Copy, Default)]
enum BaseEncoding {
    #[default]
    WinAnsi,
    MacRoman,
    PdfDoc,
}

fn base_encoding_from_name(name: &[u8]) -> BaseEncoding {
    match name {
        b"MacRomanEncoding" => BaseEncoding::MacRoman,
        b"PDFDocEncoding" => BaseEncoding::PdfDoc,
        _ => BaseEncoding::WinAnsi,
    }
}

#[derive(Clone, Default)]
struct FontDecoder {
    to_unicode: Option<CMap>,
    encoding: BaseEncoding,
    differences: HashMap<u8, char>,
}

impl FontDecoder {
    fn decode_into(&self, bytes: &[u8], out: &mut String) {
        if let Some(cmap) = &self.to_unicode
            && !cmap.map.is_empty()
        {
            cmap.decode(bytes, out);
            return;
        }
        if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len().is_multiple_of(2) {
            let units = bytes[2..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c));
            for ch in char::decode_utf16(units).flatten() {
                if ch != '\0' {
                    out.push(ch);
                }
            }
            return;
        }
        for &b in bytes {
            if let Some(&ch) = self.differences.get(&b) {
                out.push(ch);
            } else if let Some(ch) = decode_single_byte(b, self.encoding) {
                out.push(ch);
            }
        }
    }
}

fn decode_single_byte(b: u8, enc: BaseEncoding) -> Option<char> {
    if (0x20..=0x7E).contains(&b) {
        return Some(char::from(b));
    }
    if matches!(b, b'\n' | b'\r') {
        return Some('\n');
    }
    if b == b'\t' {
        return Some(' ');
    }
    match enc {
        BaseEncoding::WinAnsi => {
            const WIN1252_80_9F: [char; 32] = [
                '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0',
                '\0', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
            ];
            if (0x80..=0x9F).contains(&b) {
                let c = WIN1252_80_9F[(b - 0x80) as usize];
                (c != '\0').then_some(c)
            } else if b >= 0xA0 {
                Some(char::from(b))
            } else {
                None
            }
        }
        BaseEncoding::PdfDoc => {
            const PDFDOC_80_9F: [char; 32] = [
                '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘',
                '’', '‚', '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\0',
            ];
            if (0x80..=0x9F).contains(&b) {
                let c = PDFDOC_80_9F[(b - 0x80) as usize];
                (c != '\0').then_some(c)
            } else if b >= 0xA0 {
                Some(char::from(b))
            } else {
                None
            }
        }
        BaseEncoding::MacRoman => {
            const MACROMAN_80_FF: [char; 128] = [
                'Ä', 'Å', 'Ç', 'É', 'Ñ', 'Ö', 'Ü', 'á', 'à', 'â', 'ä', 'ã', 'å', 'ç', 'é', 'è',
                'ê', 'ë', 'í', 'ì', 'î', 'ï', 'ñ', 'ó', 'ò', 'ô', 'ö', 'õ', 'ú', 'ù', 'û', 'ü',
                '†', '°', '¢', '£', '§', '•', '¶', 'ß', '®', '©', '™', '´', '¨', '≠', 'Æ', 'Ø',
                '∞', '±', '≤', '≥', '¥', 'µ', '∂', '∑', '∏', 'π', '∫', 'ª', 'º', 'Ω', 'æ', 'ø',
                '¿', '¡', '¬', '√', 'ƒ', '≈', '∆', '«', '»', '…', '\u{00A0}', 'À', 'Ã', 'Õ', 'Œ',
                'œ', '–', '—', '“', '”', '‘', '’', '÷', '◊', 'ÿ', 'Ÿ', '⁄', '€', '‹', '›', 'ﬁ',
                'ﬂ', '‡', '·', '‚', '„', '‰', 'Â', 'Ê', 'Á', 'Ë', 'È', 'Í', 'Î', 'Ï', 'Ì', 'Ó',
                'Ô', '\u{F8FF}', 'Ò', 'Ú', 'Û', 'Ù', 'ı', 'ˆ', '˜', '¯', '˘', '˙', '˚', '¸', '˝',
                '˛', 'ˇ',
            ];
            if b >= 0x80 {
                Some(MACROMAN_80_FF[(b - 0x80) as usize])
            } else {
                None
            }
        }
    }
}

fn glyph_name_to_char(name: &[u8]) -> Option<char> {
    if name.len() == 1 && (0x20..=0x7E).contains(&name[0]) {
        return Some(char::from(name[0]));
    }
    if let Some(hex) = name.strip_prefix(b"uni")
        && hex.len() == 4
        && let Ok(s) = std::str::from_utf8(hex)
        && let Ok(cp) = u32::from_str_radix(s, 16)
    {
        return char::from_u32(cp);
    }
    match name {
        b"space" | b"nonbreakingspace" => Some(' '),
        b"exclam" => Some('!'),
        b"quotedbl" => Some('"'),
        b"numbersign" => Some('#'),
        b"dollar" => Some('$'),
        b"percent" => Some('%'),
        b"ampersand" => Some('&'),
        b"quotesingle" => Some('\''),
        b"parenleft" => Some('('),
        b"parenright" => Some(')'),
        b"asterisk" => Some('*'),
        b"plus" => Some('+'),
        b"comma" => Some(','),
        b"hyphen" | b"minus" => Some('-'),
        b"period" => Some('.'),
        b"slash" => Some('/'),
        b"zero" => Some('0'),
        b"one" => Some('1'),
        b"two" => Some('2'),
        b"three" => Some('3'),
        b"four" => Some('4'),
        b"five" => Some('5'),
        b"six" => Some('6'),
        b"seven" => Some('7'),
        b"eight" => Some('8'),
        b"nine" => Some('9'),
        b"colon" => Some(':'),
        b"semicolon" => Some(';'),
        b"less" => Some('<'),
        b"equal" => Some('='),
        b"greater" => Some('>'),
        b"question" => Some('?'),
        b"at" => Some('@'),
        b"bracketleft" => Some('['),
        b"backslash" => Some('\\'),
        b"bracketright" => Some(']'),
        b"underscore" => Some('_'),
        b"grave" => Some('`'),
        b"braceleft" => Some('{'),
        b"bar" => Some('|'),
        b"braceright" => Some('}'),
        b"asciitilde" => Some('~'),
        b"bullet" => Some('•'),
        b"endash" => Some('–'),
        b"emdash" => Some('—'),
        b"quoteleft" => Some('‘'),
        b"quoteright" => Some('’'),
        b"quotedblleft" => Some('“'),
        b"quotedblright" => Some('”'),
        b"ellipsis" => Some('…'),
        b"Euro" => Some('€'),
        b"trademark" => Some('™'),
        b"copyright" => Some('©'),
        b"registered" => Some('®'),
        _ => None,
    }
}

enum ContentToken {
    Num(f64),
    Name(Vec<u8>),
    Str(Vec<u8>),
    Array(Vec<ContentToken>),
    Op(Vec<u8>),
}

fn pop_num(stack: &mut Vec<ContentToken>) -> Option<f64> {
    match stack.pop()? {
        ContentToken::Num(n) => Some(n),
        _ => None,
    }
}

fn pop_name(stack: &mut Vec<ContentToken>) -> Option<Vec<u8>> {
    match stack.pop()? {
        ContentToken::Name(n) => Some(n),
        _ => None,
    }
}

fn pop_str(stack: &mut Vec<ContentToken>) -> Option<Vec<u8>> {
    match stack.pop()? {
        ContentToken::Str(s) => Some(s),
        _ => None,
    }
}

fn tokenize_content(stream: &[u8]) -> Vec<ContentToken> {
    let mut tokens = Vec::new();
    let mut lexer = Lexer::new(stream, 0);
    while lexer.pos < stream.len() {
        lexer.skip_ws_and_comments();
        if lexer.pos >= stream.len() {
            break;
        }
        let b = stream[lexer.pos];
        match b {
            b'(' => {
                if let Ok(s) = lexer.parse_literal_string() {
                    tokens.push(ContentToken::Str(s));
                }
            }
            b'<' => {
                if lexer.starts_with(b"<<") {
                    skip_inline_dict(&mut lexer);
                } else if let Ok(s) = lexer.parse_hex_string() {
                    tokens.push(ContentToken::Str(s));
                }
            }
            b'[' => {
                tokens.push(parse_content_array(&mut lexer, 0));
            }
            b'/' => {
                tokens.push(ContentToken::Name(lexer.parse_name()));
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                if let Ok(obj) = lexer.parse_number() {
                    let num = match obj {
                        PdfObj::Int(n) => n as f64,
                        PdfObj::Real(f) => f,
                        _ => 0.0,
                    };
                    tokens.push(ContentToken::Num(num));
                }
            }
            _ => {
                let kw = lexer.read_keyword();
                if kw.is_empty() {
                    lexer.pos += 1;
                } else if kw.as_slice() == b"BI" {
                    skip_inline_image(&mut lexer);
                } else {
                    tokens.push(ContentToken::Op(kw));
                }
            }
        }
    }
    tokens
}

fn parse_content_array(lexer: &mut Lexer<'_>, depth: usize) -> ContentToken {
    lexer.pos += 1; // '['
    let mut items = Vec::new();
    if depth >= 32 {
        return ContentToken::Array(items);
    }
    while lexer.pos < lexer.bytes.len() {
        lexer.skip_ws_and_comments();
        if lexer.pos >= lexer.bytes.len() {
            break;
        }
        let b = lexer.bytes[lexer.pos];
        match b {
            b']' => {
                lexer.pos += 1;
                break;
            }
            b'(' => {
                if let Ok(s) = lexer.parse_literal_string() {
                    items.push(ContentToken::Str(s));
                }
            }
            b'<' => {
                if lexer.starts_with(b"<<") {
                    skip_inline_dict(lexer);
                } else if let Ok(s) = lexer.parse_hex_string() {
                    items.push(ContentToken::Str(s));
                }
            }
            b'[' => items.push(parse_content_array(lexer, depth + 1)),
            b'/' => items.push(ContentToken::Name(lexer.parse_name())),
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                if let Ok(obj) = lexer.parse_number() {
                    let num = match obj {
                        PdfObj::Int(n) => n as f64,
                        PdfObj::Real(f) => f,
                        _ => 0.0,
                    };
                    items.push(ContentToken::Num(num));
                }
            }
            _ => {
                let kw = lexer.read_keyword();
                if kw.is_empty() {
                    lexer.pos += 1;
                }
            }
        }
    }
    ContentToken::Array(items)
}

fn skip_inline_dict(lexer: &mut Lexer<'_>) {
    lexer.pos += 2;
    let mut depth = 1usize;
    while lexer.pos < lexer.bytes.len() && depth > 0 {
        if lexer.starts_with(b"<<") {
            depth += 1;
            lexer.pos += 2;
        } else if lexer.starts_with(b">>") {
            depth -= 1;
            lexer.pos += 2;
        } else if lexer.bytes[lexer.pos] == b'(' {
            let _ = lexer.parse_literal_string();
        } else {
            lexer.pos += 1;
        }
    }
}

fn skip_inline_image(lexer: &mut Lexer<'_>) {
    while lexer.pos < lexer.bytes.len() {
        if lexer.starts_with(b"ID") && lexer.bytes.get(lexer.pos + 2).is_some_and(|&b| is_ws(b)) {
            lexer.pos += 3;
            break;
        }
        lexer.pos += 1;
    }
    while lexer.pos + 2 <= lexer.bytes.len() {
        if matches!(lexer.bytes[lexer.pos], b'\n' | b'\r' | b' ')
            && lexer.bytes[lexer.pos + 1..].starts_with(b"EI")
            && lexer.bytes.get(lexer.pos + 3).is_none_or(|&b| is_ws(b))
        {
            lexer.pos += 3;
            return;
        }
        lexer.pos += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    fn flate(data: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn build_classic_pdf(objects: &[(u32, Vec<u8>)], root_id: u32) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let max_id = objects.iter().map(|(id, _)| *id).max().unwrap_or(0);
        let mut offsets = vec![0usize; max_id as usize + 1];
        for (id, body) in objects {
            offsets[*id as usize] = pdf.len();
            pdf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_offset = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n", max_id + 1).as_bytes());
        pdf.extend_from_slice(b"0000000000 65535 f \n");
        for off in &offsets[1..] {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root {root_id} 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                max_id + 1
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn extracts_multipage_pdf_with_flate_tounicode_and_tj_spacing() {
        let cmap = b"/CIDInit /ProcSet findresource begin\n\
            1 begincodespacerange <0000> <FFFF> endcodespacerange\n\
            2 beginbfchar\n<0001> <4E2D>\n<0002> <6587>\nendbfchar\n\
            1 beginbfrange\n<0010> <0011> <6D4B>\nendbfrange\nendcmap";
        let page1_stream = flate(
            b"BT /F1 12 Tf 72 720 Td [(Hello) -250 (World)] TJ T* (Line\\nTwo \\(ok\\)) Tj ET",
        );
        let page2_stream = flate(b"BT /F2 12 Tf <00010002> Tj 220 0 Td <00100011> Tj ET");
        let page3_stream = b"BT /F1 12 Tf <FEFF4E0A6D77> Tj ET".to_vec();

        let objs = vec![
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (
                2,
                b"<< /Type /Pages /Kids [3 0 R 4 0 R 5 0 R] /Count 3 >>".to_vec(),
            ),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 6 0 R >> >> /Contents 8 0 R >>"
                    .to_vec(),
            ),
            (
                4,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F2 7 0 R >> >> /Contents 9 0 R >>"
                    .to_vec(),
            ),
            (
                5,
                b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 6 0 R >> >> /Contents 10 0 R >>"
                    .to_vec(),
            ),
            (6, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec()),
            (
                7,
                b"<< /Type /Font /Subtype /Type0 /ToUnicode 11 0 R >>".to_vec(),
            ),
            (
                8,
                [
                    format!(
                        "<< /Length {} /Filter /FlateDecode >>\nstream\n",
                        page1_stream.len()
                    )
                    .into_bytes(),
                    page1_stream,
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
            (
                9,
                [
                    format!(
                        "<< /Length {} /Filter /FlateDecode >>\nstream\n",
                        page2_stream.len()
                    )
                    .into_bytes(),
                    page2_stream,
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
            (
                10,
                [
                    format!("<< /Length {} >>\nstream\n", page3_stream.len()).into_bytes(),
                    page3_stream,
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
            (
                11,
                [
                    format!("<< /Length {} >>\nstream\n", cmap.len()).into_bytes(),
                    cmap.to_vec(),
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
        ];

        let pdf = build_classic_pdf(&objs, 1);
        let extracted = extract(&pdf).unwrap();
        assert_eq!(extracted.pages.len(), 3);
        assert_eq!(extracted.pages[0].number, 1);
        assert_eq!(extracted.pages[1].number, 2);
        assert_eq!(extracted.pages[2].number, 3);
        assert_eq!(
            &extracted.body[extracted.pages[0].start..extracted.pages[0].end],
            "Hello World\nLine\nTwo (ok)"
        );
        assert_eq!(
            &extracted.body[extracted.pages[1].start..extracted.pages[1].end],
            "中文 测浌"
        );
        assert_eq!(
            &extracted.body[extracted.pages[2].start..extracted.pages[2].end],
            "上海"
        );
    }

    #[test]
    fn extracts_xref_stream_and_objstm_pdf() {
        // Objects 1 (Catalog), 2 (Pages), 3 (Page) inside ObjStm 4; Content stream is 5; XRef stream is 6.
        let obj1 = b"<< /Type /Catalog /Pages 2 0 R >>";
        let obj2 = b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
        let obj3 = b"<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>";
        let mut header = Vec::new();
        let off1 = 0usize;
        let off2 = obj1.len() + 1;
        let off3 = off2 + obj2.len() + 1;
        header.extend_from_slice(format!("1 {off1} 2 {off2} 3 {off3} ").as_bytes());
        let first = header.len();
        let mut stm_plain = header;
        stm_plain.extend_from_slice(obj1);
        stm_plain.push(b' ');
        stm_plain.extend_from_slice(obj2);
        stm_plain.push(b' ');
        stm_plain.extend_from_slice(obj3);
        let stm_compressed = flate(&stm_plain);

        let content_plain = b"BT /F1 12 Tf (ObjStm Page Text) Tj ET";
        let content_compressed = flate(content_plain);

        let mut pdf = b"%PDF-1.5\n".to_vec();
        let off4 = pdf.len();
        pdf.extend_from_slice(
            format!(
                "4 0 obj\n<< /Type /ObjStm /N 3 /First {first} /Length {} /Filter /FlateDecode >>\nstream\n",
                stm_compressed.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&stm_compressed);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        let off5 = pdf.len();
        pdf.extend_from_slice(
            format!(
                "5 0 obj\n<< /Length {} /Filter /FlateDecode >>\nstream\n",
                content_compressed.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&content_compressed);
        pdf.extend_from_slice(b"\nendstream\nendobj\n");

        let off6 = pdf.len();
        let mut xref_data = Vec::new();
        let push_entry = |buf: &mut Vec<u8>, typ: u8, f1: u32, f2: u16| {
            buf.push(typ);
            buf.extend_from_slice(&f1.to_be_bytes());
            buf.extend_from_slice(&f2.to_be_bytes());
        };
        push_entry(&mut xref_data, 0, 0, 65535);
        push_entry(&mut xref_data, 2, 4, 0);
        push_entry(&mut xref_data, 2, 4, 1);
        push_entry(&mut xref_data, 2, 4, 2);
        push_entry(&mut xref_data, 1, off4 as u32, 0);
        push_entry(&mut xref_data, 1, off5 as u32, 0);
        push_entry(&mut xref_data, 1, off6 as u32, 0);
        let xref_compressed = flate(&xref_data);

        pdf.extend_from_slice(
            format!(
                "6 0 obj\n<< /Type /XRef /Size 7 /W [1 4 2] /Root 1 0 R /Length {} /Filter /FlateDecode >>\nstream\n",
                xref_compressed.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&xref_compressed);
        pdf.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{off6}\n%%EOF\n").as_bytes(),
        );

        let extracted = extract(&pdf).unwrap();
        assert_eq!(extracted.pages.len(), 1);
        assert_eq!(extracted.body.trim(), "ObjStm Page Text");
    }

    #[test]
    fn rejects_cycle_zip_bomb_and_malformed_pdf() {
        // 1. Missing header
        assert!(extract(b"not a pdf").is_err());

        // 2. /Pages cycle must fail cleanly instead of infinite recursion
        let cycle_pdf = build_classic_pdf(
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
                (2, b"<< /Type /Pages /Kids [2 0 R] /Count 1 >>".to_vec()),
            ],
            1,
        );
        assert!(extract(&cycle_pdf).is_err());

        // 3. Zip-bomb stream exceeding MAX_STREAM_DECOMPRESSED must be rejected
        let huge = vec![b'A'; MAX_STREAM_DECOMPRESSED + 4096];
        let bomb_stream = flate(&huge);
        let bomb_pdf = build_classic_pdf(
            &[
                (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
                (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
                (
                    3,
                    b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>".to_vec(),
                ),
                (
                    4,
                    [
                        format!(
                            "<< /Length {} /Filter /FlateDecode >>\nstream\n",
                            bomb_stream.len()
                        )
                        .into_bytes(),
                        bomb_stream,
                        b"\nendstream".to_vec(),
                    ]
                    .concat(),
                ),
            ],
            1,
        );
        assert!(extract(&bomb_pdf).is_err());

        // 4. Encrypted PDF trailer must be rejected cleanly
        let encrypted_pdf = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\nxref\n0 2\n0000000000 65535 f \n0000000009 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R /Encrypt 2 0 R >>\nstartxref\n46\n%%EOF\n";
        assert!(extract(encrypted_pdf).is_err());
    }

    #[test]
    fn extracts_nested_pages_inherited_resources_contents_array_and_predictor_xref() {
        // Test PNG Up predictor (Predictor 12) on /Type /XRef + inherited /Resources +
        // /Contents array + Tm/quote operators + Form XObject Do.
        let form_stream = flate(b"BT /F1 12 Tf (FormText) Tj ET");
        let part1 = flate(b"BT /F1 12 Tf 1 0 0 1 72 700 Tm (First) Tj 120 700 Tm (Word) Tj ET");
        let part2 = flate(b"BT /F1 12 Tf (Second) ' 0 0 (Quoted) \" /Fm1 Do ET");

        let mut pdf = b"%PDF-1.5\n".to_vec();
        let mut offsets = [0usize; 9];
        let objs: Vec<(u32, Vec<u8>)> = vec![
            (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
            (
                2,
                b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources << /Font << /F1 4 0 R >> /XObject << /Fm1 8 0 R >> >> >>".to_vec(),
            ),
            (
                3,
                b"<< /Type /Page /Parent 2 0 R /Contents [5 0 R 6 0 R] >>".to_vec(),
            ),
            (
                4,
                b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
                    .to_vec(),
            ),
            (
                5,
                [
                    format!("<< /Length {} /Filter /FlateDecode >>\nstream\n", part1.len())
                        .into_bytes(),
                    part1,
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
            (
                6,
                [
                    format!("<< /Length {} /Filter /FlateDecode >>\nstream\n", part2.len())
                        .into_bytes(),
                    part2,
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
            (7, b"null".to_vec()),
            (
                8,
                [
                    format!(
                        "<< /Type /XObject /Subtype /Form /BBox [0 0 100 100] /Length {} /Filter /FlateDecode >>\nstream\n",
                        form_stream.len()
                    )
                    .into_bytes(),
                    form_stream,
                    b"\nendstream".to_vec(),
                ]
                .concat(),
            ),
        ];
        for (id, body) in objs {
            offsets[id as usize] = pdf.len();
            pdf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
            pdf.extend_from_slice(&body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        let xref_off = pdf.len();
        let mut raw_rows: Vec<[u8; 7]> = Vec::new();
        let mk_row = |typ: u8, f1: u32, f2: u16| -> [u8; 7] {
            let mut r = [0u8; 7];
            r[0] = typ;
            r[1..5].copy_from_slice(&f1.to_be_bytes());
            r[5..7].copy_from_slice(&f2.to_be_bytes());
            r
        };
        raw_rows.push(mk_row(0, 0, 65535));
        for off in &offsets[1..=8] {
            raw_rows.push(mk_row(1, *off as u32, 0));
        }
        raw_rows.push(mk_row(1, xref_off as u32, 0));
        // Encode with PNG Up predictor (filter byte = 2)
        let mut predicted = Vec::new();
        let mut prev = [0u8; 7];
        for row in raw_rows {
            predicted.push(2); // PNG Up
            for i in 0..7 {
                predicted.push(row[i].wrapping_sub(prev[i]));
            }
            prev = row;
        }
        let xref_compressed = flate(&predicted);
        pdf.extend_from_slice(
            format!(
                "9 0 obj\n<< /Type /XRef /Size 10 /W [1 4 2] /Root 1 0 R /DecodeParms << /Predictor 12 /Columns 7 >> /Length {} /Filter /FlateDecode >>\nstream\n",
                xref_compressed.len()
            )
            .as_bytes(),
        );
        pdf.extend_from_slice(&xref_compressed);
        pdf.extend_from_slice(
            format!("\nendstream\nendobj\nstartxref\n{xref_off}\n%%EOF\n").as_bytes(),
        );

        let extracted = extract(&pdf).unwrap();
        assert_eq!(extracted.pages.len(), 1);
        assert!(extracted.body.contains("First Word"));
        assert!(extracted.body.contains("Second"));
        assert!(extracted.body.contains("Quoted"));
        assert!(extracted.body.contains("FormText"));
    }
}
