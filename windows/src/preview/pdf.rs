//! Lazy continuous PDF rendering and Win32 WinRT PDF / WIC image native helpers.

use super::cloud::{
    ResidentRead, is_zh_locale, l10n, localize_resident_reason, verify_resident_header_only,
};
#[cfg(windows)]
use super::cloud::{is_path_cloud_placeholder_or_disallowed, read_resident_bounded};
#[cfg(windows)]
use super::formats::parse_image_dimensions;
use super::formats::{extract_query_needles, format_byte_size, highlight_text_to_html};
use super::registry::{
    PreviewResourceRegistry, compute_image_viewport_height, generate_random_hex, wrap_and_register,
};
#[cfg(windows)]
use super::{
    MAX_ENCODED_IMAGE_BYTES, MAX_IMAGE_PREVIEW_SIDE, MAX_LARGE_PDF_STREAM_BYTES, MAX_PDF_BYTES,
    MAX_PDF_RENDER_DIM, MAX_RENDERED_PDF_PNG_BYTES,
};
use super::{PdfSourceBacking, PreviewOutcome};
use crate::webview::PREVIEW_ORIGIN;
use lumen_preview::escape_html;
use std::collections::HashSet;
use std::path::Path;

/// Rasterizes a single 1-based PDF page from a `PdfSourceBacking` off the registry mutex.
pub fn render_pdf_page_from_backing(source: &PdfSourceBacking, page: usize) -> Option<Vec<u8>> {
    if page == 0 {
        return None;
    }
    #[cfg(windows)]
    {
        let outcome = match source {
            PdfSourceBacking::Bytes(bytes) => win_native::render_pdf_page_png(bytes, page, None),
            PdfSourceBacking::ResidentFile(path) => {
                if is_path_cloud_placeholder_or_disallowed(path) {
                    PdfRenderOutcome::Unavailable
                } else {
                    win_native::render_pdf_file_page_png(path, page, None)
                }
            }
        };
        match outcome {
            PdfRenderOutcome::Rendered { png_bytes, .. } => Some(png_bytes),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (source, page);
        None
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum PdfRenderOutcome {
    Rendered {
        png_bytes: Vec<u8>,
        width: u32,
        height: u32,
        current_page: usize,
        total_pages: usize,
    },
    PasswordProtected,
    Unavailable,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
enum PdfInitOutcome {
    Ready {
        total_pages: usize,
        target_page: usize,
        page_sizes: Vec<(u32, u32)>,
        preloaded_pages: Vec<(usize, Vec<u8>)>,
    },
    PasswordProtected,
    TooLarge,
    Unavailable,
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn resolve_pdf_target_page(
    requested_page: usize,
    matched_page: Option<usize>,
    total_pages: usize,
) -> usize {
    if total_pages == 0 {
        return 0;
    }
    let raw = if requested_page > 0 {
        requested_page
    } else {
        matched_page.unwrap_or(1)
    };
    raw.clamp(1, total_pages)
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn compute_scaled_dimensions(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    if width == 0 || height == 0 || max_side == 0 {
        return (max_side.max(1), max_side.max(1));
    }
    if width <= max_side && height <= max_side {
        return (width, height);
    }
    if width >= height {
        let scaled_h =
            (u64::from(height) * u64::from(max_side) + u64::from(width) / 2) / u64::from(width);
        (max_side, scaled_h.clamp(1, u64::from(max_side)) as u32)
    } else {
        let scaled_w =
            (u64::from(width) * u64::from(max_side) + u64::from(height) / 2) / u64::from(height);
        (scaled_w.clamp(1, u64::from(max_side)) as u32, max_side)
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn compute_pdf_render_dimensions(width: f32, height: f32, max_side: u32) -> (u32, u32) {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 || max_side == 0 {
        return (850.min(max_side.max(1)), 1100.min(max_side.max(1)));
    }
    let wf = f64::from(width);
    let hf = f64::from(height);
    let long = wf.max(hf);
    let target_long = if long > f64::from(max_side) {
        f64::from(max_side)
    } else {
        (long * 1.5).min(f64::from(max_side))
    };
    let scale = target_long / long;
    let out_w = (wf * scale).round().clamp(1.0, f64::from(max_side)) as u32;
    let out_h = (hf * scale).round().clamp(1.0, f64::from(max_side)) as u32;
    (out_w, out_h)
}

pub(crate) fn build_continuous_pdf_markup(
    doc_token: &str,
    title: &str,
    page_sizes: &[(u32, u32)],
    target_page: usize,
    preloaded_page_nums: &[usize],
    excerpt_html: &str,
    is_zh: bool,
) -> (String, String, i32) {
    let total_pages = page_sizes.len();
    let clamped_target = target_page.clamp(1, total_pages.max(1));
    let preloaded_set: HashSet<usize> = preloaded_page_nums.iter().copied().collect();
    let (p1_w, p1_h) = page_sizes.first().copied().unwrap_or((850, 1100));
    let mut extra_css = format!(
        ".lumen-pdf-page-surface {{ aspect-ratio: {} / {}; }}\n",
        p1_w.max(1),
        p1_h.max(1)
    );

    let mut pages_html = String::with_capacity(total_pages.saturating_mul(220));
    for (idx, &(pw, ph)) in page_sizes.iter().enumerate() {
        let page_num = idx + 1;
        let w = pw.max(1);
        let h = ph.max(1);
        if (w, h) != (p1_w.max(1), p1_h.max(1)) {
            extra_css.push_str(&format!(
                ".lumen-pdf-page-card[data-page=\"{page_num}\"] .lumen-pdf-page-surface {{ aspect-ratio: {w} / {h}; }}\n"
            ));
        }
        let page_url = format!("{PREVIEW_ORIGIN}/pdf-page/{doc_token}/{page_num}");
        let escaped_url = escape_html(&page_url);
        let alt_text = escape_html(&format!("{title} - {page_num}"));
        let is_preloaded = preloaded_set.contains(&page_num);
        let surface_cls = if is_preloaded {
            "lumen-pdf-page-surface"
        } else {
            "lumen-pdf-page-surface is-loading"
        };
        let img_tag = if is_preloaded {
            format!(
                "<img class=\"lumen-pdf-page-img\" src=\"{escaped_url}\" data-src=\"{escaped_url}\" alt=\"{alt_text}\" decoding=\"async\">"
            )
        } else {
            format!(
                "<img class=\"lumen-pdf-page-img is-pending\" data-src=\"{escaped_url}\" alt=\"{alt_text}\" decoding=\"async\">"
            )
        };
        pages_html.push_str(&format!(
            "<section class=\"lumen-pdf-page-card\" data-page=\"{page_num}\">\
             <div class=\"{surface_cls}\">{img_tag}</div>\
             <div class=\"lumen-pdf-page-footer\">{page_num} / {total_pages}</div>\
             </section>"
        ));
    }

    let zh_attr = if is_zh { "1" } else { "0" };
    let body_html = format!(
        "<div id=\"lumen-pdf-stream\" class=\"lumen-pdf-stream\" data-total=\"{total_pages}\" data-initial-page=\"{clamped_target}\" data-zh=\"{zh_attr}\">\
         {excerpt_html}\
         {pages_html}\
         </div>"
    );

    let viewport_height = if total_pages <= 1 && p1_w > p1_h {
        compute_image_viewport_height(p1_w, p1_h).max(520)
    } else {
        680
    };

    (body_html, extra_css, viewport_height)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_pdf_preview(
    path: &Path,
    title: &str,
    path_str: &str,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    page: usize,
    locale: &str,
    engine: Option<&crate::engine::EngineHandle>,
) -> PreviewOutcome {
    registry.clear_active_pdf();
    let is_zh = is_zh_locale(locale);
    let (header, total_len) = match verify_resident_header_only(path, 32) {
        ResidentRead::Header { bytes, total_len } => (bytes, total_len),
        ResidentRead::Bytes(bytes) => {
            let len = bytes.len() as u64;
            (bytes, len)
        }
        ResidentRead::Placeholder { name, provider } => {
            return PreviewOutcome::Placeholder {
                name,
                path: path_str.to_string(),
                provider,
            };
        }
        ResidentRead::Unavailable(reason) => {
            return PreviewOutcome::Unavailable {
                path: path_str.to_string(),
                reason: localize_resident_reason(reason, is_zh),
            };
        }
    };

    let pdf_version = parse_pdf_version(&header);
    let excerpt = match engine {
        Some(eng) => eng.excerpt(path_str, query, None, 1800),
        None => lookup_pdf_excerpt(path_str, query),
    };
    let matched_page: Option<usize> = if page == 0 {
        engine.and_then(|eng| eng.pdf_matched_page(path_str, query))
    } else {
        None
    };

    #[cfg(windows)]
    let (init_outcome, source_backing): (PdfInitOutcome, Option<PdfSourceBacking>) = if total_len
        <= MAX_PDF_BYTES as u64
    {
        match read_resident_bounded(path, MAX_PDF_BYTES) {
            ResidentRead::Bytes(pdf_bytes) => {
                let arc_bytes = std::sync::Arc::new(pdf_bytes);
                let init = win_native::inspect_pdf_bytes_and_render_initial(
                    &arc_bytes,
                    page,
                    matched_page,
                );
                (init, Some(PdfSourceBacking::Bytes(arc_bytes)))
            }
            ResidentRead::Placeholder { name, provider } => {
                return PreviewOutcome::Placeholder {
                    name,
                    path: path_str.to_string(),
                    provider,
                };
            }
            ResidentRead::Header { .. } | ResidentRead::Unavailable(_) => {
                (PdfInitOutcome::Unavailable, None)
            }
        }
    } else if total_len <= MAX_LARGE_PDF_STREAM_BYTES as u64 {
        if is_path_cloud_placeholder_or_disallowed(path) {
            (PdfInitOutcome::Unavailable, None)
        } else {
            let init = win_native::inspect_pdf_file_and_render_initial(path, page, matched_page);
            (
                init,
                Some(PdfSourceBacking::ResidentFile(path.to_path_buf())),
            )
        }
    } else {
        (PdfInitOutcome::TooLarge, None)
    };

    #[cfg(not(windows))]
    let (init_outcome, source_backing): (PdfInitOutcome, Option<PdfSourceBacking>) = {
        let _ = (page, matched_page);
        (PdfInitOutcome::Unavailable, None)
    };

    let needles = extract_query_needles(query);
    let mut active_set = false;
    let mut match_count = 0usize;

    if let PdfInitOutcome::Ready {
        total_pages,
        target_page,
        page_sizes,
        preloaded_pages,
    } = init_outcome
    {
        let doc_token = format!("pdf-{}", generate_random_hex(12));
        let preloaded_nums: Vec<usize> = preloaded_pages.iter().map(|(p, _)| *p).collect();
        if let Some(backing) = source_backing {
            registry.set_active_pdf(doc_token.clone(), backing, total_pages, preloaded_pages);
        }
        let excerpt_html = if !needles.is_empty()
            && let Some(text) = excerpt.as_deref()
        {
            let highlighted =
                highlight_text_to_html(text, &needles, &mut match_count, &mut active_set);
            let summary_label = l10n(is_zh, "匹配摘要", "Matched Excerpt");
            format!(
                "<details class=\"lumen-pdf-excerpt-box lumen-pdf-excerpt-box--canvas\"><summary>{summary_label}</summary><div class=\"lumen-pdf-excerpt\">{highlighted}</div></details>"
            )
        } else {
            String::new()
        };
        let (body_html, extra_css, viewport_height) = build_continuous_pdf_markup(
            &doc_token,
            title,
            &page_sizes,
            target_page,
            &preloaded_nums,
            &excerpt_html,
            is_zh,
        );
        return wrap_and_register(
            path_str,
            title,
            "pdf",
            &body_html,
            "lumen-mode-pdf",
            &extra_css,
            query,
            Some(match_count),
            Vec::new(),
            0,
            total_pages,
            target_page,
            viewport_height,
            locale,
            registry,
        );
    }

    let (password_locked, too_large) = match init_outcome {
        PdfInitOutcome::PasswordProtected => (true, false),
        PdfInitOutcome::TooLarge => (false, true),
        PdfInitOutcome::Unavailable | PdfInitOutcome::Ready { .. } => (false, false),
    };

    let size_label = format_byte_size(total_len);
    let version_badge = pdf_version
        .as_deref()
        .map(|v| format!("PDF {v}"))
        .unwrap_or_else(|| "PDF".to_string());

    let excerpt_html = if let Some(text) = excerpt.as_deref() {
        let highlighted = highlight_text_to_html(text, &needles, &mut match_count, &mut active_set);
        format!("<div class=\"lumen-pdf-excerpt\">{highlighted}</div>")
    } else {
        let note = if password_locked {
            l10n(
                is_zh,
                "此 PDF 受密码保护，无法渲染页面内容。可按 Enter 使用系统默认 PDF 阅读器打开。",
                "This PDF is password-protected and cannot be rendered inline. Press Enter to open it in your default PDF viewer.",
            )
        } else if too_large {
            l10n(
                is_zh,
                "此 PDF 文件超过 512 MB 预览上限，无法渲染页面内容。可按 Enter 使用系统默认 PDF 阅读器打开。",
                "This PDF exceeds the 512 MB preview limit and cannot be rendered inline. Press Enter to open it in your default PDF viewer.",
            )
        } else {
            l10n(
                is_zh,
                "此 PDF 尚未提取正文摘要或不包含可索引文本层。可按 Enter 使用系统默认 PDF 阅读器查看完整页面。",
                "No indexed text excerpt is available for this PDF. Press Enter to open it in your default PDF viewer.",
            )
        };
        format!("<div class=\"lumen-pdf-empty\">{note}</div>")
    };

    let password_banner = if password_locked && excerpt.is_some() {
        let note = l10n(
            is_zh,
            "此 PDF 受密码保护，无法渲染页面图像，以下仅展示已索引文本摘要。",
            "This PDF is password-protected; page rendering is unavailable, showing indexed excerpt below.",
        );
        format!("<div class=\"lumen-pdf-empty\">{note}</div>")
    } else {
        String::new()
    };

    let body_html = format!(
        "<div class=\"lumen-paper-stage\"><div class=\"lumen-paper-sheet\">\
        <div class=\"lumen-pdf-header\"><div class=\"lumen-pdf-badges\"><span class=\"lumen-remote-badge\">{version_badge}</span></div>\
        <span class=\"lumen-file-meta\">{size_label}</span></div>\
        <h2 class=\"lumen-pdf-title\">{}</h2>\
        {password_banner}\
        {excerpt_html}\
        </div></div>",
        escape_html(title)
    );

    wrap_and_register(
        path_str,
        title,
        "pdf",
        &body_html,
        "lumen-mode-word",
        "",
        query,
        Some(match_count),
        Vec::new(),
        0,
        0,
        0,
        460,
        locale,
        registry,
    )
}

fn parse_pdf_version(header: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(header.get(..header.len().min(16))?).ok()?;
    let rest = text.strip_prefix("%PDF-")?;
    let ver: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    (!ver.is_empty()).then_some(ver)
}

fn lookup_pdf_excerpt(path_str: &str, query: Option<&str>) -> Option<String> {
    let db_path = crate::paths::database_path();
    if !db_path.is_file() {
        return None;
    }
    let session = lumen::SearchSession::open_with_names(&db_path, false).ok()?;
    session.excerpt(path_str, query, None, 1800).ok().flatten()
}

// MARK: - Native Windows PDF & WIC Image Rendering

#[cfg(windows)]
pub(super) mod win_native {
    use super::{
        MAX_ENCODED_IMAGE_BYTES, MAX_IMAGE_PREVIEW_SIDE, MAX_PDF_RENDER_DIM,
        MAX_RENDERED_PDF_PNG_BYTES, PdfInitOutcome, PdfRenderOutcome,
        compute_pdf_render_dimensions, compute_scaled_dimensions, parse_image_dimensions,
        resolve_pdf_target_page,
    };
    use std::path::Path;
    use std::ptr;
    use std::sync::Once;
    use windows::{
        Data::Pdf::{PdfDocument, PdfPageRenderOptions},
        Foundation::IClosable,
        Storage::Streams::{
            DataReader, DataWriter, IRandomAccessStream, InMemoryRandomAccessStream,
        },
        Win32::{
            Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK},
            Graphics::Imaging::{
                CLSID_WICImagingFactory, CLSID_WICPngEncoder, GUID_ContainerFormatBmp,
                GUID_ContainerFormatGif, GUID_ContainerFormatHeif, GUID_ContainerFormatIco,
                GUID_ContainerFormatJpeg, GUID_ContainerFormatPng, GUID_ContainerFormatWebp,
                GUID_WICPixelFormat8bppGray, GUID_WICPixelFormat16bppBGR555,
                GUID_WICPixelFormat16bppBGR565, GUID_WICPixelFormat16bppGray,
                GUID_WICPixelFormat24bppBGR, GUID_WICPixelFormat24bppRGB,
                GUID_WICPixelFormat32bppBGR, GUID_WICPixelFormat32bppBGR101010,
                GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppRGB,
                GUID_WICPixelFormatBlackWhite, IWICBitmapFrameEncode, IWICBitmapSource,
                IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
                WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
                WICDecodeMetadataCacheOnDemand,
            },
            System::Com::StructuredStorage::IPropertyBag2,
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoIncrementMTAUsage,
                CoInitializeEx, CoUninitialize, IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
            },
            System::WinRT::CreateRandomAccessStreamOnFile,
            UI::Shell::SHCreateMemStream,
        },
        core::{GUID, HRESULT, HSTRING, Interface},
    };

    const MAX_WIC_INPUT_PIXELS: u64 = 64_000_000;
    const ERROR_WRONG_PASSWORD_HR: HRESULT = HRESULT(0x8007_052Bu32 as i32);

    static MTA_INIT: Once = Once::new();

    enum ComGuard {
        OwnedMta,
        ExistingMta,
        ForeignSta,
    }

    impl ComGuard {
        fn init() -> Option<Self> {
            MTA_INIT.call_once(|| {
                let _ = unsafe { CoIncrementMTAUsage() };
            });
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr == S_OK {
                Some(Self::OwnedMta)
            } else if hr == S_FALSE {
                Some(Self::ExistingMta)
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self::ForeignSta)
            } else {
                None
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if matches!(self, Self::OwnedMta | Self::ExistingMta) {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn run_in_mta<T: Send>(work: impl FnOnce() -> T + Send) -> Option<T> {
        let com = ComGuard::init()?;
        if matches!(com, ComGuard::ForeignSta) {
            return std::thread::scope(|scope| {
                scope
                    .spawn(|| {
                        let _mta = ComGuard::init()?;
                        Some(work())
                    })
                    .join()
                    .ok()
                    .flatten()
            });
        }
        Some(work())
    }

    pub(in crate::preview) fn render_pdf_page_png(
        pdf_bytes: &[u8],
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        if pdf_bytes.is_empty() || u32::try_from(pdf_bytes.len()).is_err() {
            return PdfRenderOutcome::Unavailable;
        }
        run_in_mta(|| render_pdf_page_inner(pdf_bytes, requested_page, matched_page))
            .unwrap_or(PdfRenderOutcome::Unavailable)
    }

    pub(in crate::preview) fn render_pdf_file_page_png(
        path: &Path,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        let wide = HSTRING::from(path.as_os_str());
        run_in_mta(|| {
            let Ok(stream) =
                (unsafe { CreateRandomAccessStreamOnFile::<_, IRandomAccessStream>(&wide, 0) })
            else {
                return PdfRenderOutcome::Unavailable;
            };
            let outcome = render_pdf_from_stream(&stream, requested_page, matched_page);
            if let Ok(closable) = stream.cast::<IClosable>() {
                let _ = closable.Close();
            }
            outcome
        })
        .unwrap_or(PdfRenderOutcome::Unavailable)
    }

    pub(in crate::preview) fn inspect_pdf_bytes_and_render_initial(
        pdf_bytes: &[u8],
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfInitOutcome {
        if pdf_bytes.is_empty() || u32::try_from(pdf_bytes.len()).is_err() {
            return PdfInitOutcome::Unavailable;
        }
        run_in_mta(|| {
            let Some((in_stream, ras)) = open_mta_pdf_bytes_stream(pdf_bytes) else {
                return PdfInitOutcome::Unavailable;
            };
            let outcome = inspect_pdf_from_stream(&ras, requested_page, matched_page);
            let _ = in_stream.Close();
            outcome
        })
        .unwrap_or(PdfInitOutcome::Unavailable)
    }

    pub(in crate::preview) fn inspect_pdf_file_and_render_initial(
        path: &Path,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfInitOutcome {
        let wide = HSTRING::from(path.as_os_str());
        run_in_mta(|| {
            let Ok(stream) =
                (unsafe { CreateRandomAccessStreamOnFile::<_, IRandomAccessStream>(&wide, 0) })
            else {
                return PdfInitOutcome::Unavailable;
            };
            let outcome = inspect_pdf_from_stream(&stream, requested_page, matched_page);
            if let Ok(closable) = stream.cast::<IClosable>() {
                let _ = closable.Close();
            }
            outcome
        })
        .unwrap_or(PdfInitOutcome::Unavailable)
    }

    fn open_mta_pdf_bytes_stream(
        pdf_bytes: &[u8],
    ) -> Option<(InMemoryRandomAccessStream, IRandomAccessStream)> {
        let in_stream = InMemoryRandomAccessStream::new().ok()?;
        let Ok(writer) = DataWriter::CreateDataWriter(&in_stream) else {
            let _ = in_stream.Close();
            return None;
        };
        if writer.WriteBytes(pdf_bytes).is_err()
            || writer.StoreAsync().and_then(|op| op.join()).is_err()
        {
            let _ = writer.Close();
            let _ = in_stream.Close();
            return None;
        }
        let _ = writer.DetachStream();
        let _ = writer.Close();
        if in_stream.Seek(0).is_err() {
            let _ = in_stream.Close();
            return None;
        }
        let Ok(ras) = in_stream.cast::<IRandomAccessStream>() else {
            let _ = in_stream.Close();
            return None;
        };
        Some((in_stream, ras))
    }

    fn render_pdf_page_inner(
        pdf_bytes: &[u8],
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        let Some((in_stream, ras)) = open_mta_pdf_bytes_stream(pdf_bytes) else {
            return PdfRenderOutcome::Unavailable;
        };
        let outcome = render_pdf_from_stream(&ras, requested_page, matched_page);
        let _ = in_stream.Close();
        outcome
    }

    fn query_pdf_page_dims(doc: &PdfDocument, page_1based: usize) -> Option<(u32, u32)> {
        let page = doc.GetPage((page_1based - 1) as u32).ok()?;
        let size = page.Size().ok();
        let _ = page.Close();
        size.map(|sz| compute_pdf_render_dimensions(sz.Width, sz.Height, MAX_PDF_RENDER_DIM))
    }

    fn render_pdf_page_from_doc(
        doc: &PdfDocument,
        page_1based: usize,
    ) -> Option<(Vec<u8>, u32, u32)> {
        let page = doc.GetPage((page_1based - 1) as u32).ok()?;
        let Ok(size) = page.Size() else {
            let _ = page.Close();
            return None;
        };
        let (render_w, render_h) =
            compute_pdf_render_dimensions(size.Width, size.Height, MAX_PDF_RENDER_DIM);

        let Ok(options) = PdfPageRenderOptions::new() else {
            let _ = page.Close();
            return None;
        };
        let _ = options.SetDestinationWidth(render_w);
        let _ = options.SetDestinationHeight(render_h);
        let _ = options.SetBitmapEncoderId(CLSID_WICPngEncoder);
        let _ = options.SetIsIgnoringHighContrast(true);

        let Ok(out_stream) = InMemoryRandomAccessStream::new() else {
            let _ = page.Close();
            return None;
        };
        let (png_bytes, out_w, out_h) = if page
            .RenderWithOptionsToStreamAsync(&out_stream, &options)
            .and_then(|op| op.join())
            .is_ok()
        {
            let bytes = read_random_access_stream_bytes(&out_stream, MAX_RENDERED_PDF_PNG_BYTES);
            let _ = out_stream.Close();
            (bytes, render_w, render_h)
        } else {
            let _ = out_stream.Close();
            let Ok(fallback_stream) = InMemoryRandomAccessStream::new() else {
                let _ = page.Close();
                return None;
            };
            if page
                .RenderToStreamAsync(&fallback_stream)
                .and_then(|op| op.join())
                .is_err()
            {
                let _ = fallback_stream.Close();
                let _ = page.Close();
                return None;
            }
            let bytes =
                read_random_access_stream_bytes(&fallback_stream, MAX_RENDERED_PDF_PNG_BYTES);
            let _ = fallback_stream.Close();
            let (w, h) = bytes
                .as_deref()
                .and_then(parse_image_dimensions)
                .unwrap_or((render_w, render_h));
            (bytes, w, h)
        };
        let _ = page.Close();

        match png_bytes {
            Some(bytes) if !bytes.is_empty() => Some((bytes, out_w, out_h)),
            _ => None,
        }
    }

    fn render_pdf_from_stream(
        in_stream: &IRandomAccessStream,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfRenderOutcome {
        let doc = match PdfDocument::LoadFromStreamAsync(in_stream).and_then(|op| op.join()) {
            Ok(doc) => doc,
            Err(err) => {
                if err.code() == ERROR_WRONG_PASSWORD_HR {
                    return PdfRenderOutcome::PasswordProtected;
                }
                return PdfRenderOutcome::Unavailable;
            }
        };
        let total_pages = doc.PageCount().unwrap_or(0) as usize;
        if total_pages == 0 {
            let locked = doc.IsPasswordProtected().unwrap_or(false);
            return if locked {
                PdfRenderOutcome::PasswordProtected
            } else {
                PdfRenderOutcome::Unavailable
            };
        }

        let target_page = resolve_pdf_target_page(requested_page, matched_page, total_pages);
        match render_pdf_page_from_doc(&doc, target_page) {
            Some((png_bytes, out_w, out_h)) => PdfRenderOutcome::Rendered {
                png_bytes,
                width: out_w,
                height: out_h,
                current_page: target_page,
                total_pages,
            },
            None => PdfRenderOutcome::Unavailable,
        }
    }

    fn inspect_pdf_from_stream(
        in_stream: &IRandomAccessStream,
        requested_page: usize,
        matched_page: Option<usize>,
    ) -> PdfInitOutcome {
        let doc = match PdfDocument::LoadFromStreamAsync(in_stream).and_then(|op| op.join()) {
            Ok(doc) => doc,
            Err(err) => {
                if err.code() == ERROR_WRONG_PASSWORD_HR {
                    return PdfInitOutcome::PasswordProtected;
                }
                return PdfInitOutcome::Unavailable;
            }
        };
        let total_pages = doc.PageCount().unwrap_or(0) as usize;
        if total_pages == 0 {
            let locked = doc.IsPasswordProtected().unwrap_or(false);
            return if locked {
                PdfInitOutcome::PasswordProtected
            } else {
                PdfInitOutcome::Unavailable
            };
        }

        let target_page = resolve_pdf_target_page(requested_page, matched_page, total_pages);
        let p1_dims = query_pdf_page_dims(&doc, 1).unwrap_or((850, 1100));
        let mut page_sizes = vec![p1_dims; total_pages];
        for page_num in 2..=total_pages.min(200) {
            if let Some(dims) = query_pdf_page_dims(&doc, page_num) {
                page_sizes[page_num - 1] = dims;
            }
        }
        if target_page > 200 {
            for extra in [target_page.saturating_sub(1), target_page, target_page + 1] {
                if extra >= 1
                    && extra <= total_pages
                    && let Some(dims) = query_pdf_page_dims(&doc, extra)
                {
                    page_sizes[extra - 1] = dims;
                }
            }
        }

        let Some((target_png, target_w, target_h)) = render_pdf_page_from_doc(&doc, target_page)
        else {
            return PdfInitOutcome::Unavailable;
        };
        page_sizes[target_page - 1] = (target_w, target_h);
        let mut preloaded_pages = vec![(target_page, target_png)];

        let neighbor = if target_page < total_pages {
            Some(target_page + 1)
        } else if target_page > 1 {
            Some(target_page - 1)
        } else {
            None
        };
        if let Some(adj_page) = neighbor
            && let Some((adj_png, adj_w, adj_h)) = render_pdf_page_from_doc(&doc, adj_page)
        {
            page_sizes[adj_page - 1] = (adj_w, adj_h);
            preloaded_pages.push((adj_page, adj_png));
        }

        PdfInitOutcome::Ready {
            total_pages,
            target_page,
            page_sizes,
            preloaded_pages,
        }
    }

    fn read_random_access_stream_bytes(
        stream: &InMemoryRandomAccessStream,
        max_bytes: u64,
    ) -> Option<Vec<u8>> {
        let size = stream.Size().ok()?;
        if size == 0 || size > max_bytes {
            return None;
        }
        let total = usize::try_from(size).ok()?;
        let input = stream.GetInputStreamAt(0).ok()?;
        let reader = DataReader::CreateDataReader(&input).ok()?;
        let mut out = Vec::with_capacity(total);
        while out.len() < total {
            let remaining = u32::try_from(total - out.len()).ok()?;
            let loaded = reader.LoadAsync(remaining).and_then(|op| op.join()).ok()?;
            if loaded == 0 {
                break;
            }
            let mut chunk = vec![0u8; loaded as usize];
            if reader.ReadBytes(&mut chunk).is_err() {
                let _ = reader.DetachStream();
                let _ = reader.Close();
                return None;
            }
            out.extend_from_slice(&chunk);
        }
        let _ = reader.DetachStream();
        let _ = reader.Close();
        (out.len() == total).then_some(out)
    }

    fn expected_wic_container(mime: &str) -> Option<GUID> {
        match mime {
            "image/png" => Some(GUID_ContainerFormatPng),
            "image/jpeg" => Some(GUID_ContainerFormatJpeg),
            "image/gif" => Some(GUID_ContainerFormatGif),
            "image/webp" => Some(GUID_ContainerFormatWebp),
            "image/bmp" => Some(GUID_ContainerFormatBmp),
            "image/x-icon" => Some(GUID_ContainerFormatIco),
            "image/heic" | "image/heif" => Some(GUID_ContainerFormatHeif),
            _ => None,
        }
    }

    fn is_known_opaque_format(format: &GUID) -> bool {
        *format == GUID_WICPixelFormat24bppBGR
            || *format == GUID_WICPixelFormat24bppRGB
            || *format == GUID_WICPixelFormat32bppBGR
            || *format == GUID_WICPixelFormat32bppRGB
            || *format == GUID_WICPixelFormat32bppBGR101010
            || *format == GUID_WICPixelFormat16bppBGR555
            || *format == GUID_WICPixelFormat16bppBGR565
            || *format == GUID_WICPixelFormat8bppGray
            || *format == GUID_WICPixelFormat16bppGray
            || *format == GUID_WICPixelFormatBlackWhite
    }

    fn convert_source(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        format: &GUID,
    ) -> Option<IWICBitmapSource> {
        let converter = unsafe { factory.CreateFormatConverter() }.ok()?;
        unsafe {
            converter.Initialize(
                source,
                format,
                WICBitmapDitherTypeNone,
                None::<&IWICPalette>,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        }
        .ok()?;
        converter.cast().ok()
    }

    fn source_has_alpha(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        width: u32,
        height: u32,
    ) -> Option<(bool, Option<IWICBitmapSource>)> {
        let format = unsafe { source.GetPixelFormat() }.ok()?;
        if is_known_opaque_format(&format) {
            return Some((false, None));
        }
        let bgra = if format == GUID_WICPixelFormat32bppBGRA {
            source.clone()
        } else {
            convert_source(factory, source, &GUID_WICPixelFormat32bppBGRA)?
        };
        let stride = width.checked_mul(4)?;
        let len = usize::try_from(stride.checked_mul(height)?).ok()?;
        let mut pixels = vec![0u8; len];
        unsafe { bgra.CopyPixels(ptr::null(), stride, &mut pixels) }.ok()?;
        let has_alpha = pixels.as_chunks::<4>().0.iter().any(|px| px[3] != 255);
        Some((has_alpha, Some(bgra)))
    }

    fn set_jpeg_quality(bag: &IPropertyBag2, quality: f32) -> windows::core::Result<()> {
        const VT_R4: u16 = 4;
        const PROPBAG2_TYPE_DATA: u32 = 1;

        #[repr(C)]
        struct RawPropBag2 {
            dw_type: u32,
            vt: u16,
            cf_type: u16,
            dw_hint: u32,
            pstr_name: *mut u16,
            clsid: GUID,
        }

        #[repr(C)]
        union RawVariantData {
            flt_val: f32,
            _record: [*mut core::ffi::c_void; 2],
        }

        #[repr(C)]
        struct RawVariant {
            vt: u16,
            w_reserved1: u16,
            w_reserved2: u16,
            w_reserved3: u16,
            data: RawVariantData,
        }

        type WriteFn = unsafe extern "system" fn(
            this: *mut core::ffi::c_void,
            cproperties: u32,
            ppropbag: *const RawPropBag2,
            pvarvalue: *const RawVariant,
        ) -> HRESULT;

        let mut name: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
        let prop = RawPropBag2 {
            dw_type: PROPBAG2_TYPE_DATA,
            vt: VT_R4,
            cf_type: 0,
            dw_hint: 0,
            pstr_name: name.as_mut_ptr(),
            clsid: GUID::zeroed(),
        };
        let val = RawVariant {
            vt: VT_R4,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            data: RawVariantData { flt_val: quality },
        };
        let raw = bag.as_raw();
        let vtbl = unsafe { *raw.cast::<*const *const core::ffi::c_void>() };
        let write_fn: WriteFn =
            unsafe { std::mem::transmute::<*const core::ffi::c_void, WriteFn>(*vtbl.add(4)) };
        unsafe { write_fn(raw, 1, &prop, &val) }.ok()
    }

    fn read_istream_bytes(stream: &IStream, max_bytes: usize) -> Option<Vec<u8>> {
        let mut stat = STATSTG::default();
        unsafe { stream.Stat(&mut stat, STATFLAG_NONAME) }.ok()?;
        if stat.cbSize == 0 || stat.cbSize > max_bytes as u64 {
            return None;
        }
        let total = usize::try_from(stat.cbSize).ok()?;
        unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }.ok()?;
        let mut out = vec![0u8; total];
        let mut offset = 0usize;
        while offset < total {
            let chunk = u32::try_from(total - offset).unwrap_or(u32::MAX);
            let mut read = 0u32;
            let hr =
                unsafe { stream.Read(out[offset..].as_mut_ptr().cast(), chunk, Some(&mut read)) };
            if hr.is_err() || read == 0 {
                return None;
            }
            offset += read as usize;
        }
        Some(out)
    }

    fn encode_wic_source(
        factory: &IWICImagingFactory,
        source: &IWICBitmapSource,
        bgra_source: Option<&IWICBitmapSource>,
        width: u32,
        height: u32,
        as_jpeg: bool,
        jpeg_quality: f32,
    ) -> Option<Vec<u8>> {
        let out_container = if as_jpeg {
            GUID_ContainerFormatJpeg
        } else {
            GUID_ContainerFormatPng
        };
        let out_stream = unsafe { SHCreateMemStream(None) }?;
        let encoder = unsafe { factory.CreateEncoder(&out_container, ptr::null()) }.ok()?;
        unsafe { encoder.Initialize(&out_stream, WICBitmapEncoderNoCache) }.ok()?;

        let mut frame_encode: Option<IWICBitmapFrameEncode> = None;
        let mut props: Option<IPropertyBag2> = None;
        unsafe { encoder.CreateNewFrame(&mut frame_encode, &mut props) }.ok()?;
        let frame_encode = frame_encode?;
        if as_jpeg && let Some(bag) = props.as_ref() {
            set_jpeg_quality(bag, jpeg_quality).ok()?;
        }
        unsafe { frame_encode.Initialize(props.as_ref()) }.ok()?;
        unsafe { frame_encode.SetSize(width, height) }.ok()?;

        let mut target_fmt = if as_jpeg {
            GUID_WICPixelFormat24bppBGR
        } else {
            GUID_WICPixelFormat32bppBGRA
        };
        unsafe { frame_encode.SetPixelFormat(&mut target_fmt) }.ok()?;
        let encode_source = if !as_jpeg
            && target_fmt == GUID_WICPixelFormat32bppBGRA
            && let Some(bgra) = bgra_source
        {
            bgra.clone()
        } else if unsafe { source.GetPixelFormat() }.ok()? == target_fmt {
            source.clone()
        } else {
            convert_source(factory, source, &target_fmt)?
        };
        unsafe { frame_encode.WriteSource(&encode_source, ptr::null()) }.ok()?;
        unsafe { frame_encode.Commit() }.ok()?;
        unsafe { encoder.Commit() }.ok()?;
        read_istream_bytes(&out_stream, MAX_ENCODED_IMAGE_BYTES)
    }

    pub(in crate::preview) fn process_image_with_wic(
        bytes: &[u8],
        expected_mime: &'static str,
    ) -> Option<(u32, u32, &'static str, Vec<u8>)> {
        let expected_container = expected_wic_container(expected_mime)?;
        let _ = u32::try_from(bytes.len()).ok()?;
        run_in_mta(|| {
            let factory: IWICImagingFactory =
                unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                    .ok()?;
            let in_stream = unsafe { SHCreateMemStream(Some(bytes)) }?;
            let decoder = unsafe {
                factory.CreateDecoderFromStream(
                    &in_stream,
                    ptr::null(),
                    WICDecodeMetadataCacheOnDemand,
                )
            }
            .ok()?;
            let container = unsafe { decoder.GetContainerFormat() }.ok()?;
            if container != expected_container {
                return None;
            }
            if unsafe { decoder.GetFrameCount() }.ok()? == 0 {
                return None;
            }
            let frame = unsafe { decoder.GetFrame(0) }.ok()?;
            let (mut orig_w, mut orig_h) = (0u32, 0u32);
            unsafe { frame.GetSize(&mut orig_w, &mut orig_h) }.ok()?;
            if orig_w == 0
                || orig_h == 0
                || u64::from(orig_w).checked_mul(u64::from(orig_h))? > MAX_WIC_INPUT_PIXELS
            {
                return None;
            }

            if orig_w <= MAX_IMAGE_PREVIEW_SIDE
                && orig_h <= MAX_IMAGE_PREVIEW_SIDE
                && bytes.len() <= MAX_ENCODED_IMAGE_BYTES
                && matches!(
                    expected_mime,
                    "image/png" | "image/jpeg" | "image/gif" | "image/webp"
                )
            {
                return Some((orig_w, orig_h, expected_mime, bytes.to_vec()));
            }

            let (out_w, out_h, source): (u32, u32, IWICBitmapSource) =
                if orig_w > MAX_IMAGE_PREVIEW_SIDE || orig_h > MAX_IMAGE_PREVIEW_SIDE {
                    let (sw, sh) =
                        compute_scaled_dimensions(orig_w, orig_h, MAX_IMAGE_PREVIEW_SIDE);
                    let scaler = unsafe { factory.CreateBitmapScaler() }.ok()?;
                    unsafe { scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant) }
                        .ok()?;
                    (sw, sh, scaler.cast().ok()?)
                } else {
                    (orig_w, orig_h, frame.cast().ok()?)
                };

            let (has_alpha, bgra_source) = source_has_alpha(&factory, &source, out_w, out_h)?;
            if !has_alpha
                && let Some(jpeg) = encode_wic_source(
                    &factory, &source, None, out_w, out_h, true, 0.86,
                )
                .or_else(|| encode_wic_source(&factory, &source, None, out_w, out_h, true, 0.70))
            {
                return Some((orig_w, orig_h, "image/jpeg", jpeg));
            }

            if let Some(png) = encode_wic_source(
                &factory,
                &source,
                bgra_source.as_ref(),
                out_w,
                out_h,
                false,
                1.0,
            ) {
                return Some((orig_w, orig_h, "image/png", png));
            }
            if let Some(jpeg) = encode_wic_source(&factory, &source, None, out_w, out_h, true, 0.78)
            {
                return Some((orig_w, orig_h, "image/jpeg", jpeg));
            }
            None
        })
        .flatten()
    }
}
