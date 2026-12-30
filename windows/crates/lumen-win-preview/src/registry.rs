//! Token-scoped `PREVIEW_ORIGIN` resource registry, sibling image resolver, and HTML shell wrapper.

use super::cloud::{
    ResidentRead, is_path_cloud_placeholder_or_disallowed, is_zh_locale, read_resident_bounded,
};
use super::formats::{
    count_html_text_matches, decode_html_entities, encode_json_string_array, extract_query_needles,
    is_safe_raster_data_uri, percent_decode, sniff_raster_image_mime,
};
use super::{
    MAX_HIGHLIGHT_MARKS, MAX_IMAGE_BYTES, MAX_PDF_PAGE_CACHE_BYTES, MAX_PDF_PAGE_CACHE_PAGES,
    MAX_REGISTRY_BYTES, MAX_REGISTRY_ENTRIES, PdfPageLookup, PdfSourceBacking, PreviewOutcome,
    TOKEN_SEQ,
};
use lumen_preview::ResolvedImageSource;
use lumen_win_foundation::shared::PreviewPayload;
use lumen_win_foundation::shared::{PREVIEW_ORIGIN, UI_ORIGIN};
use std::collections::{HashMap, VecDeque};
use std::fs;
#[cfg(unix)]
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;

#[derive(Clone, Debug)]
struct ActivePdfSession {
    doc_token: String,
    source: PdfSourceBacking,
    total_pages: usize,
    page_cache: HashMap<usize, Vec<u8>>,
    page_cache_order: VecDeque<usize>,
    page_cache_bytes: usize,
}

/// In-memory registry serving token-scoped preview HTML/asset bytes and DPI-aware virtual icons
/// over `PREVIEW_ORIGIN`.
#[derive(Clone, Debug, Default)]
pub struct PreviewResourceRegistry {
    entries: HashMap<String, (String, Vec<u8>)>,
    order: VecDeque<String>,
    total_bytes: usize,
    active_pdf: Option<ActivePdfSession>,
    cleared_active_pdf: bool,
    icon_entries: HashMap<String, Vec<u8>>,
    icon_order: VecDeque<String>,
    resident_files: HashMap<String, (String, PathBuf, usize)>,
    resident_file_order: VecDeque<String>,
}

impl PreviewResourceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn insert(&mut self, token: String, mime_type: String, bytes: Vec<u8>) {
        if let Some((_, old_bytes)) = self.entries.remove(&token) {
            self.total_bytes = self.total_bytes.saturating_sub(old_bytes.len());
            if let Some(pos) = self.order.iter().position(|existing| existing == &token) {
                self.order.remove(pos);
            }
        }
        let incoming_len = bytes.len();
        while !self.entries.is_empty()
            && (self.entries.len() >= MAX_REGISTRY_ENTRIES
                || self.total_bytes.saturating_add(incoming_len) > MAX_REGISTRY_BYTES)
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some((_, evicted)) = self.entries.remove(&oldest) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(incoming_len);
        self.order.push_back(token.clone());
        self.entries.insert(token, (mime_type, bytes));
    }

    pub fn get(&self, token: &str) -> Option<(&str, &[u8])> {
        self.entries
            .get(token)
            .map(|(mime, bytes)| (mime.as_str(), bytes.as_slice()))
    }

    /// Registers a validated local resident file reference under `PREVIEW_ORIGIN/<token>` without
    /// reading its bytes into memory; bytes are streamed on demand only when WebView2 requests it.
    pub fn register_resident_file(
        &mut self,
        token: String,
        mime_type: String,
        path: PathBuf,
        max_bytes: usize,
    ) {
        const MAX_RESIDENT_FILE_REFS: usize = 128;
        if let Some(pos) = self
            .resident_file_order
            .iter()
            .position(|existing| existing == &token)
        {
            self.resident_file_order.remove(pos);
        }
        while self.resident_files.len() >= MAX_RESIDENT_FILE_REFS {
            let Some(oldest) = self.resident_file_order.pop_front() else {
                break;
            };
            self.resident_files.remove(&oldest);
        }
        self.resident_file_order.push_back(token.clone());
        self.resident_files
            .insert(token, (mime_type, path, max_bytes));
    }

    /// Looks up a registered on-demand resident file reference (`(mime, path, max_bytes)`).
    pub fn get_resident_file(&self, token: &str) -> Option<(&str, &Path, usize)> {
        self.resident_files
            .get(token)
            .map(|(mime, path, max_bytes)| (mime.as_str(), path.as_path(), *max_bytes))
    }

    /// Returns `true` when `token` is registered either as in-memory bytes or an on-demand file reference.
    pub fn has_entry_or_resident_file(&self, token: &str) -> bool {
        self.entries.contains_key(token) || self.resident_files.contains_key(token)
    }

    /// Registers (and replaces any prior) active lazy-rendered PDF session.
    pub fn set_active_pdf(
        &mut self,
        doc_token: String,
        source: PdfSourceBacking,
        total_pages: usize,
        initial_pages: Vec<(usize, Vec<u8>)>,
    ) {
        self.active_pdf = Some(ActivePdfSession {
            doc_token: doc_token.clone(),
            source,
            total_pages,
            page_cache: HashMap::new(),
            page_cache_order: VecDeque::new(),
            page_cache_bytes: 0,
        });
        self.cleared_active_pdf = false;
        for (page, png_bytes) in initial_pages {
            self.cache_pdf_page(&doc_token, page, png_bytes);
        }
    }

    /// Drops any active lazy PDF session and cached page PNGs.
    pub fn clear_active_pdf(&mut self) {
        self.active_pdf = None;
        self.cleared_active_pdf = true;
    }

    /// Merges a thread-local staged registry into `self` in insertion order while holding the lock briefly.
    pub fn merge_from(&mut self, mut staged: PreviewResourceRegistry) {
        for token in staged.order.drain(..) {
            if let Some((mime, bytes)) = staged.entries.remove(&token) {
                self.insert(token, mime, bytes);
            }
        }
        if let Some(pdf_session) = staged.active_pdf.take() {
            self.active_pdf = Some(pdf_session);
            self.cleared_active_pdf = false;
        } else if staged.cleared_active_pdf {
            self.active_pdf = None;
            self.cleared_active_pdf = true;
        }
    }

    /// Looks up a rendered page in the active PDF session or returns its backing for off-lock render.
    pub fn lookup_pdf_page_or_source(&self, doc_token: &str, page: usize) -> PdfPageLookup {
        let Some(session) = self.active_pdf.as_ref() else {
            return PdfPageLookup::NotFound;
        };
        if session.doc_token != doc_token || page == 0 || page > session.total_pages {
            return PdfPageLookup::NotFound;
        }
        if let Some(bytes) = session.page_cache.get(&page) {
            return PdfPageLookup::Hit(bytes.clone());
        }
        PdfPageLookup::Miss(session.source.clone())
    }

    /// Stores a newly rasterized page PNG into the active PDF LRU cache if `doc_token` is still current.
    pub fn cache_pdf_page(&mut self, doc_token: &str, page: usize, png_bytes: Vec<u8>) {
        let Some(session) = self.active_pdf.as_mut() else {
            return;
        };
        if session.doc_token != doc_token || page == 0 || page > session.total_pages {
            return;
        }
        if let Some(old) = session.page_cache.remove(&page) {
            session.page_cache_bytes = session.page_cache_bytes.saturating_sub(old.len());
            if let Some(pos) = session
                .page_cache_order
                .iter()
                .position(|existing| *existing == page)
            {
                session.page_cache_order.remove(pos);
            }
        }
        let incoming_len = png_bytes.len();
        if incoming_len > MAX_PDF_PAGE_CACHE_BYTES {
            return;
        }
        while !session.page_cache.is_empty()
            && (session.page_cache.len() >= MAX_PDF_PAGE_CACHE_PAGES
                || session.page_cache_bytes.saturating_add(incoming_len) > MAX_PDF_PAGE_CACHE_BYTES)
        {
            let Some(oldest_page) = session.page_cache_order.pop_front() else {
                break;
            };
            if let Some(evicted) = session.page_cache.remove(&oldest_page) {
                session.page_cache_bytes = session.page_cache_bytes.saturating_sub(evicted.len());
            }
        }
        session.page_cache_bytes = session.page_cache_bytes.saturating_add(incoming_len);
        session.page_cache_order.push_back(page);
        session.page_cache.insert(page, png_bytes);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
        self.active_pdf = None;
        self.cleared_active_pdf = true;
    }

    /// Computes a deterministic URL-safe virtual icon key (`16`-char hex hash) for `raw_key`.
    pub fn icon_virtual_key(raw_key: &str) -> String {
        let digest = lumen_domain::crypto::sha256_hex(raw_key.as_bytes());
        digest[..16].to_string()
    }

    /// Registers raw PNG bytes under `PREVIEW_ORIGIN/icon/<key>` (capped at 512 icons,
    /// isolated from the preview document LRU so large previews never evict launcher icons).
    pub fn register_icon(&mut self, raw_key: &str, png_bytes: Vec<u8>) -> String {
        const MAX_ICON_ENTRIES: usize = 512;
        let safe_key = Self::icon_virtual_key(raw_key);
        if !self.icon_entries.contains_key(&safe_key) {
            while self.icon_entries.len() >= MAX_ICON_ENTRIES {
                let Some(oldest) = self.icon_order.pop_front() else {
                    break;
                };
                self.icon_entries.remove(&oldest);
            }
            self.icon_order.push_back(safe_key.clone());
        }
        self.icon_entries.insert(safe_key.clone(), png_bytes);
        format!("{PREVIEW_ORIGIN}/icon/{safe_key}")
    }

    /// Registers a `data:image/png;base64,...` icon URI as raw PNG bytes under `PREVIEW_ORIGIN/icon/<key>`.
    pub fn register_icon_data_uri(&mut self, raw_key: &str, data_uri: &str) -> Option<String> {
        let safe_key = Self::icon_virtual_key(raw_key);
        if self.icon_entries.contains_key(&safe_key) {
            return Some(format!("{PREVIEW_ORIGIN}/icon/{safe_key}"));
        }
        let b64 = data_uri.strip_prefix("data:image/png;base64,")?;
        let png_bytes = lumen_domain::crypto::base64_decode_strict(b64).ok()?;
        if png_bytes.is_empty() {
            return None;
        }
        Some(self.register_icon(raw_key, png_bytes))
    }

    /// Looks up cached raw PNG bytes for a sanitized `icon/<key>` subpath.
    pub fn get_icon(&self, safe_key: &str) -> Option<&[u8]> {
        self.icon_entries.get(safe_key).map(Vec::as_slice)
    }
}

/// Parses `pdf-page/<doc_token>/<1-based-page>` subpaths under `PREVIEW_ORIGIN`.
pub fn parse_pdf_page_subpath(subpath: &str) -> Option<(&str, usize)> {
    let rest = subpath.strip_prefix("pdf-page/")?;
    let (doc_token, page_str) = rest.split_once('/')?;
    if doc_token.is_empty()
        || doc_token.len() > 64
        || page_str.contains('/')
        || page_str.is_empty()
        || !doc_token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let page: usize = page_str.parse().ok()?;
    (page > 0).then_some((doc_token, page))
}

/// Returns `true` only when `url` is strictly inside Lumen's virtual WebView2 origins.
pub fn is_allowed_webview_url(url: &str) -> bool {
    has_origin_prefix(url, UI_ORIGIN) || has_origin_prefix(url, PREVIEW_ORIGIN)
}

fn has_origin_prefix(url: &str, origin: &str) -> bool {
    let Some(rest) = url.strip_prefix(origin) else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
}

/// Builds the virtual origin URL used to switch `.xlsx` sheets inside the isolated preview.
pub fn sheet_switch_url(token: &str, sheet_index: usize) -> String {
    format!("{PREVIEW_ORIGIN}/doc/{token}?sheet={sheet_index}")
}

/// Computes bounded logical preview viewport height (`240..=560` px) preserving aspect ratio.
pub fn compute_image_viewport_height(width: u32, height: u32) -> i32 {
    if width == 0 || height == 0 {
        return 360;
    }
    let scaled = ((f64::from(height) / f64::from(width)) * 520.0).round() as i32;
    scaled.clamp(240, 560)
}

pub(super) struct LocalSiblingImageResolver<'a> {
    base_dir: &'a Path,
    canonical_base: Option<PathBuf>,
    registry: &'a mut PreviewResourceRegistry,
    resolved_cache: HashMap<PathBuf, String>,
}

impl<'a> LocalSiblingImageResolver<'a> {
    pub(super) fn new(base_dir: &'a Path, registry: &'a mut PreviewResourceRegistry) -> Self {
        let canonical_base = fs::canonicalize(base_dir).ok();
        Self {
            base_dir,
            canonical_base,
            registry,
            resolved_cache: HashMap::new(),
        }
    }

    pub(super) fn resolve(&mut self, raw: &str) -> ResolvedImageSource {
        let mut trimmed = decode_html_entities(raw).trim().to_string();
        if trimmed.starts_with('<') && trimmed.ends_with('>') && trimmed.len() >= 2 {
            trimmed = trimmed[1..trimmed.len() - 1].trim().to_string();
        }
        if trimmed.is_empty() {
            return ResolvedImageSource::Invalid;
        }
        let cleaned_scheme: String = trimmed
            .chars()
            .filter(|c| !c.is_control() && !c.is_ascii_whitespace())
            .collect();
        let lower = cleaned_scheme.to_ascii_lowercase();

        if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("//")
        {
            return ResolvedImageSource::Remote(trimmed);
        }
        if lower.starts_with("javascript:")
            || lower.starts_with("vbscript:")
            || lower.starts_with("file:")
            || lower.starts_with("blob:")
            || lower.starts_with("lumen-local:")
        {
            return ResolvedImageSource::Invalid;
        }
        if lower.starts_with("data:") {
            return if is_safe_raster_data_uri(&trimmed) {
                ResolvedImageSource::Local(trimmed)
            } else {
                ResolvedImageSource::Invalid
            };
        }

        let path_only = trimmed.split(['?', '#']).next().unwrap_or("").trim();
        let decoded = percent_decode(path_only);
        if decoded.is_empty() || decoded.contains('\0') {
            return ResolvedImageSource::Invalid;
        }
        let candidate_rel = Path::new(&decoded);
        if candidate_rel.is_absolute()
            || decoded.starts_with('/')
            || decoded.starts_with('\\')
            || decoded.contains(':')
        {
            return ResolvedImageSource::Invalid;
        }
        if candidate_rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        }) {
            return ResolvedImageSource::Invalid;
        }

        let joined = self.base_dir.join(candidate_rel);
        if let Some(base_canon) = &self.canonical_base {
            if is_path_cloud_placeholder_or_disallowed(&joined) {
                return ResolvedImageSource::BlockedCloud;
            }
            if let Ok(target_canon) = fs::canonicalize(&joined)
                && !target_canon.starts_with(base_canon)
            {
                return ResolvedImageSource::Invalid;
            }
        }

        if let Some(cached) = self.resolved_cache.get(&joined) {
            return ResolvedImageSource::Local(cached.clone());
        }

        match read_resident_bounded(&joined, MAX_IMAGE_BYTES) {
            ResidentRead::Placeholder { .. } => ResolvedImageSource::BlockedCloud,
            ResidentRead::Bytes(bytes) => {
                let ext = joined.extension().and_then(|e| e.to_str());
                let Some(mime) = sniff_raster_image_mime(&bytes, ext) else {
                    return ResolvedImageSource::Invalid;
                };
                let tok = generate_random_hex(12);
                let key = format!("res/{tok}");
                self.registry.insert(key, mime.to_string(), bytes);
                let url = format!("{PREVIEW_ORIGIN}/res/{tok}");
                self.resolved_cache.insert(joined, url.clone());
                ResolvedImageSource::Local(url)
            }
            ResidentRead::Header { .. } | ResidentRead::Unavailable(_) => {
                ResolvedImageSource::Invalid
            }
        }
    }
}

pub(super) fn build_csp_meta(nonce: &str, allow_media_src: bool) -> String {
    if allow_media_src {
        format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src {PREVIEW_ORIGIN} data:; media-src {PREVIEW_ORIGIN}; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none';\">"
        )
    } else {
        format!(
            "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src {PREVIEW_ORIGIN} data:; style-src 'nonce-{nonce}'; script-src 'nonce-{nonce}'; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none';\">"
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn wrap_and_register(
    path_str: &str,
    title: &str,
    format: &str,
    body_html: &str,
    body_class: &str,
    extra_css: &str,
    query: Option<&str>,
    precomputed_matches: Option<usize>,
    sheet_names: Vec<String>,
    active_sheet: usize,
    total_pages: usize,
    current_page: usize,
    viewport_height: i32,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
) -> PreviewOutcome {
    wrap_and_register_with_media(
        path_str,
        title,
        format,
        body_html,
        body_class,
        extra_css,
        query,
        precomputed_matches,
        sheet_names,
        active_sheet,
        total_pages,
        current_page,
        viewport_height,
        locale,
        registry,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn wrap_and_register_with_media(
    path_str: &str,
    title: &str,
    format: &str,
    body_html: &str,
    body_class: &str,
    extra_css: &str,
    query: Option<&str>,
    precomputed_matches: Option<usize>,
    sheet_names: Vec<String>,
    active_sheet: usize,
    total_pages: usize,
    current_page: usize,
    viewport_height: i32,
    locale: &str,
    registry: &mut PreviewResourceRegistry,
    allow_media_src: bool,
) -> PreviewOutcome {
    let html_lang = if is_zh_locale(locale) { "zh-CN" } else { "en" };
    let nonce = generate_random_hex(16);
    let token = generate_random_hex(12);
    let needles = extract_query_needles(query);
    let match_count = precomputed_matches
        .unwrap_or_else(|| count_html_text_matches(body_html, &needles))
        .min(MAX_HIGHLIGHT_MARKS);
    let needles_json = encode_json_string_array(&needles);

    let csp = build_csp_meta(&nonce, allow_media_src);
    let css = base_document_css();
    let combined_css = if extra_css.is_empty() {
        css.to_string()
    } else {
        format!("{extra_css}\n{css}")
    };

    if !format.eq_ignore_ascii_case("pdf") {
        registry.clear_active_pdf();
    }

    let pdf_script = if format.eq_ignore_ascii_case("pdf") && body_class == "lumen-mode-pdf" {
        continuous_pdf_script()
    } else {
        ""
    };

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
{csp}
<style nonce="{nonce}">
{combined_css}
</style>
</head>
<body class="{body_class}">
<main class="lumen-doc-body">
{body_html}
</main>
<script nonce="{nonce}">
(function() {{
  const needles = {needles_json};
  const root = document.querySelector('.lumen-doc-body') || document.body;
  const skipTags = new Set(['SCRIPT', 'STYLE', 'MARK', 'NOSCRIPT', 'TEXTAREA']);

  function shouldSkip(node) {{
    let el = node.parentElement;
    while (el && el !== root) {{
      if (skipTags.has(el.tagName)) return true;
      if (el.classList && (
        el.classList.contains('lumen-sheet-tabs') ||
        el.classList.contains('lumen-remote-badge') ||
        el.classList.contains('lumen-img-fallback') ||
        el.classList.contains('lumen-truncated-note') ||
        el.classList.contains('lumen-row-num') ||
        el.classList.contains('lumen-file-header') ||
        el.classList.contains('lumen-pdf-header') ||
        el.classList.contains('lumen-pdf-page-badge') ||
        el.classList.contains('lumen-image-meta') ||
        el.classList.contains('lumen-pptx-slide-head') ||
        el.classList.contains('lumen-folder-kind') ||
        el.classList.contains('lumen-folder-meta') ||
        el.classList.contains('lumen-link-badges') ||
        el.classList.contains('lumen-link-note') ||
        el.classList.contains('lumen-media-meta')
      )) return true;
      el = el.parentElement;
    }}
    return false;
  }}

  const sheetTabs = Array.from(document.querySelectorAll('.lumen-sheet-tab'));
  const sheetPanels = Array.from(document.querySelectorAll('.lumen-sheet-panel'));
  let activeSheetIndex = sheetPanels.findIndex((p) => p.classList.contains('is-active'));
  if (activeSheetIndex < 0 && sheetPanels.length > 0) activeSheetIndex = 0;

  function currentSheetName() {{
    if (activeSheetIndex < 0 || activeSheetIndex >= sheetPanels.length) return null;
    return sheetPanels[activeSheetIndex].getAttribute('data-sheet-name') || null;
  }}

  function selectSheet(idx) {{
    const numeric = Number(idx);
    if (!Number.isFinite(numeric) || numeric < 0 || numeric >= sheetPanels.length) return;
    activeSheetIndex = numeric;
    sheetTabs.forEach((tab, i) => {{
      const on = i === numeric;
      tab.classList.toggle('is-active', on);
      tab.setAttribute('aria-selected', on ? 'true' : 'false');
    }});
    sheetPanels.forEach((panel, i) => {{
      panel.classList.toggle('is-active', i === numeric);
    }});
    if (window.__lumenPreview) {{
      window.__lumenPreview.activeSheet = currentSheetName();
      window.__lumenPreview.activeSheetIndex = activeSheetIndex;
    }}
  }}

  sheetTabs.forEach((tab) => {{
    tab.addEventListener('click', () => {{
      selectSheet(Number(tab.getAttribute('data-sheet-idx')));
    }});
  }});

  try {{
    const urlSheet = new URLSearchParams(window.location.search).get('sheet');
    if (urlSheet !== null && sheetPanels.length > 0) {{
      const parsed = Number(urlSheet);
      if (Number.isInteger(parsed)) selectSheet(parsed);
    }}
  }} catch (_) {{}}

  function collectTextNodes() {{
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, null);
    const nodes = [];
    let cur;
    while ((cur = walker.nextNode())) {{
      if (!cur.nodeValue || !cur.nodeValue.trim()) continue;
      if (shouldSkip(cur)) continue;
      nodes.push(cur);
    }}
    return nodes;
  }}

  function findRanges(text, terms) {{
    const lower = text.toLowerCase();
    const found = [];
    for (let t = 0; t < terms.length; t++) {{
      const needle = terms[t].toLowerCase();
      if (!needle) continue;
      let pos = 0;
      while (pos < lower.length) {{
        const idx = lower.indexOf(needle, pos);
        if (idx === -1) break;
        const end = idx + needle.length;
        let overlap = false;
        for (let k = 0; k < found.length; k++) {{
          if (idx < found[k].end && end > found[k].start) {{ overlap = true; break; }}
        }}
        if (!overlap) found.push({{ start: idx, end: end }});
        pos = end;
      }}
    }}
    found.sort((a, b) => a.start - b.start);
    return found;
  }}

  function applyHighlights(terms) {{
    const existing = Array.from(document.querySelectorAll('mark.lumen-hit'));
    if (!terms || terms.length === 0) return existing;
    const nodes = collectTextNodes();
    const marks = existing.slice();
    const maxMarks = {MAX_HIGHLIGHT_MARKS};
    for (let i = 0; i < nodes.length && marks.length < maxMarks; i++) {{
      const node = nodes[i];
      const text = node.nodeValue || '';
      const ranges = findRanges(text, terms);
      if (ranges.length === 0) continue;
      const frag = document.createDocumentFragment();
      let cursor = 0;
      for (let r = 0; r < ranges.length && marks.length < maxMarks; r++) {{
        const range = ranges[r];
        if (range.start > cursor) {{
          frag.appendChild(document.createTextNode(text.slice(cursor, range.start)));
        }}
        const mark = document.createElement('mark');
        mark.className = 'lumen-hit';
        mark.textContent = text.slice(range.start, range.end);
        frag.appendChild(mark);
        marks.push(mark);
        cursor = range.end;
      }}
      if (cursor < text.length) {{
        frag.appendChild(document.createTextNode(text.slice(cursor)));
      }}
      if (node.parentNode) node.parentNode.replaceChild(frag, node);
    }}
    return marks;
  }}

  const hits = applyHighlights(needles);
  let activeIndex = hits.length > 0 ? 0 : -1;

  function focusHit(idx, smooth) {{
    if (hits.length === 0) return;
    const wrapped = ((idx % hits.length) + hits.length) % hits.length;
    if (activeIndex >= 0 && activeIndex < hits.length) {{
      hits[activeIndex].classList.remove('lumen-hit-active');
    }}
    activeIndex = wrapped;
    const target = hits[activeIndex];
    target.classList.add('lumen-hit-active');
    const panel = target.closest('.lumen-sheet-panel');
    if (panel) {{
      const sheetIdx = Number(panel.getAttribute('data-sheet-idx'));
      if (Number.isFinite(sheetIdx) && sheetIdx !== activeSheetIndex) selectSheet(sheetIdx);
    }}
    if (typeof target.scrollIntoView === 'function') {{
      target.scrollIntoView({{ block: 'center', inline: 'nearest', behavior: smooth ? 'smooth' : 'instant' }});
    }}
    if (window.__lumenPreview) {{
      window.__lumenPreview.activeIndex = activeIndex;
      window.__lumenPreview.activeSheet = currentSheetName();
      window.__lumenPreview.activeSheetIndex = activeSheetIndex;
    }}
  }}

  function scrollToHash(rawHash) {{
    const clean = String(rawHash || '').replace(/^#/, '');
    if (!clean) return false;
    const target = document.getElementById(clean);
    if (target && typeof target.scrollIntoView === 'function') {{
      target.scrollIntoView({{ block: 'start', inline: 'nearest', behavior: 'smooth' }});
      return true;
    }}
    return false;
  }}

  window.__lumenPreview = {{
    matchCount: hits.length,
    activeIndex: activeIndex,
    activeSheet: currentSheetName(),
    activeSheetIndex: activeSheetIndex,
    jump: function(delta) {{
      if (hits.length === 0) return -1;
      focusHit(activeIndex + Number(delta || 0), true);
      return activeIndex;
    }},
    selectSheet: selectSheet,
    scrollToHash: scrollToHash
  }};

  if (hits.length > 0) focusHit(0, false);

  const UI_ORIGIN = 'https://lumen-ui.invalid';
  window.__lumenPreviewKeyBridge = true;
  window.addEventListener('keydown', (e) => {{
    const tag = e.target && e.target.tagName ? e.target.tagName.toUpperCase() : '';
    const inEditable = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (e.target && e.target.isContentEditable);
    if (inEditable || e.ctrlKey || e.altKey || e.metaKey) return;
    const isEsc = e.key === 'Escape';
    const isSpace = e.code === 'Space' || e.key === ' ';
    const isArrow = e.key === 'ArrowUp' || e.key === 'ArrowDown';
    if (!isEsc && !isSpace && !isArrow) return;
    if (isEsc || isSpace) {{
      e.preventDefault();
    }}
    const scroller = document.scrollingElement || document.documentElement;
    const scrollable = scroller ? scroller.scrollHeight > window.innerHeight + 2 : false;
    const atTop = scroller ? scroller.scrollTop <= 1 : true;
    const atBottom = scroller ? scroller.scrollTop + window.innerHeight >= scroller.scrollHeight - 2 : true;
    try {{
      window.parent.postMessage(
        {{
          type: 'lumen-preview-key',
          key: e.key,
          code: e.code,
          shiftKey: Boolean(e.shiftKey),
          scrollable: scrollable,
          atTop: atTop,
          atBottom: atBottom
        }},
        UI_ORIGIN
      );
    }} catch (_) {{}}
  }});
}})();
{pdf_script}
</script>
</body>
</html>"#
    );

    let key = format!("doc/{token}");
    registry.insert(
        key,
        "text/html; charset=utf-8".to_string(),
        html.into_bytes(),
    );
    let url = format!("{PREVIEW_ORIGIN}/doc/{token}");

    PreviewOutcome::Ready(PreviewPayload {
        path: path_str.to_string(),
        title: title.to_string(),
        format: format.to_string(),
        token,
        url,
        csp_nonce: nonce,
        viewport_height,
        match_count,
        sheet_names,
        active_sheet,
        total_pages,
        current_page,
    })
}

pub(super) fn continuous_pdf_script() -> &'static str {
    r#"(function() {
  const stream = document.getElementById('lumen-pdf-stream');
  if (!stream) return;
  const UI_ORIGIN = 'https://lumen-ui.invalid';
  const totalPages = Math.max(1, Number(stream.getAttribute('data-total') || '1'));
  const initialPage = Math.max(1, Math.min(totalPages, Number(stream.getAttribute('data-initial-page') || '1')));
  const cards = Array.from(stream.querySelectorAll('.lumen-pdf-page-card'));
  if (cards.length === 0) return;

  let currentPage = initialPage;
  let zoom = 1.0;
  const MAX_CONCURRENT = 2;
  const pending = new Set();
  const inFlight = new Set();
  const loaded = new Set();

  function cardByPage(pageNum) {
    return cards[pageNum - 1] || null;
  }

  function bindImageHandlers(card, img, surface, pageNum) {
    if (img.dataset.bound === '1') return;
    img.dataset.bound = '1';
    img.addEventListener('load', () => {
      inFlight.delete(pageNum);
      loaded.add(pageNum);
      img.classList.remove('is-pending');
      if (surface) {
        surface.classList.remove('is-loading');
        if (img.naturalWidth > 0 && img.naturalHeight > 0) {
          surface.style.aspectRatio = img.naturalWidth + ' / ' + img.naturalHeight;
        }
      }
      drainQueue();
    });
    img.addEventListener('error', () => {
      inFlight.delete(pageNum);
      if (surface) surface.classList.remove('is-loading');
      drainQueue();
    });
  }

  cards.forEach((card, idx) => {
    const pageNum = idx + 1;
    const img = card.querySelector('.lumen-pdf-page-img');
    const surface = card.querySelector('.lumen-pdf-page-surface');
    if (!img) return;
    bindImageHandlers(card, img, surface, pageNum);
    if (img.getAttribute('src')) {
      if (img.complete && img.naturalWidth > 0) {
        loaded.add(pageNum);
        img.classList.remove('is-pending');
        if (surface) surface.classList.remove('is-loading');
      } else {
        inFlight.add(pageNum);
      }
    }
  });

  function startLoad(pageNum) {
    const card = cardByPage(pageNum);
    if (!card) return;
    const img = card.querySelector('.lumen-pdf-page-img');
    const surface = card.querySelector('.lumen-pdf-page-surface');
    if (!img) return;
    const src = img.getAttribute('data-src');
    if (!src) return;
    if (img.getAttribute('src') === src && loaded.has(pageNum)) return;
    inFlight.add(pageNum);
    if (surface && !loaded.has(pageNum)) {
      surface.classList.add('is-loading');
    }
    img.src = src;
  }

  function drainQueue() {
    while (inFlight.size < MAX_CONCURRENT && pending.size > 0) {
      let best = -1;
      let bestDist = Infinity;
      for (const p of pending) {
        const d = Math.abs(p - currentPage);
        if (d < bestDist) {
          bestDist = d;
          best = p;
        }
      }
      if (best < 1) break;
      pending.delete(best);
      startLoad(best);
    }
  }

  function enqueuePage(pageNum) {
    if (pageNum < 1 || pageNum > totalPages) return;
    if (loaded.has(pageNum) || inFlight.has(pageNum) || pending.has(pageNum)) return;
    pending.add(pageNum);
    drainQueue();
  }

  function pruneDistantPages(centerPage) {
    if (totalPages <= 24) return;
    for (const p of Array.from(loaded)) {
      if (Math.abs(p - centerPage) <= 18) continue;
      const card = cardByPage(p);
      if (!card) continue;
      const img = card.querySelector('.lumen-pdf-page-img');
      const surface = card.querySelector('.lumen-pdf-page-surface');
      if (!img) continue;
      img.removeAttribute('src');
      img.classList.add('is-pending');
      if (surface) surface.classList.add('is-loading');
      loaded.delete(p);
    }
  }

  function ensureWindowLoaded(centerPage) {
    for (let p = Math.max(1, centerPage - 1); p <= Math.min(totalPages, centerPage + 2); p++) {
      enqueuePage(p);
    }
    pruneDistantPages(centerPage);
  }

  function notifyParent() {
    try {
      window.parent.postMessage(
        {
          type: 'lumen-pdf-state',
          page: currentPage,
          total: totalPages,
          zoom: Math.round(zoom * 100)
        },
        UI_ORIGIN
      );
    } catch (_) {}
  }

  function detectCurrentPage() {
    const mid = window.innerHeight * 0.42;
    let bestPage = currentPage;
    let bestDist = Infinity;
    for (let i = 0; i < cards.length; i++) {
      const rect = cards[i].getBoundingClientRect();
      if (rect.top <= mid && rect.bottom >= mid) {
        bestPage = i + 1;
        break;
      }
      const dist = rect.top > mid ? rect.top - mid : mid - rect.bottom;
      if (dist < bestDist) {
        bestDist = dist;
        bestPage = i + 1;
      }
    }
    if (bestPage !== currentPage) {
      currentPage = bestPage;
      ensureWindowLoaded(currentPage);
      notifyParent();
    }
  }

  function scrollToPage(pageNum, smooth) {
    const clamped = Math.max(1, Math.min(totalPages, Number(pageNum) || 1));
    const card = cardByPage(clamped);
    if (!card) return;
    currentPage = clamped;
    ensureWindowLoaded(clamped);
    notifyParent();
    card.scrollIntoView({ block: 'start', inline: 'nearest', behavior: smooth ? 'smooth' : 'instant' });
  }

  function applyZoom(nextZoom) {
    const clamped = Math.max(0.6, Math.min(2.5, Math.round(nextZoom * 100) / 100));
    if (Math.abs(clamped - zoom) < 0.001) {
      notifyParent();
      return;
    }
    const maxBefore = Math.max(1, document.documentElement.scrollHeight - window.innerHeight);
    const ratio = maxBefore > 0 ? window.scrollY / maxBefore : 0;
    zoom = clamped;
    stream.style.setProperty('--pdf-zoom', zoom.toFixed(2));
    notifyParent();
    requestAnimationFrame(() => {
      const maxAfter = Math.max(0, document.documentElement.scrollHeight - window.innerHeight);
      if (maxAfter > 0 && ratio > 0) {
        window.scrollTo({ top: Math.round(maxAfter * ratio), behavior: 'instant' });
      }
      detectCurrentPage();
    });
  }

  if (typeof IntersectionObserver === 'function') {
    const observer = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (!entry.isIntersecting) return;
          const p = Number(entry.target.getAttribute('data-page') || '0');
          if (p >= 1) enqueuePage(p);
        });
      },
      { root: null, rootMargin: '1000px 0px', threshold: 0.01 }
    );
    cards.forEach((card) => observer.observe(card));
  }

  let scrollRaf = 0;
  window.addEventListener(
    'scroll',
    () => {
      if (scrollRaf) return;
      scrollRaf = requestAnimationFrame(() => {
        scrollRaf = 0;
        detectCurrentPage();
        ensureWindowLoaded(currentPage);
      });
    },
    { passive: true }
  );

  window.addEventListener(
    'wheel',
    (e) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      applyZoom(zoom + (e.deltaY < 0 ? 0.15 : -0.15));
    },
    { passive: false }
  );

  window.addEventListener('keydown', (e) => {
    const tag = e.target && e.target.tagName ? e.target.tagName.toUpperCase() : '';
    const inEditable = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
    if (!window.__lumenPreviewKeyBridge && !inEditable && (e.key === 'Escape' || e.code === 'Space' || e.key === ' ')) {
      e.preventDefault();
      try {
        window.parent.postMessage(
          { type: 'lumen-preview-key', key: e.key, code: e.code },
          UI_ORIGIN
        );
      } catch (_) {}
      return;
    }
    if ((e.ctrlKey || e.metaKey) && !inEditable) {
      if (e.key === '=' || e.key === '+') {
        e.preventDefault();
        applyZoom(zoom + 0.15);
        return;
      }
      if (e.key === '-') {
        e.preventDefault();
        applyZoom(zoom - 0.15);
        return;
      }
      if (e.key === '0') {
        e.preventDefault();
        applyZoom(1.0);
        return;
      }
    }
    if (!inEditable && totalPages > 1) {
      if (e.key === 'PageUp' || e.key === 'ArrowLeft') {
        e.preventDefault();
        scrollToPage(Math.max(1, currentPage - 1), true);
      } else if (e.key === 'PageDown' || e.key === 'ArrowRight') {
        e.preventDefault();
        scrollToPage(Math.min(totalPages, currentPage + 1), true);
      }
    }
  });

  window.addEventListener('message', (event) => {
    if (event.source !== window.parent || event.origin !== UI_ORIGIN) return;
    const msg = event.data;
    if (!msg || typeof msg !== 'object') return;
    if (msg.type === 'lumen-pdf-scroll-to') {
      scrollToPage(msg.page, true);
    } else if (msg.type === 'lumen-pdf-zoom') {
      if (msg.action === 'in') applyZoom(zoom + 0.15);
      else if (msg.action === 'out') applyZoom(zoom - 0.15);
      else if (msg.action === 'reset') applyZoom(1.0);
    }
  });

  if (initialPage > 1) {
    const initialCard = cardByPage(initialPage);
    if (initialCard && typeof initialCard.scrollIntoView === 'function') {
      initialCard.scrollIntoView({ block: 'start', inline: 'nearest', behavior: 'instant' });
    }
  }
  ensureWindowLoaded(currentPage);
  notifyParent();
})();"#
}

pub(super) fn base_document_css() -> &'static str {
    r#":root {
  color-scheme: light dark;
  --bg: #ffffff;
  --surface: #ffffff;
  --surface-subtle: #f6f7f9;
  --surface-code: #f4f5f7;
  --text: #1d1d1f;
  --text-secondary: #5c6370;
  --border: rgba(0, 0, 0, 0.11);
  --border-soft: rgba(0, 0, 0, 0.06);
  --accent: #0a66e0;
  --badge-bg: rgba(15, 23, 42, 0.07);
  --badge-border: rgba(15, 23, 42, 0.14);
  --badge-text: #334155;
  --hit-bg: rgba(255, 208, 56, 0.45);
  --hit-text: #1d1d1f;
  --hit-active-bg: #fbbf24;
  --hit-active-text: #111827;
  --hit-active-ring: #d97706;
  --table-cell: #ffffff;
  --table-stripe: #f8f9fb;
  --table-head: #f2f4f7;
  --paper-stage: #f2f3f5;
  --pdf-stage: #e5e1d9;
  --shadow-paper: 0 1px 4px rgba(0, 0, 0, 0.08), 0 6px 20px rgba(0, 0, 0, 0.05);
  --tok-kw: #8250df;
  --tok-str: #0a3069;
  --tok-cmt: #6e7781;
  --tok-num: #0550ae;
}
@media (prefers-color-scheme: dark) {
  :root {
    --bg: #1c1e22;
    --surface: #25282e;
    --surface-subtle: #262930;
    --surface-code: #15171b;
    --text: #eceef2;
    --text-secondary: #9aa2b1;
    --border: rgba(255, 255, 255, 0.14);
    --border-soft: rgba(255, 255, 255, 0.09);
    --accent: #58a6ff;
    --badge-bg: rgba(255, 255, 255, 0.09);
    --badge-border: rgba(255, 255, 255, 0.16);
    --badge-text: #d6dce6;
    --hit-bg: rgba(251, 191, 36, 0.32);
    --hit-text: #fef3c7;
    --hit-active-bg: #f59e0b;
    --hit-active-text: #111827;
    --hit-active-ring: #fde68a;
    --table-cell: #1c1e22;
    --table-stripe: #22252b;
    --table-head: #282b32;
    --paper-stage: #17181c;
    --pdf-stage: #171614;
    --shadow-paper: 0 2px 10px rgba(0, 0, 0, 0.42);
    --tok-kw: #d2a8ff;
    --tok-str: #a5d6ff;
    --tok-cmt: #8b949e;
    --tok-num: #79c0ff;
  }
}
* { box-sizing: border-box; }
html, body {
  margin: 0;
  padding: 0;
  background: var(--bg);
  color: var(--text);
  font-family: "Segoe UI", "Microsoft YaHei UI", -apple-system, BlinkMacSystemFont, "PingFang SC", sans-serif;
  font-size: 13.5px;
  line-height: 1.65;
  overflow-wrap: break-word;
}
.lumen-doc-body { width: 100%; }
.lumen-markdown, .lumen-html-doc {
  max-width: 820px;
  margin: 0 auto;
  padding: 16px 20px 48px;
}
.lumen-markdown > :first-child { margin-top: 0; }
.lumen-markdown h1, .lumen-markdown h2, .lumen-markdown h3, .lumen-markdown h4 {
  margin: 1.2em 0 0.5em;
  font-weight: 650;
  line-height: 1.3;
}
.lumen-markdown h1 { font-size: 1.55em; padding-bottom: 0.28em; border-bottom: 1px solid var(--border-soft); }
.lumen-markdown h2 { font-size: 1.28em; padding-bottom: 0.22em; border-bottom: 1px solid var(--border-soft); }
.lumen-markdown h3 { font-size: 1.1em; }
.lumen-markdown p { margin: 0.7em 0; }
.lumen-link { color: var(--accent); text-decoration: underline dotted; cursor: default; }
.lumen-markdown a { color: var(--accent); text-decoration: none; }
.lumen-markdown hr { border: 0; border-top: 1px solid var(--border); margin: 1.3em 0; }
.lumen-markdown img, .lumen-html-doc img { max-width: 100%; height: auto; border-radius: 8px; }
.lumen-markdown ul, .lumen-markdown ol { margin: 0.6em 0; padding-left: 1.5em; }
.lumen-markdown li { margin: 0.25em 0; }
.lumen-markdown blockquote {
  margin: 0.9em 0;
  padding: 0.5em 0.9em;
  border-left: 3px solid var(--accent);
  background: var(--surface-subtle);
  border-radius: 0 6px 6px 0;
  color: var(--text-secondary);
}
.lumen-markdown code {
  font-family: "Cascadia Mono", Consolas, "SF Mono", Menlo, monospace;
  font-size: 0.89em;
  padding: 0.14em 0.36em;
  border-radius: 5px;
  background: var(--surface-code);
  border: 1px solid var(--border-soft);
}
.lumen-markdown pre {
  margin: 0.85em 0;
  padding: 11px 13px;
  border-radius: 8px;
  background: var(--surface-code);
  border: 1px solid var(--border-soft);
  overflow-x: auto;
  line-height: 1.5;
}
.lumen-markdown pre code { padding: 0; border: 0; background: transparent; font-size: 12px; display: block; }
.lumen-table-wrap { width: 100%; overflow-x: auto; margin: 0.9em 0; border: 1px solid var(--border); border-radius: 8px; }
.lumen-markdown table, .lumen-paper-sheet table { width: 100%; border-collapse: collapse; font-size: 12.5px; }
.lumen-markdown th, .lumen-markdown td, .lumen-paper-sheet th, .lumen-paper-sheet td {
  padding: 6px 10px;
  border-bottom: 1px solid var(--border-soft);
  border-right: 1px solid var(--border-soft);
  vertical-align: top;
}
.lumen-markdown th { background: var(--table-head); font-weight: 600; text-align: left; }
.lumen-align-left { text-align: left; }
.lumen-align-center { text-align: center; }
.lumen-align-right { text-align: right; }
.lumen-task {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 14px;
  height: 14px;
  margin-right: 6px;
  border-radius: 3.5px;
  border: 1px solid var(--border);
  font-size: 10px;
}
.lumen-task-done { background: var(--accent); border-color: var(--accent); color: #ffffff; }
.lumen-remote-badge, .lumen-img-fallback {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  margin: 2px 3px;
  border-radius: 999px;
  background: var(--badge-bg);
  border: 1px solid var(--badge-border);
  color: var(--badge-text);
  font-size: 11px;
  font-weight: 500;
}
.lumen-mode-word { background: var(--paper-stage); }
.lumen-paper-stage { padding: 14px 16px 48px; }
.lumen-paper-sheet {
  max-width: 780px;
  margin: 0 auto;
  padding: 22px 26px;
  background: var(--surface);
  color: var(--text);
  border-radius: 8px;
  box-shadow: var(--shadow-paper);
  line-height: 1.6;
}
.lumen-docx-img { max-width: 100%; height: auto; border-radius: 4px; }
.lumen-pdf-header { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-bottom: 10px; }
.lumen-pdf-badges { display: inline-flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.lumen-pdf-page-badge {
  display: inline-flex;
  align-items: center;
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--surface-subtle);
  border: 1px solid var(--border);
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
}
.lumen-pdf-title { margin: 0 0 12px; font-size: 15.5px; font-weight: 650; }
.lumen-pdf-page-frame {
  display: flex;
  justify-content: center;
  padding: 8px;
  margin-bottom: 14px;
  border-radius: 8px;
  background: var(--paper-stage);
  border: 1px solid var(--border-soft);
}
.lumen-pdf-page-img { max-height: 76vh; border-radius: 4px; }
body.lumen-mode-pdf {
  background: var(--pdf-stage);
  margin: 0;
  padding: 0;
  overflow: auto;
}
.lumen-pdf-stream {
  width: 100%;
  min-width: max-content;
  min-height: 100vh;
  box-sizing: border-box;
  padding: 16px 16px 32px;
  display: flex;
  flex-direction: column;
  align-items: stretch;
  gap: 14px;
}
.lumen-pdf-page-card {
  width: calc(min(100vw - 32px, 820px) * var(--pdf-zoom, 1));
  margin-left: auto;
  margin-right: auto;
  flex: 0 0 auto;
}
.lumen-pdf-page-surface {
  width: 100%;
  background: #ffffff;
  border-radius: 4px;
  overflow: hidden;
  box-shadow: 0 3px 14px rgba(0, 0, 0, 0.24);
  position: relative;
}
.lumen-pdf-page-surface.is-loading {
  background: linear-gradient(110deg, #f3f2ef 25%, #ffffff 42%, #f3f2ef 60%);
  background-size: 200% 100%;
}
.lumen-pdf-stream .lumen-pdf-page-img {
  display: block;
  width: 100%;
  height: 100%;
  max-height: none;
  border-radius: 0;
  object-fit: contain;
  transition: opacity 0.12s ease;
}
.lumen-pdf-stream .lumen-pdf-page-img.is-pending {
  opacity: 0;
}
.lumen-pdf-page-footer {
  margin-top: 5px;
  text-align: center;
  font-size: 11px;
  font-variant-numeric: tabular-nums;
  color: var(--text-secondary);
}
.lumen-pdf-excerpt-box {
  margin-top: 10px;
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--surface-subtle);
  border: 1px solid var(--border-soft);
}
.lumen-pdf-excerpt-box--canvas {
  width: calc(min(100vw - 32px, 820px) * var(--pdf-zoom, 1));
  margin: 0 auto 4px;
  background: var(--surface);
  border: 1px solid var(--border);
}
.lumen-pdf-excerpt-box > summary {
  cursor: pointer;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-secondary);
  user-select: none;
}
.lumen-pdf-excerpt-box[open] > summary { margin-bottom: 8px; }
.lumen-pdf-excerpt { white-space: pre-wrap; font-size: 13px; line-height: 1.65; }
.lumen-pdf-empty { color: var(--text-secondary); font-size: 13px; }
.lumen-rtf-body { white-space: pre-wrap; font-size: 13px; line-height: 1.68; word-break: break-word; }
.lumen-mode-spreadsheet { font-size: 12.5px; overflow: hidden; }
.lumen-sheet-shell { display: flex; flex-direction: column; height: 100vh; overflow: hidden; background: var(--bg); }
.lumen-sheet-tabs {
  flex: 0 0 auto;
  display: flex;
  gap: 4px;
  padding: 8px 12px;
  overflow-x: auto;
  background: var(--table-head);
  border-bottom: 1px solid var(--border);
}
.lumen-sheet-tab {
  appearance: none;
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-secondary);
  padding: 4px 11px;
  border-radius: 6px;
  font-size: 12px;
  font-weight: 500;
  white-space: nowrap;
  cursor: pointer;
}
.lumen-sheet-tab.is-active {
  background: var(--surface);
  color: var(--text);
  border-color: var(--border);
  font-weight: 600;
}
.lumen-sheet-panel { display: none; flex: 1 1 auto; min-height: 0; overflow: auto; background: var(--bg); padding-bottom: 44px; }
.lumen-sheet-panel.is-active { display: block; }
.lumen-sheet-empty { padding: 24px 16px; color: var(--text-secondary); }
.lumen-sheet-wrap { width: 100%; }
.lumen-grid-table { width: 100%; border-collapse: separate; border-spacing: 0; font-variant-numeric: tabular-nums; background: var(--table-cell); }
.lumen-grid-table th, .lumen-grid-table td {
  padding: 6px 10px;
  border-right: 1px solid var(--border-soft);
  border-bottom: 1px solid var(--border-soft);
  white-space: pre-wrap;
  word-break: break-word;
  max-width: 320px;
  vertical-align: top;
}
.lumen-grid-table thead th { position: sticky; top: 0; z-index: 10; background: var(--table-head); font-weight: 600; text-align: left; color: var(--text-secondary); border-bottom: 1px solid var(--border); }
.lumen-grid-table .lumen-row-num { width: 40px; min-width: 40px; text-align: right; color: var(--text-secondary); background: var(--table-head); user-select: none; }
.lumen-grid-table tbody td:not(.lumen-row-num) { background: var(--table-cell); color: var(--text); }
.lumen-grid-table tbody tr:nth-child(even) td:not(.lumen-row-num) { background: var(--table-stripe); }
.lumen-grid-table tr.lumen-first-row td:not(.lumen-row-num) { font-weight: 600; }
.lumen-grid-table td.lumen-num { text-align: right; }
.lumen-truncated-note { padding: 10px 14px; font-size: 11.5px; color: var(--text-secondary); }
.lumen-file-header {
  position: sticky;
  top: 0;
  z-index: 10;
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 7px 14px;
  background: var(--table-head);
  border-bottom: 1px solid var(--border-soft);
  font-size: 11.5px;
  color: var(--text-secondary);
}
.lumen-file-name { font-weight: 600; color: var(--text); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lumen-code-view {
  margin: 0;
  padding: 10px 0 48px;
  font-family: "Cascadia Mono", Consolas, "SF Mono", Menlo, monospace;
  font-size: 12px;
  line-height: 1.56;
  overflow-x: auto;
  counter-reset: line;
}
.lumen-code-line { display: block; padding: 0 14px 0 0; white-space: pre; }
.lumen-code-line::before {
  counter-increment: line;
  content: counter(line);
  display: inline-block;
  width: 44px;
  padding-right: 12px;
  margin-right: 10px;
  text-align: right;
  color: var(--text-secondary);
  opacity: 0.65;
  border-right: 1px solid var(--border-soft);
  user-select: none;
}
.lumen-plain-prose { padding: 14px 18px 48px; white-space: pre-wrap; word-break: break-word; font-size: 13px; line-height: 1.65; }
.lumen-image-stage {
  min-height: 100vh;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  padding: 16px;
  background: var(--bg);
}
.lumen-image-fit {
  max-width: 100%;
  max-height: calc(100vh - 54px);
  width: auto;
  height: auto;
  object-fit: contain;
  border-radius: 6px;
}
.lumen-image-meta { font-size: 11.5px; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
.lumen-tok-kw { color: var(--tok-kw); font-weight: 550; }
.lumen-tok-str { color: var(--tok-str); }
.lumen-tok-cmt { color: var(--tok-cmt); font-style: italic; }
.lumen-tok-num { color: var(--tok-num); }
.lumen-pptx-stage { padding: 14px 16px 48px; display: flex; flex-direction: column; gap: 14px; }
.lumen-pptx-slide { max-width: 780px; width: 100%; margin: 0 auto; border-radius: 8px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow-paper); overflow: hidden; }
.lumen-pptx-slide-head { padding: 7px 14px; font-size: 11.5px; font-weight: 600; color: var(--text-secondary); background: var(--table-head); border-bottom: 1px solid var(--border-soft); }
.lumen-pptx-slide-body { padding: 14px 18px; font-size: 13.5px; line-height: 1.6; }
.lumen-pptx-slide-body p { margin: 0 0 8px; }
.lumen-pptx-slide-body p:last-child { margin-bottom: 0; }
.lumen-pptx-empty { color: var(--text-secondary); font-style: italic; }
.lumen-link-stage { min-height: calc(100vh - 44px); display: flex; align-items: center; justify-content: center; padding: 20px; background: var(--paper-stage); }
.lumen-link-card { max-width: 620px; width: 100%; padding: 20px 22px; border-radius: 10px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow-paper); display: flex; flex-direction: column; gap: 10px; }
.lumen-link-badges { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; }
.lumen-link-title { margin: 0; font-size: 16px; font-weight: 650; color: var(--text); }
.lumen-link-url { padding: 9px 11px; border-radius: 7px; background: var(--surface-code); border: 1px solid var(--border-soft); font-family: "Cascadia Mono", Consolas, monospace; font-size: 12px; color: var(--accent); word-break: break-all; user-select: text; }
.lumen-link-note { font-size: 11.5px; color: var(--text-secondary); }
.lumen-folder-list { display: flex; flex-direction: column; padding: 6px 0 36px; }
.lumen-folder-row { display: flex; align-items: center; gap: 10px; padding: 7px 14px; border-bottom: 1px solid var(--border-soft); font-size: 13px; }
.lumen-folder-row.is-dir .lumen-folder-name { font-weight: 600; }
.lumen-folder-kind { flex: 0 0 auto; font-family: "Cascadia Mono", Consolas, monospace; font-size: 10px; font-weight: 600; padding: 1px 6px; border-radius: 4px; background: var(--badge-bg); border: 1px solid var(--badge-border); color: var(--badge-text); }
.lumen-folder-name { flex: 1 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.lumen-folder-meta { flex: 0 0 auto; font-size: 11.5px; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
.lumen-media-stage { min-height: 100vh; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 12px; padding: 18px; background: var(--paper-stage); }
.lumen-video-player { max-width: 100%; max-height: calc(100vh - 68px); border-radius: 8px; background: #000000; box-shadow: var(--shadow-paper); }
.lumen-audio-card { max-width: 540px; width: 100%; padding: 18px 20px; border-radius: 10px; background: var(--surface); border: 1px solid var(--border); box-shadow: var(--shadow-paper); display: flex; flex-direction: column; gap: 12px; }
.lumen-audio-title { font-size: 14px; font-weight: 600; color: var(--text); word-break: break-word; }
.lumen-audio-player { width: 100%; }
.lumen-media-meta { font-size: 11.5px; color: var(--text-secondary); font-variant-numeric: tabular-nums; }
mark.lumen-hit { background: var(--hit-bg); color: var(--hit-text); padding: 0.04em 0.14em; border-radius: 3px; }
mark.lumen-hit.lumen-hit-active { background: var(--hit-active-bg); color: var(--hit-active-text); box-shadow: 0 0 0 1.5px var(--hit-active-ring); }"#
}

// MARK: - Text, Query & Utility Helpers

pub(super) fn generate_random_hex(byte_count: usize) -> String {
    let mut buf = vec![0u8; byte_count];
    if !fill_os_random(&mut buf) {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        for chunk in buf.chunks_mut(8) {
            let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u64(seq);
            let bytes = hasher.finish().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
    let mut hex = String::with_capacity(byte_count * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

#[cfg(unix)]
fn fill_os_random(buf: &mut [u8]) -> bool {
    fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(buf))
        .is_ok()
}

#[cfg(windows)]
fn fill_os_random(buf: &mut [u8]) -> bool {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut core::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let Ok(len) = u32::try_from(buf.len()) else {
        return false;
    };
    unsafe {
        BCryptGenRandom(
            core::ptr::null_mut(),
            buf.as_mut_ptr(),
            len,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        ) == 0
    }
}

#[cfg(not(any(unix, windows)))]
fn fill_os_random(_buf: &mut [u8]) -> bool {
    false
}
