//! Exhaustive unit, adversarial, and formal invariant tests (`INV-78`, `INV-79`, `INV-80`)
//! for `lumen-preview`.

use lumen_preview::{
    DEFAULT_OFFLINE_CSP, DocxBlock, HTMLSanitizer, MarkdownBlock, MarkdownParser,
    ResolvedImageSource, SyntaxTokenKind, excel_column_name, extract_docx_preview,
    extract_xlsx_preview_json, extract_xlsx_preview_model, first_uncommented_tag_range,
    inject_strict_offline_csp, is_numeric_cell, parse_delimited, render_delimited_html,
    split_streaming_markdown, strip_blocked_meta_tags, tokenize_code,
};
use std::io::{Cursor, Write};
use std::time::Instant;
use zip::{ZipWriter, write::SimpleFileOptions};

fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default();
        for (name, data) in entries {
            writer.start_file(*name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn inv78_csp_injector_and_meta_stripper_respect_comments_quotes_and_rcdata() {
    // 1. Fake <head> inside HTML comment must be skipped; real <head> receives CSP.
    let commented =
        "<!-- <head>fake</head> --><html><head><title>Hi</title></head><body>Ok</body></html>";
    let head_range = first_uncommented_tag_range("head", commented).unwrap();
    assert_eq!(&commented[head_range.0..head_range.1], "<head>");
    assert!(head_range.0 > commented.find("-->").unwrap());

    // 2. Fake <head> inside RCDATA (<title>, <textarea>, <style>, <xmp>, <noscript>)
    //    must NOT be matched as an active prologue <head>; injector wraps cleanly!
    let rcdata_attack = "<title><head></title><p>Hello</p>";
    assert_eq!(first_uncommented_tag_range("head", rcdata_attack), None);
    let injected_rcdata = inject_strict_offline_csp(rcdata_attack, DEFAULT_OFFLINE_CSP);
    assert!(injected_rcdata.starts_with("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\""));

    // 3. Quoted attribute containing `>` inside <meta> and entity-encoded http-equiv="refresh" / CSP
    let evil_meta = concat!(
        "<html><head>",
        "<meta data-x=\"a>b\" http-equiv=\"&#x72;efresh\" content=\"0;url=https://evil.example\">",
        "<meta http-equiv=\"Content&#45;Security&#45;Policy\" content=\"default-src *\">",
        "<meta name=\"description\" content=\"safe\">",
        "</head><body><script>alert(1)</script><p>Hi</p></body></html>"
    );
    let stripped = strip_blocked_meta_tags(evil_meta);
    assert!(!stripped.contains("evil.example"));
    assert!(!stripped.contains("default-src *"));
    assert!(stripped.contains("description"));

    let safe_html = inject_strict_offline_csp(evil_meta, DEFAULT_OFFLINE_CSP);
    assert!(!safe_html.contains("<script>"));
    assert!(!safe_html.contains("evil.example"));
    assert!(!safe_html.contains("default-src *"));
    assert!(safe_html.contains("Content-Security-Policy"));
    assert!(safe_html.contains("default-src &#39;none&#39;"));

    // 4. <meta> inside <textarea> RCDATA must NOT confuse meta stripper
    let rcdata_meta = "<html><head></head><body><textarea><meta http-equiv=\"refresh\" content=\"0\"></textarea></body></html>";
    let preserved = strip_blocked_meta_tags(rcdata_meta);
    assert!(preserved.contains("<textarea>"));
}

#[test]
fn inv79_markdown_and_html_sanitizer_stay_linear_on_adversarial_2mib_payloads() {
    // 1. Adversarial unclosed markdown delimiters (~250 KiB each, plus 2 MiB combined stress)
    let mut parser = MarkdownParser::new();
    let adversarial_md = format!(
        "{}\n\n{}\n\n{}\n\n{}",
        "*a ".repeat(40_000),
        "[x".repeat(40_000),
        "`x ".repeat(40_000),
        "<script>".repeat(20_000),
    );
    let t0 = Instant::now();
    let doc = parser.parse(&adversarial_md);
    let md_elapsed = t0.elapsed();
    assert!(!doc.blocks.is_empty());
    assert!(
        md_elapsed.as_secs() < 5,
        "INV-79 violation: adversarial markdown took {:?}",
        md_elapsed
    );

    // 2. Full 2 MiB Markdown cap boundary test
    let two_mib = "hello *world* `code` ".repeat(100_000); // ~2.1 MiB
    let t1 = Instant::now();
    let doc_2m = parser.parse(&two_mib);
    let two_mib_elapsed = t1.elapsed();
    assert!(doc_2m.truncated);
    assert!(
        two_mib_elapsed.as_secs() < 5,
        "INV-79 violation: 2 MiB markdown took {:?}",
        two_mib_elapsed
    );

    // 3. Adversarial HTMLSanitizer input with unclosed `<` and alternating quotes (dead_mask test)
    let adversarial_html = "<a title=\"x ".repeat(50_000) + &"<b '".repeat(50_000);
    let t2 = Instant::now();
    let sanitized = HTMLSanitizer::sanitize(&adversarial_html, false, |_, _| None);
    let html_elapsed = t2.elapsed();
    assert!(sanitized.contains("&lt;"));
    assert!(
        html_elapsed.as_secs() < 5,
        "INV-79 violation: adversarial HTMLSanitizer took {:?}",
        html_elapsed
    );
}

#[test]
fn inv80_markdown_paragraph_odd_only_trailing_backslash_hard_break() {
    let mut parser = MarkdownParser::new();

    // Odd count (1 backslash) -> <br>, backslash consumed
    let odd1 = parser.render_html("line1\\\nline2", |_, _| ResolvedImageSource::Invalid);
    assert_eq!(odd1, "<p>line1<br>line2</p>\n");

    // Even count (2 backslashes) -> literal single escaped `\`, NO <br>!
    let even2 = parser.render_html("line1\\\\\nline2", |_, _| ResolvedImageSource::Invalid);
    assert_eq!(even2, "<p>line1\\\nline2</p>\n");

    // Odd count (3 backslashes) -> literal `\` + <br>!
    let odd3 = parser.render_html("line1\\\\\\\nline2", |_, _| ResolvedImageSource::Invalid);
    assert_eq!(odd3, "<p>line1\\<br>line2</p>\n");

    // Even count (4 backslashes) -> literal `\\`, NO <br>!
    let even4 = parser.render_html("line1\\\\\\\\\nline2", |_, _| ResolvedImageSource::Invalid);
    assert_eq!(even4, "<p>line1\\\\\nline2</p>\n");
}

#[test]
fn markdown_ast_syntax_tokens_and_60fps_streaming_splitter() {
    let md = "# Title\n\n```rust\n// comment\npub fn add(a: i32) -> i32 {\n    println!(\"ok\");\n    a + 42\n}\n```\n\n| A | B |\n| :--- | ---: |\n| 1 | 2 |\n";
    let mut parser = MarkdownParser::new();
    let doc = parser.parse(md);
    assert_eq!(doc.blocks.len(), 3);
    assert!(matches!(
        &doc.blocks[0],
        MarkdownBlock::Heading { level: 1, slug, .. } if slug == "title"
    ));
    if let MarkdownBlock::FencedCode {
        language,
        highlighted_lines,
        ..
    } = &doc.blocks[1]
    {
        assert_eq!(language, "rust");
        assert!(
            highlighted_lines[0]
                .iter()
                .any(|t| t.kind == SyntaxTokenKind::Comment)
        );
        assert!(
            highlighted_lines[1]
                .iter()
                .any(|t| t.kind == SyntaxTokenKind::Keyword && t.text == "fn")
        );
        assert!(
            highlighted_lines[2]
                .iter()
                .any(|t| t.kind == SyntaxTokenKind::Macro && t.text == "println!")
        );
        assert!(
            highlighted_lines[2]
                .iter()
                .any(|t| t.kind == SyntaxTokenKind::String)
        );
        assert!(
            highlighted_lines[3]
                .iter()
                .any(|t| t.kind == SyntaxTokenKind::Number && t.text == "42")
        );
    } else {
        panic!("expected FencedCode block");
    }

    // Syntax tokenizer standalone
    let py = tokenize_code("# hi\ndef foo():\n    return 'bar'\n", "python");
    assert_eq!(py[0][0].kind, SyntaxTokenKind::Comment);
    assert_eq!(py[1][0].kind, SyntaxTokenKind::Keyword);

    // 60fps streaming splitter: splits before active paragraph, NEVER inside unclosed fence!
    let streaming_open_fence =
        "# Intro\n\nDone paragraph.\n\n```rust\nfn half_written() {\n\n    let x = 1;";
    let split1 = split_streaming_markdown(streaming_open_fence);
    assert!(split1.in_unclosed_fence);
    assert_eq!(split1.stable_prefix, "# Intro\n\nDone paragraph.\n\n");
    assert!(split1.active_tail.starts_with("```rust\n"));

    let streaming_closed_fence = "# Intro\n\n```rust\nfn ok() {}\n```\nNext line streaming";
    let split2 = split_streaming_markdown(streaming_closed_fence);
    assert!(!split2.in_unclosed_fence);
    assert!(split2.stable_prefix.ends_with("```\n"));
    assert_eq!(split2.active_tail, "Next line streaming");
}

#[test]
fn delimited_csv_tsv_parser_and_html_renderer() {
    assert_eq!(excel_column_name(0), "A");
    assert_eq!(excel_column_name(25), "Z");
    assert_eq!(excel_column_name(26), "AA");
    assert!(is_numeric_cell("$1,234.56"));
    assert!(is_numeric_cell("-42.5%"));
    assert!(!is_numeric_cell("hello"));

    let csv = "\u{FEFF}Name,Amount,Note\r\n\"Alice, Jr.\",\"1,250.00\",\"He said \"\"hi\"\"\"\r\nBob,99,ok\r\n";
    let table = parse_delimited(csv, ',', 100, 16);
    assert!(!table.truncated);
    assert_eq!(table.headers, vec!["Name", "Amount", "Note"]);
    assert_eq!(table.rows.len(), 2);
    assert_eq!(
        table.rows[0],
        vec!["Alice, Jr.", "1,250.00", "He said \"hi\""]
    );
    let html = render_delimited_html(&table);
    assert!(html.contains("<td class=\"lumen-num\">1,250.00</td>"));
    assert!(html.contains("He said &quot;hi&quot;"));
}

#[test]
fn docx_structured_extractor_and_safe_rust_xlsx_preview_model() {
    // 1. DOCX with heading, paragraph, and table
    let docx_bytes = make_zip(&[
        (
            "_rels/.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
            </Relationships>"#,
        ),
        (
            "word/document.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Quarterly Report</w:t></w:r></w:p>
                <w:p><w:r><w:t>Revenue grew 25% &amp; exceeded target.</w:t></w:r></w:p>
                <w:tbl>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>Metric</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Value</w:t></w:r></w:p></w:tc>
                  </w:tr>
                  <w:tr>
                    <w:tc><w:p><w:r><w:t>ARR</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>$1.2M</w:t></w:r></w:p></w:tc>
                  </w:tr>
                </w:tbl>
              </w:body>
            </w:document>"#,
        ),
    ]);
    let docx = extract_docx_preview(&docx_bytes).unwrap();
    assert!(!docx.truncated);
    assert_eq!(docx.blocks.len(), 3);
    assert_eq!(
        docx.blocks[0],
        DocxBlock::Heading {
            level: 1,
            text: "Quarterly Report".into()
        }
    );
    assert_eq!(
        docx.blocks[1],
        DocxBlock::Paragraph {
            text: "Revenue grew 25% & exceeded target.".into()
        }
    );
    assert_eq!(
        docx.blocks[2],
        DocxBlock::Table {
            rows: vec![
                vec!["Metric".into(), "Value".into()],
                vec!["ARR".into(), "$1.2M".into()],
            ]
        }
    );

    // 2. XLSX with workbook sheet name, sharedStrings, inlineStr, numeric, boolean, and sparse column ref
    let xlsx_bytes = make_zip(&[
        (
            "xl/workbook.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                      xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
              <sheets>
                <sheet name="Summary" sheetId="1" r:id="rId1"/>
              </sheets>
            </workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
              <Relationship Id="rId1" Target="worksheets/sheet1.xml"/>
            </Relationships>"#,
        ),
        (
            "xl/sharedStrings.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
              <si><t>Product</t></si>
              <si><t>Lumen</t></si>
            </sst>"#,
        ),
        (
            "xl/worksheets/sheet1.xml",
            br#"<?xml version="1.0" encoding="UTF-8"?>
            <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
              <sheetData>
                <row r="1">
                  <c r="A1" t="s"><v>0</v></c>
                  <c r="B1" t="inlineStr"><is><t>Active</t></is></c>
                  <c r="D1"><v>42.5</v></c>
                </row>
                <row r="2">
                  <c r="A2" t="s"><v>1</v></c>
                  <c r="B2" t="b"><v>1</v></c>
                </row>
              </sheetData>
            </worksheet>"#,
        ),
    ]);

    let model = extract_xlsx_preview_model(&xlsx_bytes).unwrap();
    assert_eq!(model.sheets.len(), 1);
    assert_eq!(model.sheets[0].name, "Summary");
    assert!(!model.sheets[0].truncated);
    assert_eq!(
        model.sheets[0].rows[0],
        vec!["Product", "Active", "", "42.5"]
    );
    assert_eq!(model.sheets[0].rows[1], vec!["Lumen", "TRUE"]);

    let json = extract_xlsx_preview_json(&xlsx_bytes).unwrap();
    assert!(json.contains("\"Summary\""));
    assert!(json.contains("\"Lumen\""));

    // DTD injection inside XLSX must be rejected!
    let evil_xlsx = make_zip(&[(
        "xl/worksheets/sheet1.xml",
        br#"<!DOCTYPE foo [<!ENTITY xxe "bad">]><worksheet><sheetData/></worksheet>"#,
    )]);
    assert!(extract_xlsx_preview_model(&evil_xlsx).is_err());

    // DTD and path traversal inside DOCX must be rejected!
    let evil_docx = make_zip(&[(
        "_rels/.rels",
        br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
             <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="../etc/passwd"/>
           </Relationships>"#,
    )]);
    assert!(extract_docx_preview(&evil_docx).is_err());
}

#[test]
fn inv78_exhaustive_rcdata_and_inv80_backslash_parity_sweep() {
    // INV-78: Fake <head> inside EVERY RCDATA/raw-text element must never fool prologue matcher.
    for tag in [
        "title", "style", "textarea", "xmp", "noscript", "script", "iframe",
    ] {
        let html = format!("<{tag}><head></{tag}><p>Body</p>");
        assert_eq!(
            first_uncommented_tag_range("head", &html),
            None,
            "INV-78: fake <head> inside <{tag}> must be ignored"
        );
        let safe = inject_strict_offline_csp(&html, DEFAULT_OFFLINE_CSP);
        assert!(
            safe.starts_with("<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\""),
            "INV-78: CSP must be injected in active <head> for <{tag}>"
        );
    }

    // HTMLSanitizer strips entity-encoded javascript: hrefs and dangerous containers
    let xss = "<p><a href=\"&#106;avascript:alert(1)\">click</a><svg><script>x()</script></svg><strong>safe</strong></p>";
    let clean = HTMLSanitizer::sanitize(xss, false, |_, _| None);
    assert!(!clean.contains("javascript:"));
    assert!(!clean.contains("<svg"));
    assert!(!clean.contains("<script"));
    assert!(clean.contains("<strong>safe</strong>"));

    // Unclosed dropped void tags (meta/link/base/input/embed/frame) must drop only their own
    // tag and NEVER swallow trailing sibling content.
    for void_tag in [
        r#"<meta http-equiv="refresh" content="0;url=https://evil.test">"#,
        r#"<link rel="stylesheet" href="https://evil.test/a.css">"#,
        r#"<base href="https://evil.test/">"#,
        r#"<input type="text" value="secret">"#,
        r#"<embed src="https://evil.test/x.swf">"#,
        r#"<frame src="https://evil.test/f.html">"#,
    ] {
        let html = format!("{void_tag}<p>keep</p><strong>after</strong>");
        let sanitized = HTMLSanitizer::sanitize(&html, false, |_, _| None);
        assert_eq!(
            sanitized, "<p>keep</p><strong>after</strong>",
            "dropped void tag swallowed trailing HTML: {void_tag}"
        );
    }
    // Container dropped tags still drop their inner content while preserving content after closing tag.
    let container_html = "<script>evil()</script><style>.x{color:red}</style><iframe src=\"x\">fallback</iframe><p>survived</p>";
    assert_eq!(
        HTMLSanitizer::sanitize(container_html, false, |_, _| None),
        "<p>survived</p>"
    );

    // INV-80: Exact parity sweep for 0..=10 trailing backslashes before newline.
    let mut parser = MarkdownParser::new();
    for k in 0..=10usize {
        let md = format!("a{}\nb", "\\".repeat(k));
        let html = parser.render_html(&md, |_, _| ResolvedImageSource::Invalid);
        let expected_br = k % 2 == 1;
        assert_eq!(
            html.contains("<br>"),
            expected_br,
            "INV-80 parity mismatch for k={k}: html={html}"
        );
    }
}
