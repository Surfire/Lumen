use super::cloud::render_preview_with_synthetic_attrs;
use super::formats::{render_word_xml_to_html_cancellable, sniff_raster_image_mime};
#[cfg(windows)]
use super::pdf::{PdfRenderOutcome, win_native};
use super::pdf::{
    build_continuous_pdf_markup, compute_pdf_render_dimensions, compute_scaled_dimensions,
    resolve_pdf_target_page,
};
use super::registry::{PreviewResourceRegistry, continuous_pdf_script, wrap_and_register};
use super::*;
use lumen_win_foundation::shared::{PREVIEW_ORIGIN, UI_ORIGIN};
use std::fs;
use std::io::Cursor;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!(
            "lumen-win-preview-test-{label}-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn doc_html<'a>(registry: &'a PreviewResourceRegistry, payload: &PreviewPayload) -> &'a str {
    let key = format!("doc/{}", payload.token);
    let (mime, bytes) = registry.get(&key).expect("registered doc HTML");
    assert!(mime.starts_with("text/html"));
    std::str::from_utf8(bytes).expect("valid UTF-8 preview HTML")
}

#[test]
fn allowed_webview_url_enforces_exact_virtual_origins() {
    assert!(is_allowed_webview_url(UI_ORIGIN));
    assert!(is_allowed_webview_url(&format!("{UI_ORIGIN}/index.html")));
    assert!(is_allowed_webview_url(&format!(
        "{PREVIEW_ORIGIN}/doc/tok?sheet=0"
    )));

    assert!(!is_allowed_webview_url("https://lumen-ui.invalid.evil.com"));
    assert!(!is_allowed_webview_url("https://example.com"));
    assert!(!is_allowed_webview_url("file:///C:/Windows/win.ini"));
    assert!(!is_allowed_webview_url("javascript:alert(1)"));
}

#[test]
fn placeholder_attrs_and_synthetic_onedrive_refuse_reads() {
    assert!(!is_windows_placeholder_attrs(0));
    assert!(!is_windows_placeholder_attrs(0x20)); // ARCHIVE
    assert!(!is_windows_placeholder_attrs(FILE_ATTRIBUTE_REPARSE_POINT));
    assert!(is_windows_placeholder_attrs(FILE_ATTRIBUTE_OFFLINE));
    assert!(is_windows_placeholder_attrs(FILE_ATTRIBUTE_RECALL_ON_OPEN));
    assert!(is_windows_placeholder_attrs(
        FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
    ));

    let temp = TempDirGuard::new("onedrive-placeholder");
    let onedrive_dir = temp.0.join("OneDrive - Contoso");
    fs::create_dir_all(&onedrive_dir).unwrap();
    let file = onedrive_dir.join("Roadmap.docx");
    fs::write(&file, b"sentinel").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    }

    let mut reg = PreviewResourceRegistry::new();
    let outcome = render_preview_with_synthetic_attrs(
        &file,
        FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        Some(IO_REPARSE_TAG_CLOUD),
        None,
        &mut reg,
        0,
    );
    assert_eq!(
        outcome,
        PreviewOutcome::Placeholder {
            name: "Roadmap.docx".to_string(),
            path: file.display().to_string(),
            provider: "OneDrive".to_string(),
        }
    );

    let junction = classify_preview_eligibility(
        &file,
        FILE_ATTRIBUTE_REPARSE_POINT,
        Some(0xA000_0003),
        false,
        false,
    );
    assert!(matches!(junction, PreviewEligibility::Rejected(_)));

    let hydrated = classify_preview_eligibility(
        &file,
        FILE_ATTRIBUTE_REPARSE_POINT | 0x20,
        Some(0x9000_701A),
        false,
        false,
    );
    assert_eq!(hydrated, PreviewEligibility::Resident);

    let placeholder_html = render_placeholder_html(
        "Roadmap.docx",
        r"C:\Users\alice\OneDrive\Roadmap.docx",
        "OneDrive",
        "deadbeef",
    );
    assert!(placeholder_html.contains("default-src 'none'"));
    assert!(placeholder_html.contains("style-src 'nonce-deadbeef'"));
    assert!(placeholder_html.contains("OneDrive"));
    assert!(placeholder_html.contains("零下载"));
}

#[test]
fn html_sanitizer_strips_xss_remote_fetches_and_rewrites_resident_images() {
    let temp = TempDirGuard::new("html-xss");
    let png_bytes: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, //
        0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', //
        0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x10, //
        0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0xF3, 0xFF, 0x61,
    ];
    fs::write(temp.0.join("logo.png"), png_bytes).unwrap();
    let html_file = temp.0.join("report.html");
    fs::write(
        &html_file,
        r#"<!doctype html>
            <html>
              <head>
                <meta http-equiv="refresh" content="0;url=https://evil.invalid">
                <base href="https://evil.invalid/">
                <script>alert("xss1")</script>
                <style>body { background: url(https://evil.invalid/track.png); }</style>
              </head>
              <body onload="alert(2)">
                <h1 onclick="alert(3)">Quarterly Report</h1>
                <iframe src="https://evil.invalid/frame"></iframe>
                <object data="https://evil.invalid/obj"></object>
                <embed src="https://evil.invalid/emb">
                <form action="https://evil.invalid/steal"><input value="secret"></form>
                <a href="javascript:alert(4)">Bad JS</a>
                <a href="&#106;&#97;&#118;&#97;script:alert(5)">Encoded JS</a>
                <a href="https://docs.example.com">External Docs</a>
                <img src="https://tracker.example.com/pixel.gif" alt="Tracker">
                <img src="data:text/html,<script>alert(6)</script>" alt="BadData">
                <img src="logo.png" alt="LocalLogo" onerror="alert(7)">
                <img src="../../outside.png" alt="Traversal">
              </body>
            </html>"#,
    )
    .unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) = render_preview(&html_file, Some("Quarterly"), &mut reg, 0)
    else {
        panic!("expected ready html preview");
    };
    assert_eq!(
        payload.url,
        format!("{PREVIEW_ORIGIN}/doc/{}", payload.token)
    );
    assert_eq!(payload.match_count, 1);

    let html = doc_html(&reg, &payload);
    let expected_csp = format!(
        "default-src 'none'; img-src {PREVIEW_ORIGIN} data:; style-src 'nonce-{}'; script-src 'nonce-{}'; font-src 'none'; connect-src 'none'; base-uri 'none'; form-action 'none';",
        payload.csp_nonce, payload.csp_nonce
    );
    assert!(html.contains(&expected_csp), "missing strict CSP: {html}");
    assert!(!html.contains("alert(\"xss1\")"));
    assert!(!html.contains("onload="));
    assert!(!html.contains("onclick="));
    assert!(!html.contains("onerror="));
    assert!(!html.contains("javascript:"));
    assert!(!html.contains("<iframe"));
    assert!(!html.contains("<object"));
    assert!(!html.contains("<embed"));
    assert!(!html.contains("<form"));
    assert!(!html.contains("<base"));
    assert!(!html.contains("http-equiv=\"refresh\""));
    assert!(!html.contains("src=\"https://tracker.example.com"));
    assert!(!html.contains("href=\"https://docs.example.com"));
    assert!(html.contains("class=\"lumen-remote-badge\">Tracker</span>"));
    assert!(html.contains(&format!("{PREVIEW_ORIGIN}/res/")));
}

#[test]
fn markdown_renders_features_inert_links_and_local_images() {
    let temp = TempDirGuard::new("markdown");
    let png_bytes: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, //
        0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', //
        0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x08, //
        0x08, 0x06, 0x00, 0x00, 0x00, 0xC4, 0x0F, 0xBE, 0x8B,
    ];
    fs::create_dir_all(temp.0.join("assets")).unwrap();
    fs::write(temp.0.join("assets/chart.png"), png_bytes).unwrap();
    let md_path = temp.0.join("notes.md");
    fs::write(
            &md_path,
            "# Architecture\n\n> Local first\n\n- [x] Offline\n- [ ] Cloud\n\n| Col | Val |\n|:---|---:|\n| Foo | 42 |\n\n```rust\nfn hi() {}\n```\n\nSee [Site](https://example.com) and ![Chart](assets/chart.png) and ![Remote](https://evil.com/x.png)\n",
        )
        .unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) =
        render_preview(&md_path, Some("Architecture"), &mut reg, 0)
    else {
        panic!("expected ready markdown preview");
    };
    let html = doc_html(&reg, &payload);
    assert!(html.contains("<h1 id=\"architecture\">Architecture</h1>"));
    assert!(html.contains("<blockquote><p>Local first</p>"));
    assert!(html.contains("lumen-task-done"));
    assert!(html.contains("lumen-align-right"));
    assert!(html.contains("<code class=\"language-rust\">fn hi() {}</code>"));
    assert!(html.contains("class=\"lumen-link\" data-lumen-url=\"https://example.com\""));
    assert!(!html.contains("href=\"https://example.com\""));
    assert!(html.contains(&format!("<img src=\"{PREVIEW_ORIGIN}/res/")));
    assert!(html.contains("class=\"lumen-remote-badge\">Remote</span>"));
    assert_eq!(payload.match_count, 1);
}

#[test]
fn docx_renderer_extracts_headings_tables_and_embedded_media() {
    let temp = TempDirGuard::new("docx");
    let docx_path = temp.0.join("spec.docx");
    let png_bytes: &[u8] = &[
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, //
        0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', //
        0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, //
        0x08, 0x06, 0x00, 0x00, 0x00, 0xA9, 0xF1, 0x9E, 0x7E,
    ];

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("_rels/.rels", opts).unwrap();
        zip.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
                <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
                </Relationships>"#,
            )
            .unwrap();
        zip.start_file("word/_rels/document.xml.rels", opts)
            .unwrap();
        zip.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
                <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                  <Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/pic1.png"/>
                </Relationships>"#,
            )
            .unwrap();
        zip.start_file("word/document.xml", opts).unwrap();
        zip.write_all(
                br#"<?xml version="1.0" encoding="UTF-8"?>
                <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
                            xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                  <w:body>
                    <w:p>
                      <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                      <w:r><w:t>Design Spec</w:t></w:r>
                    </w:p>
                    <w:p>
                      <w:r><w:rPr><w:b/></w:rPr><w:t>Bold item</w:t></w:r>
                      <w:r><a:blip r:embed="rIdImg1"/></w:r>
                    </w:p>
                    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>CellA</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                  </w:body>
                </w:document>"#,
            )
            .unwrap();
        zip.start_file("word/media/pic1.png", opts).unwrap();
        zip.write_all(png_bytes).unwrap();
        zip.finish().unwrap();
    }
    fs::write(&docx_path, cursor.into_inner()).unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) = render_preview(&docx_path, Some("Design"), &mut reg, 0)
    else {
        panic!("expected ready docx preview");
    };
    let html = doc_html(&reg, &payload);
    assert!(html.contains("<h1>Design Spec</h1>"));
    assert!(html.contains("<strong>Bold item</strong>"));
    assert!(html.contains("<td><p>CellA</p></td>"));
    assert!(html.contains(&format!("{PREVIEW_ORIGIN}/res/")));
    assert_eq!(payload.match_count, 1);
}

#[test]
fn preview_xlsx_via_ffi_links_and_multi_sheet_tabs() {
    assert!(preview_xlsx_via_ffi(&[]).is_none());
    assert!(preview_xlsx_via_ffi(b"not-a-zip").is_none());

    let temp = TempDirGuard::new("xlsx");
    let xlsx_path = temp.0.join("budget.xlsx");
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, content) in [
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                       <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                                 xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                         <sheets>
                           <sheet name="Overview" sheetId="1" r:id="rId1"/>
                           <sheet name="Q1" sheetId="2" r:id="rId2"/>
                         </sheets>
                       </workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                       <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                         <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
                         <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
                       </Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                       <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                         <sheetData>
                           <row r="1">
                             <c r="A1" t="inlineStr"><is><t>Revenue</t></is></c>
                             <c r="B1"><v>128</v></c>
                           </row>
                         </sheetData>
                       </worksheet>"#,
            ),
            (
                "xl/worksheets/sheet2.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                       <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                         <sheetData>
                           <row r="1">
                             <c r="A1" t="inlineStr"><is><t>Revenue Target</t></is></c>
                           </row>
                         </sheetData>
                       </worksheet>"#,
            ),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }
    fs::write(&xlsx_path, cursor.into_inner()).unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) = render_preview(&xlsx_path, Some("Revenue"), &mut reg, 1)
    else {
        panic!("expected ready xlsx preview");
    };
    assert_eq!(payload.sheet_names, vec!["Overview", "Q1"]);
    assert_eq!(payload.active_sheet, 1);
    assert_eq!(payload.match_count, 2);
    assert_eq!(
        sheet_switch_url(&payload.token, 1),
        format!("{PREVIEW_ORIGIN}/doc/{}?sheet=1", payload.token)
    );
    let html = doc_html(&reg, &payload);
    assert!(html.contains("data-sheet-idx=\"1\" data-sheet-name=\"Q1\""));
    assert!(html.contains("lumen-sheet-panel is-active\" data-sheet-idx=\"1\""));
}

#[test]
fn csv_code_and_pdf_renderers_produce_clean_output() {
    let temp = TempDirGuard::new("text-csv-pdf");
    let csv_path = temp.0.join("data.csv");
    fs::write(&csv_path, "Item,Amount\nAlpha,100\nBeta,250.5\n").unwrap();

    let rs_path = temp.0.join("main.rs");
    fs::write(&rs_path, "fn main() {\n    let target = 42;\n}\n").unwrap();

    let pdf_path = temp.0.join("manual.pdf");
    fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n").unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(csv_p) = render_preview(&csv_path, Some("Beta"), &mut reg, 0) else {
        panic!("csv");
    };
    assert_eq!(csv_p.match_count, 1);
    assert!(doc_html(&reg, &csv_p).contains("lumen-num\">250.5</td>"));

    let PreviewOutcome::Ready(rs_p) = render_preview(&rs_path, Some("target"), &mut reg, 0) else {
        panic!("rs");
    };
    assert_eq!(rs_p.match_count, 1);
    let rs_html = doc_html(&reg, &rs_p);
    assert!(rs_html.contains("lumen-code-line"));
    assert!(rs_html.contains("<mark class=\"lumen-hit lumen-hit-active\">target</mark>"));

    let PreviewOutcome::Ready(pdf_p) = render_preview(&pdf_path, None, &mut reg, 0) else {
        panic!("pdf");
    };
    assert_eq!(pdf_p.format, "pdf");
    assert!(doc_html(&reg, &pdf_p).contains("PDF 1.7"));
}

#[test]
fn image_headers_and_viewport_height_match_aspect_ratio_bounds() {
    let temp = TempDirGuard::new("images");

    // 1920x1080 PNG
    let mut png = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R',
    ];
    png.extend_from_slice(&1920u32.to_be_bytes());
    png.extend_from_slice(&1080u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0]);
    let png_path = temp.0.join("wide.png");
    fs::write(&png_path, &png).unwrap();

    // 600x900 JPEG SOF0
    let jpeg: Vec<u8> = vec![
        0xFF, 0xD8, // SOI
        0xFF, 0xC0, 0x00, 0x0B, 0x08, // SOF0, len=11, prec=8
        0x03, 0x84, // height = 900
        0x02, 0x58, // width = 600
        0x03, 0x01, 0x11, 0x00, // components
        0xFF, 0xD9, // EOI
    ];
    let jpg_path = temp.0.join("portrait.jpg");
    fs::write(&jpg_path, &jpeg).unwrap();

    assert_eq!(parse_image_dimensions(&png), Some((1920, 1080)));
    assert_eq!(parse_image_dimensions(&jpeg), Some((600, 900)));

    let h_wide = compute_image_viewport_height(1920, 1080);
    let h_portrait = compute_image_viewport_height(600, 900);
    let h_ultra_wide = compute_image_viewport_height(3000, 200);
    assert!((240..=560).contains(&h_wide));
    assert!((240..=560).contains(&h_portrait));
    assert_eq!(h_ultra_wide, 240);
    assert_eq!(h_portrait, 560);

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(png_p) = render_preview(&png_path, None, &mut reg, 0) else {
        panic!("png");
    };
    assert_eq!(png_p.viewport_height, h_wide);
    let png_html = doc_html(&reg, &png_p);
    assert!(png_html.contains("1920 × 1080 px"));
    let prefix = format!("src=\"{PREVIEW_ORIGIN}/preview/");
    let start = png_html
        .find(&prefix)
        .expect("PNG preview must embed virtual-origin preview asset URL");
    let rest = &png_html[start + prefix.len()..];
    let img_token = rest.split('"').next().unwrap();
    assert!(img_token.starts_with("img-"));
    assert!(!png_html.contains("data:image/"));
    let (mime, asset_bytes) = reg
        .get(img_token)
        .expect("PNG asset registered in registry");
    assert_eq!(mime, "image/png");
    assert_eq!(asset_bytes, png.as_slice());
    assert!(png_html.contains(&format!("img-src {PREVIEW_ORIGIN} data:;")));

    let PreviewOutcome::Ready(jpg_p) = render_preview(&jpg_path, None, &mut reg, 0) else {
        panic!("jpg");
    };
    assert_eq!(jpg_p.viewport_height, 560);
    assert!(doc_html(&reg, &jpg_p).contains("600 × 900 px"));
}

#[test]
fn oversize_document_is_rejected_without_panicking() {
    let temp = TempDirGuard::new("oversize");
    let big_txt = temp.0.join("big.txt");
    let data = vec![b'a'; MAX_DOCUMENT_BYTES + 1];
    fs::write(&big_txt, &data).unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let outcome = render_preview(&big_txt, None, &mut reg, 0);
    assert!(matches!(outcome, PreviewOutcome::Unavailable { .. }));
}

#[test]
fn additional_image_formats_nonces_and_symlink_refusal_work() {
    let gif = b"GIF89a\x40\x01\xc8\x00\x00\x00\x00";
    assert_eq!(parse_image_dimensions(gif), Some((320, 200)));

    let mut bmp = vec![0u8; 26];
    bmp[0..2].copy_from_slice(b"BM");
    bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
    bmp[18..22].copy_from_slice(&800i32.to_le_bytes());
    bmp[22..26].copy_from_slice(&(-600i32).to_le_bytes());
    assert_eq!(parse_image_dimensions(&bmp), Some((800, 600)));

    let mut webp_vp8x = vec![0u8; 30];
    webp_vp8x[0..4].copy_from_slice(b"RIFF");
    webp_vp8x[8..16].copy_from_slice(b"WEBPVP8X");
    webp_vp8x[24..27].copy_from_slice(&[0xFF, 0x03, 0x00]); // 1023 + 1 = 1024
    webp_vp8x[27..30].copy_from_slice(&[0xFF, 0x02, 0x00]); // 767 + 1 = 768
    assert_eq!(parse_image_dimensions(&webp_vp8x), Some((1024, 768)));

    let mut ico = vec![0u8; 22];
    ico[2..4].copy_from_slice(&1u16.to_le_bytes());
    ico[4..6].copy_from_slice(&1u16.to_le_bytes());
    ico[6] = 0; // 256
    ico[7] = 128;
    assert_eq!(parse_image_dimensions(&ico), Some((256, 128)));

    let temp = TempDirGuard::new("symlink-nonce");
    assert!(is_verified_local_directory(&temp.0));

    let real_md = temp.0.join("real.md");
    fs::write(&real_md, "# Hello\n\nWorld\n").unwrap();
    assert!(!is_verified_local_directory(&real_md));

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(first) = render_preview(&real_md, None, &mut reg, 0) else {
        panic!("first md");
    };
    let PreviewOutcome::Ready(second) = render_preview(&real_md, None, &mut reg, 0) else {
        panic!("second md");
    };
    assert_ne!(first.csp_nonce, second.csp_nonce);
    assert_ne!(first.token, second.token);

    #[cfg(unix)]
    {
        let link_md = temp.0.join("link.md");
        std::os::unix::fs::symlink(&real_md, &link_md).unwrap();
        let outcome = render_preview(&link_md, None, &mut reg, 0);
        assert!(matches!(outcome, PreviewOutcome::Unavailable { .. }));
    }
}

#[test]
fn passive_preview_paths_never_hydrate_and_explicit_driver_emits_monotonic_progress() {
    use std::cell::RefCell;
    use std::sync::atomic::AtomicBool;

    let temp = TempDirGuard::new("hydration-driver");
    let cloud_like = temp.0.join("OneDrive").join("deck.pptx");
    fs::create_dir_all(cloud_like.parent().unwrap()).unwrap();
    fs::write(&cloud_like, b"simulated resident bytes").unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let passive = render_preview_with_synthetic_attrs(
        &cloud_like,
        FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        Some(IO_REPARSE_TAG_ONEDRIVE),
        None,
        &mut reg,
        0,
    );
    assert!(matches!(passive, PreviewOutcome::Placeholder { .. }));

    let cancel = AtomicBool::new(false);
    let progress = RefCell::new(Vec::<Option<u8>>::new());
    let chunks = RefCell::new(Vec::<(u64, u64)>::new());
    let outcome = hydrate_with_driver(
        2_500_000,
        1_000_000,
        true,
        &cancel,
        |pct| progress.borrow_mut().push(pct),
        |off, len| {
            chunks.borrow_mut().push((off, len));
            Ok(())
        },
        || Ok(true),
    );
    assert_eq!(outcome, HydrationEvent::Completed);
    assert_eq!(
        *chunks.borrow(),
        vec![(0, 1_000_000), (1_000_000, 1_000_000), (2_000_000, 500_000)]
    );
    let pcts: Vec<u8> = progress.borrow().iter().flatten().copied().collect();
    assert_eq!(pcts.first().copied(), Some(0));
    assert_eq!(pcts.last().copied(), Some(100));
    assert!(pcts.windows(2).all(|w| w[0] <= w[1]));
}

#[test]
fn hydrate_driver_cancels_midway_and_refuses_symlinks_and_non_resident() {
    use std::cell::RefCell;
    use std::sync::atomic::AtomicBool;

    let cancel = AtomicBool::new(false);
    let progress = RefCell::new(Vec::<Option<u8>>::new());
    let seen_chunks = RefCell::new(0usize);
    let outcome = hydrate_with_driver(
        4_096,
        1_024,
        true,
        &cancel,
        |pct| progress.borrow_mut().push(pct),
        |_, _| {
            let n = {
                let mut guard = seen_chunks.borrow_mut();
                *guard += 1;
                *guard
            };
            if n == 2 {
                cancel.store(true, Ordering::Relaxed);
            }
            Ok(())
        },
        || Ok(true),
    );
    assert_eq!(outcome, HydrationEvent::Cancelled);
    assert_eq!(*seen_chunks.borrow(), 2);

    let still_placeholder = hydrate_with_driver(
        1_024,
        1_024,
        true,
        &AtomicBool::new(false),
        |_| {},
        |_, _| Ok(()),
        || Ok(false),
    );
    assert!(matches!(still_placeholder, HydrationEvent::Failed(_)));

    let temp = TempDirGuard::new("hydrate-guards");
    assert!(matches!(
        hydrate_cloud_placeholder(&temp.0, &AtomicBool::new(false), |_| {}),
        HydrationEvent::Failed(_)
    ));
    let resident = temp.0.join("local.txt");
    fs::write(&resident, b"hello").unwrap();
    assert_eq!(
        hydrate_cloud_placeholder(&resident, &AtomicBool::new(false), |_| {}),
        HydrationEvent::Completed
    );

    #[cfg(unix)]
    {
        let symlink_path = temp.0.join("sym.txt");
        std::os::unix::fs::symlink(&resident, &symlink_path).unwrap();
        let sym_res = hydrate_cloud_placeholder(&symlink_path, &AtomicBool::new(false), |_| {});
        assert!(matches!(sym_res, HydrationEvent::Failed(_)));
    }
}

#[test]
fn registry_evicts_oldest_when_exceeding_64mib_cap() {
    let mut reg = PreviewResourceRegistry::new();
    let chunk = vec![0xAB_u8; 20 * 1024 * 1024]; // 20 MiB each
    reg.insert(
        "t1".into(),
        "application/octet-stream".into(),
        chunk.clone(),
    );
    reg.insert(
        "t2".into(),
        "application/octet-stream".into(),
        chunk.clone(),
    );
    reg.insert(
        "t3".into(),
        "application/octet-stream".into(),
        chunk.clone(),
    );
    assert_eq!(reg.len(), 3);
    assert_eq!(reg.total_bytes(), 60 * 1024 * 1024);

    // Inserting a 4th 20 MiB entry pushes total to 80 MiB > 64 MiB -> evicts t1.
    reg.insert("t4".into(), "application/octet-stream".into(), chunk);
    assert!(reg.total_bytes() <= MAX_REGISTRY_BYTES);
    assert!(reg.get("t1").is_none());
    assert!(reg.get("t2").is_some());
    assert!(reg.get("t3").is_some());
    assert!(reg.get("t4").is_some());
}

#[test]
fn unsupported_preview_reason_rejects_binary_media_and_archives_without_io() {
    for name in [
        "movie.mp4",
        "archive.zip",
        "ubuntu.iso",
        "setup.exe",
        "deck.pptx",
    ] {
        assert!(
            unsupported_preview_reason(Path::new(name)).is_some(),
            "{name} should be rejected as unsupported"
        );
    }
    for name in [
        "notes.md",
        "report.pdf",
        "spec.docx",
        "budget.xlsx",
        "data.csv",
        "main.rs",
        "photo.png",
        "photo.heic",
        "shot.heif",
        "vector.svg",
        "memo.rtf",
        "plain.txt",
        "README",
        ".gitignore",
    ] {
        assert!(
            unsupported_preview_reason(Path::new(name)).is_none(),
            "{name} should be previewable"
        );
    }
}

#[test]
fn svg_sanitizer_strips_xss_vectors_and_preserves_safe_geometry() {
    let dirty = r###"<svg width="240" height="120" onload="alert(1)" ONMOUSEOVER="alert(2)">
            <defs>
                <linearGradient id="grad1"><stop offset="0%" stop-color="#0a66e0"/></linearGradient>
                <rect id="box" width="40" height="40"/>
            </defs>
            <script>alert('xss')</script>
            <foreignObject width="100" height="100"><body xmlns="http://www.w3.org/1999/xhtml"><script>alert(3)</script></body></foreignObject>
            <iframe src="https://evil.invalid/frame"></iframe>
            <object data="https://evil.invalid/obj"></object>
            <embed src="https://evil.invalid/emb"/>
            <style>@import url("https://evil.invalid/x.css"); .ok { fill: url(#grad1); } .bad { background: url(https://evil.invalid/t.png); }</style>
            <a href="javascript:alert(4)"><text x="10" y="20" ONCLICK="alert(5)">SafeLabel</text></a>
            <a xlink:href="https://evil.invalid/phish"><rect x="1" y="1" width="10" height="10"/></a>
            <a href="&#106;&#97;vascript:alert(6)"><circle cx="20" cy="20" r="5"/></a>
            <use xlink:href="https://evil.invalid/sprite.svg#x"/>
            <use href="#box" x="10" y="10" fill="url(#grad1)"/>
            <animate attributeName="href" onbegin="alert(7)" to="javascript:alert(8)" dur="1s"/>
            <circle cx="60" cy="60" r="30" fill="url(#grad1)" style="stroke: url(https://evil.invalid/s.png)"/>
        </svg>"###;

    let clean = sanitize_svg(dirty).expect("sanitized SVG");
    let lower = clean.to_ascii_lowercase();
    assert!(!lower.contains("<script"));
    assert!(!lower.contains("alert("));
    assert!(!lower.contains("onload"));
    assert!(!lower.contains("onmouseover"));
    assert!(!lower.contains("onclick"));
    assert!(!lower.contains("onbegin"));
    assert!(!lower.contains("javascript:"));
    assert!(!lower.contains("https://evil.invalid"));
    assert!(!lower.contains("<foreignobject"));
    assert!(!lower.contains("<iframe"));
    assert!(!lower.contains("<object"));
    assert!(!lower.contains("<embed"));
    assert!(!lower.contains("@import"));
    assert!(clean.contains("href=\"#box\""));
    assert!(clean.contains("fill=\"url(#grad1)\""));
    assert!(clean.contains("SafeLabel"));

    let temp = TempDirGuard::new("svg-preview");
    let svg_path = temp.0.join("diagram.svg");
    fs::write(&svg_path, dirty).unwrap();
    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) =
        render_preview_with_options_provider(&svg_path, None, &mut reg, 0, 0, "en-US", None)
    else {
        panic!("expected ready svg preview");
    };
    assert_eq!(payload.format, "svg");
    let html = doc_html(&reg, &payload);
    assert!(html.contains("<html lang=\"en\">"));
    assert!(html.contains("SVG · 240 × 120"));
    let prefix = format!("src=\"{PREVIEW_ORIGIN}/preview/");
    let start = html.find(&prefix).expect("svg virtual asset url");
    let token = html[start + prefix.len()..].split('"').next().unwrap();
    let (mime, svg_bytes) = reg.get(token).expect("svg bytes in registry");
    assert!(mime.starts_with("image/svg+xml"));
    let served = std::str::from_utf8(svg_bytes).unwrap();
    assert!(!served.to_ascii_lowercase().contains("<script"));
    assert!(served.contains("href=\"#box\""));
}

#[test]
fn rtf_extractor_and_preview_decode_unicode_and_highlight_matches() {
    let rtf = concat!(
        r"{\rtf1\ansi\ansicpg1252\uc1",
        r"{\fonttbl{\f0 Arial;}}",
        r"{\*\generator SecretGen;}",
        r"{\pict\pngblip 89504e47}",
        r"Hello \u20013?\u25991? World!\par ",
        r"Quarterly \u-10179?\u-8576? Revenue Target\par ",
        r"Caf\'e9 notes}"
    );
    let extracted = extract_rtf_text(rtf.as_bytes()).expect("valid rtf");
    assert!(!extracted.contains("Arial"));
    assert!(!extracted.contains("SecretGen"));
    assert!(!extracted.contains("89504e47"));
    assert!(extracted.contains("Hello 中文 World!"));
    assert!(extracted.contains("Quarterly 🚀 Revenue Target"));
    assert!(extracted.contains("Café notes"));
    assert!(extract_rtf_text(b"not rtf").is_err());

    let temp = TempDirGuard::new("rtf-preview");
    let rtf_path = temp.0.join("memo.rtf");
    fs::write(&rtf_path, rtf.as_bytes()).unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(en_payload) = render_preview_with_options_provider(
        &rtf_path,
        Some("Revenue"),
        &mut reg,
        0,
        0,
        "en-US",
        None,
    ) else {
        panic!("expected ready rtf preview");
    };
    assert_eq!(en_payload.format, "rtf");
    assert_eq!(en_payload.match_count, 1);
    let en_html = doc_html(&reg, &en_payload);
    assert!(en_html.contains("<html lang=\"en\">"));
    assert!(en_html.contains("3 lines"));
    assert!(en_html.contains("<mark class=\"lumen-hit lumen-hit-active\">Revenue</mark>"));

    let PreviewOutcome::Ready(zh_payload) = render_preview_with_options_provider(
        &rtf_path,
        Some("Revenue"),
        &mut reg,
        0,
        0,
        "zh-CN",
        None,
    ) else {
        panic!("expected ready zh rtf preview");
    };
    let zh_html = doc_html(&reg, &zh_payload);
    assert!(zh_html.contains("<html lang=\"zh-CN\">"));
    assert!(zh_html.contains("3 行"));
}

#[test]
fn heic_heif_dimensions_scaling_bounds_and_pdf_localization_work() {
    // Construct minimal valid ISOBMFF HEIC container: ftyp + meta(iprp(ipco(ispe 4032x3024))).
    fn make_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    }
    let mut ispe_payload = vec![0u8; 12];
    ispe_payload[4..8].copy_from_slice(&4032u32.to_be_bytes());
    ispe_payload[8..12].copy_from_slice(&3024u32.to_be_bytes());
    let ipco = make_box(b"ipco", &make_box(b"ispe", &ispe_payload));
    let iprp = make_box(b"iprp", &ipco);
    let mut meta_payload = vec![0u8; 4]; // FullBox version + flags
    meta_payload.extend_from_slice(&iprp);
    let meta = make_box(b"meta", &meta_payload);

    let mut ftyp_payload = Vec::new();
    ftyp_payload.extend_from_slice(b"heic");
    ftyp_payload.extend_from_slice(&0u32.to_be_bytes());
    ftyp_payload.extend_from_slice(b"mif1heic");
    let mut heic = make_box(b"ftyp", &ftyp_payload);
    heic.extend_from_slice(&meta);

    assert_eq!(
        sniff_raster_image_mime(&heic, Some("heic")),
        Some("image/heic")
    );
    assert_eq!(parse_image_dimensions(&heic), Some((4032, 3024)));
    assert_eq!(compute_scaled_dimensions(4032, 3024, 1200), (1200, 900));
    assert_eq!(compute_scaled_dimensions(800, 2400, 1200), (400, 1200));
    assert_eq!(compute_scaled_dimensions(800, 600, 1200), (800, 600));

    let (rw, rh) = compute_pdf_render_dimensions(2400.0, 3200.0, MAX_PDF_RENDER_DIM);
    assert!(rw.max(rh) <= MAX_PDF_RENDER_DIM);
    assert_eq!((rw, rh), (1200, 1600));

    // PDF page clamp & matched_page fallback.
    assert_eq!(resolve_pdf_target_page(0, None, 10), 1);
    assert_eq!(resolve_pdf_target_page(0, Some(4), 10), 4);
    assert_eq!(resolve_pdf_target_page(0, Some(99), 10), 10);
    assert_eq!(resolve_pdf_target_page(3, Some(7), 10), 3);
    assert_eq!(resolve_pdf_target_page(99, None, 10), 10);
    assert_eq!(resolve_pdf_target_page(1, None, 0), 0);

    // Localized strings check (zh-CN vs en-US).
    let ph_en = render_placeholder_html_localized(
        "Doc.pdf",
        "C:\\Cloud\\Doc.pdf",
        "OneDrive",
        "n1",
        "en-US",
    );
    assert!(ph_en.contains("<html lang=\"en\">"));
    assert!(ph_en.contains("Cloud Placeholder · Zero Download"));
    assert!(!ph_en.contains("仅云端占位"));

    let ph_zh = render_placeholder_html_localized(
        "Doc.pdf",
        "C:\\Cloud\\Doc.pdf",
        "OneDrive",
        "n1",
        "zh-CN",
    );
    assert!(ph_zh.contains("<html lang=\"zh-CN\">"));
    assert!(ph_zh.contains("仅云端占位 · 零下载"));

    assert!(
        unsupported_preview_reason_localized(Path::new("video.mp4"), "zh-CN")
            .unwrap()
            .contains("暂不支持预览")
    );
    assert!(
        unsupported_preview_reason_localized(Path::new("video.mp4"), "en-US")
            .unwrap()
            .contains("Preview is not supported")
    );

    let temp = TempDirGuard::new("pdf-locale");
    let pdf_path = temp.0.join("sample.pdf");
    fs::write(&pdf_path, b"%PDF-1.7\n1 0 obj\n<<>>\nendobj\n").unwrap();
    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(pdf_en) =
        render_preview_with_options_provider(&pdf_path, None, &mut reg, 0, 2, "en-US", None)
    else {
        panic!("expected ready en pdf preview");
    };
    let en_html = doc_html(&reg, &pdf_en);
    assert!(en_html.contains("<html lang=\"en\">"));
    assert!(en_html.contains("No indexed text excerpt is available for this PDF."));

    let PreviewOutcome::Ready(pdf_zh) =
        render_preview_with_options_provider(&pdf_path, None, &mut reg, 0, 2, "zh-CN", None)
    else {
        panic!("expected ready zh pdf preview");
    };
    let zh_html = doc_html(&reg, &pdf_zh);
    assert!(zh_html.contains("<html lang=\"zh-CN\">"));
    assert!(zh_html.contains("此 PDF 尚未提取正文摘要"));
}

#[cfg(windows)]
#[test]
fn windows_native_pdf_renderer_outputs_valid_png_for_multipage_and_stream_paths() {
    fn build_valid_two_page_pdf() -> Vec<u8> {
        let objs = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 360] >>\nendobj\n",
            "4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 240] >>\nendobj\n",
        ];
        let mut out = Vec::from(b"%PDF-1.4\n".as_slice());
        let mut offsets = Vec::with_capacity(objs.len());
        for obj in objs {
            offsets.push(out.len());
            out.extend_from_slice(obj.as_bytes());
        }
        let xref_pos = out.len();
        out.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for off in offsets {
            out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
                .as_bytes(),
        );
        out
    }

    let pdf_bytes = build_valid_two_page_pdf();
    match win_native::render_pdf_page_png(&pdf_bytes, 1, None) {
        PdfRenderOutcome::Rendered {
            png_bytes,
            width,
            height,
            current_page,
            total_pages,
        } => {
            assert_eq!(current_page, 1);
            assert_eq!(total_pages, 2);
            assert!(height > width);
            assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        other => panic!("expected Rendered page 1, got {other:?}"),
    }

    match win_native::render_pdf_page_png(&pdf_bytes, 2, None) {
        PdfRenderOutcome::Rendered {
            png_bytes,
            width,
            height,
            current_page,
            total_pages,
        } => {
            assert_eq!(current_page, 2);
            assert_eq!(total_pages, 2);
            assert!(width > height);
            assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        other => panic!("expected Rendered page 2, got {other:?}"),
    }

    let temp = TempDirGuard::new("win-pdf-stream");
    let pdf_path = temp.0.join("two-page.pdf");
    fs::write(&pdf_path, &pdf_bytes).unwrap();
    match win_native::render_pdf_file_page_png(&pdf_path, 2, None) {
        PdfRenderOutcome::Rendered {
            png_bytes,
            current_page,
            total_pages,
            ..
        } => {
            assert_eq!(current_page, 2);
            assert_eq!(total_pages, 2);
            assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        other => panic!("expected Rendered stream page 2, got {other:?}"),
    }

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) =
        render_preview_with_options_provider(&pdf_path, None, &mut reg, 0, 1, "zh-CN", None)
    else {
        panic!("expected ready multi-page PDF payload");
    };
    assert_eq!(payload.current_page, 1);
    assert_eq!(payload.total_pages, 2);
    let html = doc_html(&reg, &payload);
    assert!(html.contains("id=\"lumen-pdf-stream\""));
    assert!(html.contains("data-page=\"1\""));
    assert!(html.contains("data-page=\"2\""));
    assert!(html.contains("/pdf-page/"));
    let doc_token = {
        let needle = "/pdf-page/";
        let start = html.find(needle).unwrap() + needle.len();
        let tok_end = html[start..].find('/').unwrap();
        &html[start..start + tok_end]
    };
    match reg.lookup_pdf_page_or_source(doc_token, 1) {
        PdfPageLookup::Hit(bytes) => assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n")),
        other => panic!("expected cached page 1 hit, got {other:?}"),
    }
    match reg.lookup_pdf_page_or_source(doc_token, 2) {
        PdfPageLookup::Miss(backing) => {
            let png = render_pdf_page_from_backing(&backing, 2, None)
                .expect("lazy page 2 render must produce PNG");
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
        PdfPageLookup::Hit(bytes) => assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n")),
        PdfPageLookup::NotFound => panic!("expected page 2 to be registered"),
    }
    assert!(matches!(
        reg.lookup_pdf_page_or_source(doc_token, 99),
        PdfPageLookup::NotFound
    ));
}

#[test]
fn continuous_pdf_markup_preserves_csp_page_cards_and_lazy_urls() {
    let (body_html, extra_css, viewport_h) = build_continuous_pdf_markup(
        "pdf-abc123",
        "Budget Report.pdf",
        &[(850, 1100), (1100, 850), (850, 1100)],
        2,
        &[2, 3],
        "",
        true,
    );
    assert_eq!(viewport_h, 680);
    assert!(body_html.contains("id=\"lumen-pdf-stream\""));
    assert!(body_html.contains("data-total=\"3\""));
    assert!(body_html.contains("data-initial-page=\"2\""));
    assert!(!body_html.to_ascii_lowercase().contains(" style=\""));
    assert!(body_html.contains("data-page=\"1\""));
    assert!(body_html.contains("data-page=\"2\""));
    assert!(body_html.contains("data-page=\"3\""));
    assert!(body_html.contains(&format!(" src=\"{PREVIEW_ORIGIN}/pdf-page/pdf-abc123/2\"")));
    assert!(!body_html.contains(&format!(" src=\"{PREVIEW_ORIGIN}/pdf-page/pdf-abc123/1\"")));
    assert!(body_html.contains(&format!(
        "data-src=\"{PREVIEW_ORIGIN}/pdf-page/pdf-abc123/1\""
    )));
    assert!(extra_css.contains(".lumen-pdf-page-surface { aspect-ratio: 850 / 1100; }"));
    assert!(extra_css.contains(
            ".lumen-pdf-page-card[data-page=\"2\"] .lumen-pdf-page-surface { aspect-ratio: 1100 / 850; }"
        ));

    let script = continuous_pdf_script();
    assert!(script.contains("lumen-pdf-state"));
    assert!(script.contains("lumen-pdf-scroll-to"));
    assert!(script.contains("lumen-pdf-zoom"));
    assert!(script.contains("lumen-preview-key"));

    let (_, _, landscape_vh) = build_continuous_pdf_markup(
        "pdf-land1",
        "Invoice.pdf",
        &[(1200, 800)],
        1,
        &[1],
        "",
        true,
    );
    assert!(landscape_vh >= 520);
}

#[test]
fn active_pdf_registry_parses_subpaths_and_enforces_lru_and_cleanup() {
    assert_eq!(
        parse_pdf_page_subpath("pdf-page/pdf-0123abcd/1"),
        Some(("pdf-0123abcd", 1))
    );
    assert_eq!(parse_pdf_page_subpath("pdf-page/pdf-0123abcd/0"), None);
    assert_eq!(parse_pdf_page_subpath("pdf-page/../1"), None);
    assert_eq!(parse_pdf_page_subpath("pdf-page/bad/1/2"), None);
    assert_eq!(parse_pdf_page_subpath("preview/img-1"), None);

    let mut reg = PreviewResourceRegistry::new();
    reg.set_active_pdf(
        "pdf-tok1".to_string(),
        PdfSourceBacking::Bytes(std::sync::Arc::new(b"%PDF-1.4".to_vec())),
        20,
        vec![(1, vec![1, 2, 3])],
    );
    assert_eq!(
        reg.lookup_pdf_page_or_source("pdf-tok1", 1),
        PdfPageLookup::Hit(vec![1, 2, 3])
    );
    assert!(matches!(
        reg.lookup_pdf_page_or_source("pdf-tok1", 2),
        PdfPageLookup::Miss(PdfSourceBacking::Bytes(_))
    ));
    assert_eq!(
        reg.lookup_pdf_page_or_source("pdf-tok1", 21),
        PdfPageLookup::NotFound
    );
    assert_eq!(
        reg.lookup_pdf_page_or_source("other", 1),
        PdfPageLookup::NotFound
    );

    for p in 2..=18 {
        reg.cache_pdf_page("pdf-tok1", p, vec![p as u8; 64]);
    }
    assert!(matches!(
        reg.lookup_pdf_page_or_source("pdf-tok1", 1),
        PdfPageLookup::Miss(_)
    ));
    assert_eq!(
        reg.lookup_pdf_page_or_source("pdf-tok1", 18),
        PdfPageLookup::Hit(vec![18u8; 64])
    );

    // Registering a non-PDF document automatically clears the active PDF session.
    let _ = wrap_and_register(
        "C:\\note.txt",
        "note.txt",
        "txt",
        "<pre>hi</pre>",
        "lumen-mode-code",
        "",
        None,
        None,
        Vec::new(),
        0,
        0,
        0,
        400,
        "en-US",
        &mut reg,
    );
    assert_eq!(
        reg.lookup_pdf_page_or_source("pdf-tok1", 18),
        PdfPageLookup::NotFound
    );
}

#[test]
fn staged_registry_merge_and_cancellable_docx_truncation_work() {
    let mut shared = PreviewResourceRegistry::new();
    shared.set_active_pdf(
        "pdf-old".to_string(),
        PdfSourceBacking::Bytes(std::sync::Arc::new(b"%PDF-1.4".to_vec())),
        2,
        vec![(1, vec![1, 2, 3])],
    );

    // Merging a staged non-PDF registry transfers entries and clears stale active_pdf.
    let mut staged = PreviewResourceRegistry::new();
    let _ = wrap_and_register(
        "C:\\doc.docx",
        "doc.docx",
        "docx",
        "<p>hello</p>",
        "lumen-mode-word",
        "",
        None,
        None,
        Vec::new(),
        0,
        0,
        0,
        500,
        "zh-CN",
        &mut staged,
    );
    shared.merge_from(staged);
    assert_eq!(
        shared.lookup_pdf_page_or_source("pdf-old", 1),
        PdfPageLookup::NotFound
    );
    assert!(!shared.is_empty());

    // Cancellable render aborts immediately when generation is superseded.
    let temp = TempDirGuard::new("cancel-docx");
    let txt_path = temp.0.join("sample.txt");
    fs::write(&txt_path, "hello world").unwrap();
    let render_gen = AtomicU64::new(5);
    let mut staged2 = PreviewResourceRegistry::new();
    assert!(
        render_quicklook_preview_with_options_cancellable_provider(
            &txt_path,
            None,
            &mut staged2,
            0,
            0,
            "zh-CN",
            None,
            Some((&render_gen, 4)),
        )
        .is_none()
    );
    assert!(staged2.is_empty());

    // Long DOCX XML truncates cleanly at MAX_DOCX_PREVIEW_HTML_BYTES with balanced table tags.
    let mut big_xml = String::from(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:tbl><w:tr><w:tc>"#,
    );
    let chunk = "这是一段用于测试超长文档预览截断保护的段落内容。".repeat(20);
    for _ in 0..800 {
        big_xml.push_str("<w:p><w:r><w:t>");
        big_xml.push_str(&chunk);
        big_xml.push_str("</w:t></w:r></w:p>");
    }
    big_xml.push_str("</w:tc></w:tr></w:tbl></w:body></w:document>");
    let mut no_media = |_: &str| -> Option<String> { None };
    let html = render_word_xml_to_html_cancellable(&big_xml, true, &mut no_media, &|| false)
        .expect("truncated docx html");
    assert!(html.contains("lumen-truncated-note"));
    assert!(html.contains("</tbody></table></div>"));
    assert!(html.len() < MAX_DOCX_PREVIEW_HTML_BYTES + 16 * 1024);

    // Mid-parse cancellation returns __cancelled__.
    let cancelled = render_word_xml_to_html_cancellable(&big_xml, true, &mut no_media, &|| true);
    assert_eq!(
        cancelled.as_deref().map_err(|s| s.as_str()),
        Err("__cancelled__")
    );
}

#[test]
fn code_syntax_highlighting_preserves_search_marks_and_line_numbers() {
    let temp = TempDirGuard::new("syntax-hl");
    let rs_path = temp.0.join("sample.rs");
    fs::write(
            &rs_path,
            "/* block\n   comment */\nfn greet<'a>(name: &'a str) -> i32 {\n    // greet user\n    let msg = \"hello \\\"world\\\"\";\n    let count = 42;\n    count\n}\n",
        )
        .unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) = render_preview_with_options_provider(
        &rs_path,
        Some("count"),
        &mut reg,
        0,
        0,
        "en-US",
        None,
    ) else {
        panic!("expected ready code preview");
    };
    assert_eq!(payload.match_count, 2);
    let html = doc_html(&reg, &payload);
    assert!(html.contains("--tok-kw:"));
    assert!(html.contains("--tok-str:"));
    assert!(html.contains("--tok-cmt:"));
    assert!(html.contains("--tok-num:"));
    assert!(html.contains("counter(line)"));
    assert!(html.contains("<span class=\"lumen-tok-kw\">fn</span>"));
    assert!(html.contains("<span class=\"lumen-tok-cmt\">/* block</span>"));
    assert!(html.contains("<span class=\"lumen-tok-cmt\">// greet user</span>"));
    assert!(
        html.contains(
            "<span class=\"lumen-tok-str\">&quot;hello \\&quot;world\\&quot;&quot;</span>"
        )
    );
    assert!(html.contains("<span class=\"lumen-tok-num\">42</span>"));
    // Lifetime 'a must NOT consume the rest of the line as an unclosed string.
    assert!(!html.contains("<span class=\"lumen-tok-str\">'a"));
    assert!(html.contains("<mark class=\"lumen-hit lumen-hit-active\">count</mark>"));
    assert!(html.contains("<mark class=\"lumen-hit\">count</mark>"));
}

#[test]
fn quicklook_pptx_sorts_slides_numerically_and_rejects_doctype() {
    let temp = TempDirGuard::new("pptx-preview");
    let pptx_path = temp.0.join("deck.pptx");
    {
        let file = fs::File::create(&pptx_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("ppt/slides/slide10.xml", opts).unwrap();
        std::io::Write::write_all(
                &mut zip,
                br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Tenth Slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#,
            )
            .unwrap();
        zip.start_file("ppt/slides/slide2.xml", opts).unwrap();
        std::io::Write::write_all(
                &mut zip,
                br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Second Slide</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#,
            )
            .unwrap();
        zip.start_file("ppt/slides/slide1.xml", opts).unwrap();
        std::io::Write::write_all(
                &mut zip,
                br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>First Slide &amp; Overview</a:t></a:r></a:p></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#,
            )
            .unwrap();
        zip.finish().unwrap();
    }

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(payload) = render_quicklook_preview_with_options_provider(
        &pptx_path,
        Some("Second"),
        &mut reg,
        0,
        0,
        "en-US",
        None,
    ) else {
        panic!("expected ready pptx preview");
    };
    assert_eq!(payload.format, "pptx");
    assert_eq!(payload.match_count, 1);
    let html = doc_html(&reg, &payload);
    let p1 = html.find("First Slide &amp; Overview").unwrap();
    let p2 = html.find("Second Slide").unwrap();
    let p10 = html.find("Tenth Slide").unwrap();
    assert!(p1 < p2 && p2 < p10, "slides must be sorted numerically");
    assert!(html.contains("Slide 2"));
    assert!(html.contains("Slide 10"));

    // Legacy unsupported_preview_reason still preserves Wave 1 compatibility for .pptx.
    assert!(unsupported_preview_reason(&pptx_path).is_some());
    assert!(unsupported_quicklook_preview_reason_localized(&pptx_path, "en-US").is_none());
}

#[test]
fn quicklook_url_and_webloc_parse_safely_and_reject_unsafe_schemes() {
    let temp = TempDirGuard::new("link-preview");
    let url_file = temp.0.join("Docs.url");
    fs::write(
        &url_file,
        "[InternetShortcut]\r\nURL=https://example.com/docs?q=1\r\n",
    )
    .unwrap();

    let webloc_file = temp.0.join("Bookmark.webloc");
    fs::write(
            &webloc_file,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>URL</key><string>https://rust-lang.org/</string></dict></plist>"#,
        )
        .unwrap();

    let bad_url = temp.0.join("Evil.url");
    fs::write(&bad_url, "[InternetShortcut]\nURL=javascript:alert(1)\n").unwrap();

    let bin_webloc = temp.0.join("Bin.webloc");
    fs::write(&bin_webloc, b"bplist00\x00\x01\x02").unwrap();

    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(url_p) = render_quicklook_preview_with_options_provider(
        &url_file, None, &mut reg, 0, 0, "en-US", None,
    ) else {
        panic!("expected ready .url preview");
    };
    assert_eq!(url_p.format, "url");
    let url_html = doc_html(&reg, &url_p);
    assert!(url_html.contains("example.com"));
    assert!(url_html.contains("https://example.com/docs?q=1"));
    assert!(url_html.contains("connect-src 'none'"));
    assert!(!url_html.contains("<a href="));

    let PreviewOutcome::Ready(webloc_p) = render_quicklook_preview_with_options_provider(
        &webloc_file,
        None,
        &mut reg,
        0,
        0,
        "zh-CN",
        None,
    ) else {
        panic!("expected ready .webloc preview");
    };
    assert_eq!(webloc_p.format, "webloc");
    let webloc_html = doc_html(&reg, &webloc_p);
    assert!(webloc_html.contains("https://rust-lang.org/"));
    assert!(webloc_html.contains("已禁用网络请求"));

    assert!(matches!(
        render_quicklook_preview_with_options_provider(
            &bad_url, None, &mut reg, 0, 0, "en-US", None
        ),
        PreviewOutcome::Unavailable { .. }
    ));
    assert!(matches!(
        render_quicklook_preview_with_options_provider(
            &bin_webloc,
            None,
            &mut reg,
            0,
            0,
            "en-US",
            None
        ),
        PreviewOutcome::Unavailable { .. }
    ));
}

#[test]
fn quicklook_folder_zip_and_media_renderers_enforce_limits_and_sorting() {
    let temp = TempDirGuard::new("folder-zip-media");

    // 1. Folder preview: folders-first sorting & 40-entry cap without reading child contents.
    let dir = temp.0.join("my.folder.v1");
    fs::create_dir_all(dir.join("zebra_dir")).unwrap();
    fs::create_dir_all(dir.join("alpha_dir")).unwrap();
    for idx in 0..45 {
        fs::write(dir.join(format!("file_{idx:02}.txt")), b"payload").unwrap();
    }
    let mut reg = PreviewResourceRegistry::new();
    let PreviewOutcome::Ready(folder_p) =
        render_quicklook_preview_with_options_provider(&dir, None, &mut reg, 0, 0, "en-US", None)
    else {
        panic!("expected ready folder preview");
    };
    assert_eq!(folder_p.format, "folder");
    let folder_html = doc_html(&reg, &folder_p);
    let p_alpha_dir = folder_html.find("alpha_dir").unwrap();
    let p_zebra_dir = folder_html.find("zebra_dir").unwrap();
    let p_file00 = folder_html.find("file_00.txt").unwrap();
    assert!(p_alpha_dir < p_zebra_dir && p_zebra_dir < p_file00);
    assert!(folder_html.contains("Showing first 40 of 47 items"));
    assert!(!folder_html.contains("file_44.txt"));

    // 2. ZIP preview: up to 200 entries with truncation note.
    let zip_path = temp.0.join("bundle.zip");
    {
        let f = fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for idx in 0..205 {
            zip.start_file(format!("entry_{idx:03}.txt"), opts).unwrap();
            std::io::Write::write_all(&mut zip, b"abc").unwrap();
        }
        zip.finish().unwrap();
    }
    let PreviewOutcome::Ready(zip_p) = render_quicklook_preview_with_options_provider(
        &zip_path, None, &mut reg, 0, 0, "en-US", None,
    ) else {
        panic!("expected ready zip preview");
    };
    assert_eq!(zip_p.format, "zip");
    let zip_html = doc_html(&reg, &zip_p);
    assert!(zip_html.contains("entry_000.txt"));
    assert!(zip_html.contains("entry_199.txt"));
    assert!(!zip_html.contains("entry_204.txt"));
    assert!(zip_html.contains("Showing first 200 of 205 entries"));

    // 3. Media preview: video/mp4 and audio/mpeg via PREVIEW_ORIGIN/media/<token>.
    let mp4_path = temp.0.join("clip.mp4");
    fs::write(
        &mp4_path,
        b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom",
    )
    .unwrap();
    let PreviewOutcome::Ready(mp4_p) = render_quicklook_preview_with_options_provider(
        &mp4_path, None, &mut reg, 0, 0, "en-US", None,
    ) else {
        panic!("expected ready mp4 preview");
    };
    assert_eq!(mp4_p.format, "mp4");
    let mp4_html = doc_html(&reg, &mp4_p);
    assert!(mp4_html.contains("<video "));
    assert!(mp4_html.contains("controls"));
    assert!(mp4_html.contains(&format!("media-src {PREVIEW_ORIGIN};")));
    let media_prefix = format!("src=\"{PREVIEW_ORIGIN}/media/");
    let start = mp4_html.find(&media_prefix).expect("media url");
    let tok = mp4_html[start + media_prefix.len()..]
        .split('"')
        .next()
        .unwrap();
    let (mime, media_bytes) = reg.get(&format!("media/{tok}")).expect("media in registry");
    assert_eq!(mime, "video/mp4");
    assert!(media_bytes.starts_with(b"\x00\x00\x00\x18ftyp"));

    let mp3_path = temp.0.join("track.mp3");
    fs::write(&mp3_path, b"ID3\x03\x00\x00\x00\x00\x00\x00").unwrap();
    let PreviewOutcome::Ready(mp3_p) = render_quicklook_preview_with_options_provider(
        &mp3_path, None, &mut reg, 0, 0, "en-US", None,
    ) else {
        panic!("expected ready mp3 preview");
    };
    assert_eq!(mp3_p.format, "mp3");
    let mp3_html = doc_html(&reg, &mp3_p);
    assert!(mp3_html.contains("<audio "));
    assert!(mp3_html.contains("controls"));

    // 4. QuickLook extension support vs legacy Wave 1 extension support.
    assert!(unsupported_quicklook_preview_reason_localized(&zip_path, "en-US").is_none());
    assert!(unsupported_quicklook_preview_reason_localized(&mp4_path, "en-US").is_none());
    assert!(
        unsupported_quicklook_preview_reason_localized(Path::new("movie.m4v"), "en-US").is_none()
    );
    assert!(
        unsupported_quicklook_preview_reason_localized(Path::new("movie.mkv"), "en-US").is_none()
    );
    assert!(unsupported_quicklook_preview_reason_localized(&dir, "en-US").is_none());
    assert!(
        unsupported_quicklook_preview_reason_localized(Path::new("disk.iso"), "en-US").is_some()
    );
    let iso_path = temp.0.join("disk.iso");
    fs::write(&iso_path, b"not-for-text-preview").unwrap();
    assert!(matches!(
        render_quicklook_preview_with_options_provider(
            &iso_path, None, &mut reg, 0, 0, "en-US", None
        ),
        PreviewOutcome::Unavailable { .. }
    ));
    assert!(unsupported_preview_reason(&mp4_path).is_some());
    assert!(unsupported_preview_reason(&zip_path).is_some());
}
