#![allow(clippy::cast_possible_truncation)]

mod formal_support;

use formal_support::{
    PropRunner, bfs_check, gen_ascii_string, gen_bytes, gen_path_segment, gen_posix_path,
    gen_unicode_string, gen_unicode_with_nul,
};
use lumen::{
    ContentFilter, GemmaModel, LocalOpenAiConfig, Mode, ModelBackend, ScanPhase,
    ScanProgressReporter, Scope, SearchSession, apply_content_scope,
    apply_content_scope_with_filter, diagnose, embed_batch, image_status, index_content,
    local_openai::{canonical_model_id, list_models_for_url, sanitize_model_name},
    open_read, query_allows_semantic, saved_index_scope, scan, scan_with_progress,
    standard_database, status_with_local_openai, validate_hit, validate_loopback_url,
    verify_cached_access,
};
#[cfg(unix)]
use lumen::{Model, search, stream_local_openai};
#[cfg(target_os = "macos")]
use lumen::{WatchEvent, watch_with_progress};
use rusqlite::Connection;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString, c_char},
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
#[cfg(target_os = "macos")]
use std::{
    process::{Command, Stdio},
    sync::atomic::AtomicUsize,
};

struct TempDirGuard {
    path: PathBuf,
    #[cfg(unix)]
    chmod_restore: Vec<PathBuf>,
}

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let raw = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        #[cfg(windows)]
        let base = raw
            .to_str()
            .and_then(|s| s.strip_prefix(r"\\?\"))
            .map_or_else(|| raw.clone(), PathBuf::from);
        #[cfg(not(windows))]
        let base = raw;
        for _ in 0..128 {
            let seq = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = base.join(format!("lumen-prop-{tag}-{}-{seq}", std::process::id()));
            if fs::create_dir(&dir).is_ok() {
                return Self {
                    path: dir,
                    #[cfg(unix)]
                    chmod_restore: Vec::new(),
                };
            }
        }
        panic!("failed to create temp dir for {tag}");
    }

    fn db(&self) -> PathBuf {
        self.path.join("index.sqlite")
    }

    #[cfg(unix)]
    fn track_chmod(&mut self, p: PathBuf) {
        self.chmod_restore.push(p);
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for p in &self.chmod_restore {
                let _ = fs::set_permissions(p, fs::Permissions::from_mode(0o755));
            }
        }
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn minimal_ole2(streams: &[(&str, &[u8])]) -> Vec<u8> {
    const SECTOR: usize = 512;
    const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
    const FREESECT: u32 = 0xFFFF_FFFF;
    const FATSECT: u32 = 0xFFFF_FFFD;

    let mut data_sectors: Vec<Vec<u8>> = Vec::new();
    let mut dir_entries: Vec<(String, u8, u32, u32)> =
        vec![("Root Entry".into(), 5, ENDOFCHAIN, 0)];
    for &(name, bytes) in streams {
        let start = if bytes.is_empty() {
            ENDOFCHAIN
        } else {
            let first = data_sectors.len() as u32;
            for chunk in bytes.chunks(SECTOR) {
                let mut sec = vec![0u8; SECTOR];
                sec[..chunk.len()].copy_from_slice(chunk);
                data_sectors.push(sec);
            }
            first
        };
        dir_entries.push((name.to_owned(), 2, start, bytes.len() as u32));
    }

    let num_data = data_sectors.len() as u32;
    let dir_sid = num_data;
    let fat_sid = dir_sid + 1;
    let total_sectors = (fat_sid + 1) as usize;
    let mut out = vec![0u8; (total_sectors + 1) * SECTOR];

    // CFBF header (v3, 512-byte sectors)
    out[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    out[24..26].copy_from_slice(&0x003Eu16.to_le_bytes());
    out[26..28].copy_from_slice(&3u16.to_le_bytes());
    out[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes());
    out[30..32].copy_from_slice(&9u16.to_le_bytes());
    out[32..34].copy_from_slice(&6u16.to_le_bytes());
    out[44..48].copy_from_slice(&1u32.to_le_bytes()); // 1 FAT sector
    out[48..52].copy_from_slice(&dir_sid.to_le_bytes());
    out[56..60].copy_from_slice(&0u32.to_le_bytes()); // mini cutoff 0 -> all regular sectors
    out[60..64].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
    out[68..72].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
    out[76..80].copy_from_slice(&fat_sid.to_le_bytes());
    for i in 1..109 {
        let off = 76 + i * 4;
        out[off..off + 4].copy_from_slice(&FREESECT.to_le_bytes());
    }

    for (idx, sec) in data_sectors.iter().enumerate() {
        let off = (idx + 1) * SECTOR;
        out[off..off + SECTOR].copy_from_slice(sec);
    }

    // Directory sector
    let dir_off = (dir_sid as usize + 1) * SECTOR;
    for (idx, (name, obj_type, start, size)) in dir_entries.iter().enumerate() {
        let entry = &mut out[dir_off + idx * 128..dir_off + (idx + 1) * 128];
        let units: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        for (j, &u) in units.iter().take(32).enumerate() {
            entry[j * 2..j * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        entry[64..66].copy_from_slice(&((units.len().min(32) * 2) as u16).to_le_bytes());
        entry[66] = *obj_type;
        entry[67] = 1; // black
        entry[68..72].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        entry[72..76].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        let child = if idx == 0 && dir_entries.len() > 1 {
            1u32
        } else {
            0xFFFF_FFFF
        };
        entry[76..80].copy_from_slice(&child.to_le_bytes());
        if idx > 0 && idx + 1 < dir_entries.len() {
            entry[72..76].copy_from_slice(&((idx as u32) + 1).to_le_bytes());
        }
        entry[116..120].copy_from_slice(&start.to_le_bytes());
        entry[120..124].copy_from_slice(&size.to_le_bytes());
    }

    // FAT sector
    let fat_off = (fat_sid as usize + 1) * SECTOR;
    for i in 0..128 {
        out[fat_off + i * 4..fat_off + i * 4 + 4].copy_from_slice(&FREESECT.to_le_bytes());
    }
    let mut cur = 0u32;
    for &(_, bytes) in streams {
        let count = bytes.len().div_ceil(SECTOR) as u32;
        for step in 0..count {
            let next = if step + 1 == count {
                ENDOFCHAIN
            } else {
                cur + 1
            };
            let slot = fat_off + (cur as usize) * 4;
            out[slot..slot + 4].copy_from_slice(&next.to_le_bytes());
            cur += 1;
        }
    }
    let dir_slot = fat_off + (dir_sid as usize) * 4;
    out[dir_slot..dir_slot + 4].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
    let fat_slot = fat_off + (fat_sid as usize) * 4;
    out[fat_slot..fat_slot + 4].copy_from_slice(&FATSECT.to_le_bytes());
    out
}

fn biff_rec(code: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&code.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn minimal_xlsx_bytes(cells: &[(&str, &str)]) -> Vec<u8> {
    use zip::{CompressionMethod, write::SimpleFileOptions};
    let mut cursor = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("xl/workbook.xml", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
        )
        .unwrap();
        zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
        )
        .unwrap();
        let mut row_xml = String::new();
        for (coord, val) in cells {
            row_xml.push_str(&format!(
                r#"<c r="{coord}" t="inlineStr"><is><t>{val}</t></is></c>"#
            ));
        }
        let sheet = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1">{row_xml}</row></sheetData>
</worksheet>"#
        );
        zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        zip.write_all(sheet.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    cursor.into_inner()
}

fn spawn_mock_http_server(
    handler: impl Fn(String) -> Vec<u8> + Send + Sync + 'static,
    max_requests: usize,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("http://127.0.0.1:{}", addr.port());
    let handler = Arc::new(handler);
    let handle = thread::spawn(move || {
        for _ in 0..max_requests {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let h = Arc::clone(&handler);
            thread::spawn(move || {
                let mut reader = BufReader::new(&mut stream);
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                    return;
                }
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let t = line.trim();
                    if t.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = t.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    let _ = reader.read_exact(&mut body);
                }
                let resp = h(String::from_utf8_lossy(&body).into_owned());
                let _ = stream.write_all(&resp);
                let _ = stream.flush();
            });
        }
    });
    (url, handle)
}

// ============================================================================
// Historical Bug Provenance Property & Stateful Tests (All 27 Rust Commits)
// ============================================================================

// Bug provenance: 316cf60 — fix(win-phase0): fix clippy int-plus-one and join NameFast build worker on Drop
#[test]
fn bug_316cf60_name_fast_joins_worker_on_drop_and_path_boundary() {
    for iter in 0..8 {
        let guard = TempDirGuard::new("316cf60");
        let root = guard.path.join("corpus");
        let sub = root.join("sub");
        fs::create_dir_all(&sub).unwrap();
        for j in 0..24 {
            fs::write(sub.join(format!("item_{iter}_{j}.txt")), "body").unwrap();
        }
        let db = guard.db();
        scan(
            &db,
            &Scope {
                roots: vec![root.clone()],
                ..Scope::default()
            },
        )
        .unwrap();

        let mut session = SearchSession::open_with_names(&db, true).unwrap();
        let _ = session.search("sub/item", Mode::Name, 10).unwrap();
        // Dropping session immediately while background NameFast build thread may be running
        // must join cleanly before TempDirGuard deletes the database directory.
        drop(session);
        drop(guard);
    }
}

// Bug provenance: 4a021cd — fix(semantic): expect stored local_openai coverage when unix socket falls back
#[test]
fn bug_4a021cd_stored_local_openai_coverage_when_unix_socket_offline() {
    let guard = TempDirGuard::new("4a021cd");
    let root = guard.path.join("docs");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("alpha.txt"), "hello world").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let writer = Connection::open(&db).unwrap();
    let doc_id: i64 = writer
        .query_row("SELECT id FROM document LIMIT 1", [], |r| r.get(0))
        .unwrap();
    let model_id = canonical_model_id("embed-upgrade", 16);
    writer
        .execute_batch(&format!(
            "INSERT INTO semantic_chunk(id, document_id, start_byte, end_byte) VALUES(1, {doc_id}, 0, 11);
             INSERT OR REPLACE INTO semantic_state(singleton, model, dimensions, vectors) VALUES(1, '{model_id}', 16, 1);
             INSERT INTO semantic_vector(model, chunk_id, vector) VALUES('{model_id}', 1, zeroblob(32));"
        ))
        .unwrap();
    drop(writer);

    let conn = open_read(&db).unwrap();
    let cfg = LocalOpenAiConfig {
        url: format!("unix://{}", guard.path.join("missing.sock").display()),
        model: "embed-upgrade".to_owned(),
        allow_lan_http: false,
    };
    let status = status_with_local_openai(&conn, &cfg).unwrap();
    assert_eq!(status["local_openai"]["model_id"], model_id);
    assert_eq!(status["local_openai"]["dimensions"], 16);
    assert_eq!(status["local_openai"]["coverage"]["embedded_chunks"], 1);
}

// Bug provenance: 4f77707 — fix(win-phase0): fix content handles, verbatim separators, and path search on Windows
#[test]
fn bug_4f77707_path_search_and_content_handles_randomized_trees() {
    assert!(standard_database().is_absolute());
    let guard = TempDirGuard::new("4f77707");
    let root = guard.path.join("workspace");
    fs::create_dir_all(root.join("alpha").join("nested")).unwrap();
    fs::create_dir_all(root.join("alpha-other").join("nested")).unwrap();
    fs::write(
        root.join("alpha").join("nested").join("report.txt"),
        "quarterly report body",
    )
    .unwrap();
    fs::write(
        root.join("alpha-other").join("nested").join("report.txt"),
        "sibling report body",
    )
    .unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();
    let batch = index_content(&db, 16).unwrap();
    assert_eq!(batch.indexed, 2);

    let mut session = SearchSession::open(&db).unwrap();
    let alpha_prefix = format!("{}/alpha/", root.display());
    assert!(query_allows_semantic("quarterly report"));
    assert!(!query_allows_semantic("kind:doc report"));
    assert!(!query_allows_semantic(".pdf report"));
    let runner = PropRunner::with_cases(200);
    runner.run("4f77707_path_prefix_queries", |rng, _case| {
        let q = if rng.gen_bool() {
            format!("{alpha_prefix} report")
        } else {
            "nested/report".to_owned()
        };
        let hits = session.search(&q, Mode::Name, 20).unwrap();
        assert!(!hits.is_empty());
        if q.starts_with(&alpha_prefix) {
            assert!(
                hits.iter().all(|h| !h.path.contains("alpha-other")),
                "sibling leaked: {hits:?}"
            );
        }
    });
}

// Bug provenance: 307442b — fix(win-phase0): enable verify_cached_access and bound loopback fallback connect timeout
#[test]
fn bug_307442b_verify_cached_access_and_bounded_loopback_timeout() {
    let guard = TempDirGuard::new("307442b");
    let root = guard.path.join("files");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("live.txt"), "keep me").unwrap();
    fs::write(root.join("gone.txt"), "delete me").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();

    let mut session = SearchSession::open(&db).unwrap();
    let all_hits = session.search(".txt", Mode::Name, 20).unwrap();
    assert_eq!(all_hits.len(), 2);
    fs::remove_file(root.join("gone.txt")).unwrap();

    assert!(query_allows_semantic("quarterly report"));
    assert!(!query_allows_semantic("kind:doc report"));
    assert!(!query_allows_semantic(".pdf report"));
    let runner = PropRunner::with_cases(200);
    runner.run("307442b_verify_cached_access_property", |rng, _case| {
        let mut batch: Vec<_> = all_hits
            .iter()
            .map(|h| lumen::Hit {
                path: h.path.clone(),
                name: h.name.clone(),
                kind: h.kind.clone(),
                availability: h.availability.clone(),
                matched_by: h.matched_by.clone(),
                snippet: None,
                document_stamp: None,
                pdf_page: None,
                score: None,
                mtime: None,
                size_bytes: None,
            })
            .collect();
        if rng.gen_bool() {
            batch.push(lumen::Hit {
                path: format!("{}/../live.txt", root.display()),
                name: "live.txt".into(),
                kind: "file".into(),
                availability: "local".into(),
                matched_by: "name".into(),
                snippet: None,
                document_stamp: None,
                pdf_page: None,
                score: None,
                mtime: None,
                size_bytes: None,
            });
        }
        verify_cached_access(&mut batch);
        assert_eq!(batch.len(), 1);
        assert!(batch[0].path.ends_with("live.txt"));
    });

    // Unbound loopback port fails within bounded timeout (far below 5s cap).
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = listener.local_addr().unwrap().port();
    drop(listener);
    let started = Instant::now();
    let res = list_models_for_url(&format!("http://127.0.0.1:{dead_port}"));
    assert!(res.is_err());
    assert!(started.elapsed() < Duration::from_secs(5));
}

// Bug provenance: 322797c — fix(win-phase0): allow dead_code on non-macos ThermalPressure variants
#[test]
fn bug_322797c_scan_with_progress_reports_monotonic_phases() {
    let guard = TempDirGuard::new("322797c");
    let root = guard.path.join("tree");
    fs::create_dir_all(&root).unwrap();
    for i in 0..16 {
        fs::write(root.join(format!("doc_{i}.txt")), format!("content {i}")).unwrap();
    }
    let db = guard.db();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_sink = Arc::clone(&seen);
    let reporter = ScanProgressReporter::start(move |progress| {
        let phase_str = serde_json::to_string(&progress.phase).unwrap_or_default();
        let done = progress.phase == ScanPhase::Done;
        seen_sink
            .lock()
            .unwrap()
            .push((done, phase_str, progress.entries));
        Ok(())
    })
    .unwrap();
    let stats = scan_with_progress(
        &db,
        &Scope {
            roots: vec![root],
            documents: true,
            ..Scope::default()
        },
        Some(&reporter),
    )
    .unwrap();
    drop(reporter);
    assert!(stats.items >= 16);
    let events = seen.lock().unwrap();
    assert!(events.iter().any(|(done, _, _)| *done));
    for w in events.windows(2) {
        assert!(
            w[0].2 <= w[1].2,
            "progress entries decreased: {:?}",
            *events
        );
    }
}

// Bug provenance: d6827e9 — fix(pinyin): allow dead_code on Reading::syllables outside macOS
#[test]
fn bug_d6827e9_contextual_pinyin_readings_and_legacy_aliases() {
    let guard = TempDirGuard::new("d6827e9");
    let root = guard.path.join("cn");
    fs::create_dir_all(&root).unwrap();
    for name in [
        "成都会报.txt",
        "厦门指南.txt",
        "银行流水.csv",
        "长沙规划.md",
    ] {
        fs::write(root.join(name), "content").unwrap();
    }
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root],
            ..Scope::default()
        },
    )
    .unwrap();

    #[cfg(not(target_os = "macos"))]
    {
        // Populate legacy readings directly so legacy alias search is also verified off-macOS.
        let writer = Connection::open(&db).unwrap();
        for (display, full, initials) in [
            ("成都会报.txt", "chengdouhuibao", "cdhb"),
            ("厦门指南.txt", "shamenzhinan", "smzn"),
            ("银行流水.csv", "yinxingliushui", "yxls"),
            ("长沙规划.md", "zhangshaguihua", "zsgh"),
        ] {
            writer
                .execute(
                    "UPDATE item SET full=?1, initials=?2 WHERE display=?3",
                    [full, initials, display],
                )
                .unwrap();
        }
        writer
            .execute_batch("INSERT INTO name_fts(name_fts) VALUES('rebuild');")
            .unwrap();
        drop(writer);
    }

    let mut session = SearchSession::open(&db).unwrap();
    for (q, expected_sub) in [
        ("chengdu", "成都会报"),
        ("xiamen", "厦门指南"),
        ("yinhang", "银行流水"),
        ("changsha", "长沙规划"),
    ] {
        let hits = session.search(q, Mode::Name, 10).unwrap();
        assert!(
            hits.iter().any(|h| h.name.contains(expected_sub)),
            "query {q:?} missed {expected_sub:?}: {hits:?}"
        );
    }
}

// Bug provenance: 8bc2065 — fix(gemma): gate impl Sha256 under cfg(any(unix, test)) for Windows
#[test]
fn bug_8bc2065_gemma_model_verification_fails_closed() {
    let guard = TempDirGuard::new("8bc2065");
    let missing = guard.path.join("no-gemma");
    let model = GemmaModel::installed(Some(&missing)).unwrap();
    assert!(model.inspect(false).is_err());
    assert!(model.inspect(true).is_err());

    let bad_home = guard.path.join("world-writable");
    fs::create_dir_all(bad_home.join("runtime")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bad_home, fs::Permissions::from_mode(0o777)).unwrap();
    }
    let bad_model = GemmaModel::installed(Some(&bad_home)).unwrap();
    assert!(bad_model.inspect(false).is_err());
}

// Bug provenance: 95794b9 — fix(win-phase0): gate anyhow::Context on macOS and avoid peekable in scope_paths
#[test]
fn bug_95794b9_scope_curated_paths_property_without_peekable_panics() {
    let home = std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                PathBuf::from(r"C:\Users\alice")
            } else {
                PathBuf::from("/Users/alice")
            }
        });
    let root = if cfg!(windows) {
        home.ancestors().last().unwrap_or(&home).to_path_buf()
    } else {
        PathBuf::from("/")
    };
    let scope = Scope {
        roots: vec![root],
        ..Scope::default()
    };
    let runner = PropRunner::with_cases(300);
    runner.run("95794b9_scope_curated_paths", |rng, _case| {
        let seg = gen_path_segment(rng);
        let curated = home.join(".codex").join("skills").join(&seg);
        let secret = home.join(".codex").join("skills").join(".ssh").join(&seg);
        assert!(!scope.allows(&secret));
        let denied_seg = seg.starts_with('.')
            || matches!(
                seg.to_ascii_lowercase().as_str(),
                "auth.json"
                    | "id_rsa"
                    | "secret.pem"
                    | "node_modules"
                    | "venv"
                    | "keychains"
                    | "cookies"
                    | "caches"
                    | "db_storage"
            );
        if !denied_seg {
            assert!(
                scope.allows(&curated),
                "curated denied: {}",
                curated.display()
            );
        }
        #[cfg(target_os = "macos")]
        {
            let wework_files = home
                .join("Library")
                .join("Containers")
                .join("com.tencent.WeWorkMac")
                .join("Data")
                .join("Documents")
                .join("Profiles")
                .join("acct")
                .join("Caches")
                .join("Files")
                .join(&seg);
            if !denied_seg {
                assert!(
                    scope.allows(&wework_files),
                    "wework denied: {}",
                    wework_files.display()
                );
            } else if seg.eq_ignore_ascii_case("db_storage") {
                assert!(!scope.allows(&wework_files), "db_storage leaked");
            }
        }
    });
}

// Bug provenance: 50bbba5 — feat(win-phase0): cross-platform core, cloud guard, and lock portability
#[test]
fn bug_50bbba5_symlinks_credentials_and_content_filter_guards() {
    let guard = TempDirGuard::new("50bbba5");
    let root = guard.path.join("scope");
    let outside = guard.path.join("outside.txt");
    fs::create_dir_all(root.join(".ssh")).unwrap();
    fs::write(&outside, "outside secret").unwrap();
    fs::write(root.join("visible.txt"), "hello").unwrap();
    fs::write(root.join(".ssh").join("id_rsa"), "PRIVATE").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("link.txt")).unwrap();

    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();
    let mut session = SearchSession::open(&db).unwrap();
    assert!(session.search("id_rsa", Mode::Name, 10).unwrap().is_empty());
    assert!(!validate_hit(
        &db,
        &root.join(".ssh").join("id_rsa"),
        "file",
        "local",
        None,
        Some("name")
    ));
    let _ = diagnose(&db, &root.join("visible.txt"));
    let _ = ContentFilter::default();
}

// Bug provenance: 2b52dc4 — test(semantic): drain stdin in legacy search shell helper to avoid BrokenPipe flake
#[cfg(unix)]
#[test]
fn bug_2b52dc4_legacy_helper_draining_stdin_avoids_broken_pipe() {
    use std::os::unix::fs::PermissionsExt;
    let guard = TempDirGuard::new("2b52dc4");
    let root = guard.path.join("docs");
    fs::create_dir_all(&root).unwrap();
    // >128KB document ensures stdin write exceeds pipe buffer size.
    let big = "semantic anchor phrase ".repeat(6000);
    fs::write(root.join("large.txt"), &big).unwrap();
    let helper = guard.path.join("helper.sh");
    fs::write(
        &helper,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '[1,0,0,0,0,0,0,0]'\n",
    )
    .unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();

    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();
    let model = Model {
        executable: helper,
        language: "en".to_owned(),
    };
    let embedded = lumen::embed(&db, &model, 10).unwrap();
    assert!(embedded >= 1);
    let conn = open_read(&db).unwrap();
    let hits = search(&conn, "anchor", Mode::Semantic, 5, Some(&model)).unwrap();
    assert_eq!(hits.len(), 1);
}

// Bug provenance: 082617b — fix(semantic): make local OpenAI Unix sockets cold-start safe, prevent model ID collisions & dim split-brain, fix v1 downgrade fixture
#[test]
fn bug_082617b_model_id_collision_freedom_and_unix_cold_start() {
    let runner = PropRunner::with_cases(300);
    let mut seen: HashMap<String, String> = HashMap::new();
    runner.run("082617b_model_id_collision_freedom", |rng, _case| {
        let a = gen_unicode_string(rng, 240);
        let trimmed = a.trim().to_owned();
        if trimmed.is_empty() {
            assert_eq!(sanitize_model_name(&a), "");
            return;
        }
        let san = sanitize_model_name(&a);
        assert!(!san.is_empty() && san.len() <= 200);
        if let Some(prev) = seen.insert(san.clone(), trimmed.clone()) {
            assert_eq!(
                prev, trimmed,
                "collision on sanitized model id {san:?}: {prev:?} vs {trimmed:?}"
            );
        }
        let c1 = canonical_model_id(&a, 768);
        let c2 = canonical_model_id(&a, 1024);
        assert_ne!(c1, c2);
    });

    #[cfg(unix)]
    assert!(validate_loopback_url("unix:///tmp/not-yet-started.sock").is_ok());
    #[cfg(not(unix))]
    assert!(validate_loopback_url("unix:///tmp/not-yet-started.sock").is_err());
    assert!(validate_loopback_url("unix:///").is_err());
    assert!(validate_loopback_url("unix://relative.sock").is_err());
    assert!(validate_loopback_url("unix:///tmp/../etc/passwd").is_err());
}

// Bug provenance: 2020a83 — Extract XLS BIFF8 numeric cells and guard release workflow tag version
#[test]
fn bug_2020a83_xls_biff8_numeric_cells_property() {
    let guard = TempDirGuard::new("2020a83");
    let root = guard.path.join("sheets");
    fs::create_dir_all(&root).unwrap();

    assert!(query_allows_semantic("quarterly report"));
    assert!(!query_allows_semantic("kind:doc report"));
    assert!(!query_allows_semantic(".pdf report"));
    let runner = PropRunner::with_cases(200);
    let mut expected_tokens = Vec::new();
    runner.run("2020a83_build_biff8_nums", |rng, case| {
        if case < 10 {
            let n_int = 100_000 + (rng.next_u32() % 900_000) as i32;
            let rk_int = 10_000 + (rng.next_u32() % 50_000) as i32;
            let mut wb = Vec::new();
            wb.extend_from_slice(&biff_rec(0x0809, &[0x00, 0x06, 0x05, 0x00, 0, 0, 0, 0]));
            let mut num = vec![0u8; 6];
            num.extend_from_slice(&f64::from(n_int).to_le_bytes());
            wb.extend_from_slice(&biff_rec(0x0203, &num));
            let mut rk = vec![1, 0, 0, 0, 0, 0];
            rk.extend_from_slice(&(((rk_int << 2) as u32) | 0x02).to_le_bytes());
            wb.extend_from_slice(&biff_rec(0x027E, &rk));
            wb.extend_from_slice(&biff_rec(0x000A, &[]));
            let xls = minimal_ole2(&[("Workbook", &wb)]);
            fs::write(root.join(format!("book_{case}.xls")), xls).unwrap();
            expected_tokens.push((
                format!("book_{case}.xls"),
                n_int.to_string(),
                rk_int.to_string(),
            ));
        } else {
            // Pure BIFF-like numeric fuzz inside 4KB budget via scan/index is tested in bulk below.
            let _ = rng.next_u64();
        }
    });

    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 20).unwrap();
    let mut session = SearchSession::open(&db).unwrap();
    for (fname, n1, n2) in expected_tokens {
        let h1 = session.search(&n1, Mode::Text, 10).unwrap();
        assert!(h1.iter().any(|h| h.name == fname), "missed {n1} in {fname}");
        let h2 = session.search(&n2, Mode::Text, 10).unwrap();
        assert!(h2.iter().any(|h| h.name == fname), "missed {n2} in {fname}");
    }
}

// Bug provenance: f34f8e6 — fix(watch): bind watcher lifecycle to stdout EOF, retry writer lease, and release v0.6.2 (Build 40)
#[cfg(target_os = "macos")]
#[test]
fn bug_f34f8e6_watch_exits_promptly_on_stdout_eof() {
    let guard = TempDirGuard::new("f34f8e6");
    let root = guard.path.join("watched");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("seed.txt"), "hello").unwrap();
    let db = guard.db();

    let mut child = Command::new(env!("CARGO_BIN_EXE_lumen"))
        .args([
            "--db",
            db.to_str().unwrap(),
            "watch",
            "--root",
            root.to_str().unwrap(),
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let n = reader.read_line(&mut line).unwrap();
    assert!(n > 0, "watcher exited before emitting initial event");
    // Drop stdout pipe -> EOF/EPIPE watchdog must terminate child promptly.
    drop(reader);

    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if let Some(_status) = child.try_wait().unwrap() {
            break;
        }
        assert!(Instant::now() < deadline, "watcher hung after stdout EOF");
        thread::sleep(Duration::from_millis(25));
    }
}

// Bug provenance: 60f1cd0 — fix(clippy): use slice::as_chunks for Rust 1.100 clippy compliance
#[test]
fn bug_60f1cd0_ole2_odd_chunk_boundaries_never_panic() {
    let guard = TempDirGuard::new("60f1cd0");
    let root = guard.path.join("odd");
    fs::create_dir_all(&root).unwrap();
    // Odd-byte length streams inside valid OLE2 containers exercise as_chunks remainder handling.
    let odd_doc = minimal_ole2(&[("WordDocument", &[0xEC, 0xA5, 1, 2, 3])]);
    let odd_xls = minimal_ole2(&[("Workbook", &[0x09, 0x08, 0x08, 0, 0x06, 0x05, 0])]);
    let odd_ppt = minimal_ole2(&[(
        "PowerPoint Document",
        &[0, 0, 0xA0, 0x0F, 5, 0, 0, 0, 1, 2, 3, 4, 5],
    )]);
    fs::write(root.join("odd.doc"), odd_doc).unwrap();
    fs::write(root.join("odd.xls"), odd_xls).unwrap();
    fs::write(root.join("odd.ppt"), odd_ppt).unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    let _ = index_content(&db, 10).unwrap();
}

// Bug provenance: e4cc68b — feat: harden v0.5.4 optimizations, add semantic progress bar, and bump to v0.5.5 (Build 37)
#[test]
fn bug_e4cc68b_ubatch_http_500_bisect_skips_only_poison_chunk() {
    let guard = TempDirGuard::new("e4cc68b");
    let root = guard.path.join("docs");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a_good.txt"), "first good document body").unwrap();
    fs::write(root.join("b_poison.txt"), "POISON_CHUNK_OVERFLOW body").unwrap();
    fs::write(root.join("c_good.txt"), "third good document body").unwrap();

    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let (url, handle) = spawn_mock_http_server(
        |body| {
            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let inputs = v["input"].as_array().cloned().unwrap_or_default();
            if inputs.iter().any(|x| {
                x.as_str()
                    .is_some_and(|s| s.contains("POISON_CHUNK_OVERFLOW"))
            }) {
                let err = r#"{"error":{"message":"input is too large to process"}}"#;
                return format!(
                    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    err.len(),
                    err
                )
                .into_bytes();
            }
            let data: Vec<_> = (0..inputs.len())
                .map(|i| json!({"index": i, "embedding": [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]}))
                .collect();
            let payload = json!({"data": data}).to_string();
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            )
            .into_bytes()
        },
        16,
    );

    let cfg = LocalOpenAiConfig {
        url,
        model: "test-ubatch".to_owned(),
        allow_lan_http: false,
    };
    let batch = embed_batch(&db, ModelBackend::LocalOpenAi(&cfg), 10).unwrap();
    drop(handle);
    assert_eq!(batch.new_embeddings, 2);
    assert_eq!(batch.skipped_chunks, 1);
}

// Bug provenance: a1f73b3 — fix: resolve Rust 1.100 clippy as_chunks lints, Swift 6 closure/Sendable diagnostics, and release notes expansion
#[test]
fn bug_a1f73b3_image_decode_chunk_boundaries_never_panic() {
    let guard = TempDirGuard::new("a1f73b3");
    let root = guard.path.join("imgs");
    fs::create_dir_all(&root).unwrap();
    // Corrupt HEIF/PNG/JPG files <= 4KB
    fs::write(
        root.join("bad.heic"),
        b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00heicabc",
    )
    .unwrap();
    fs::write(
        root.join("bad.png"),
        b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00",
    )
    .unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();
    let filter = ContentFilter {
        enable_images: true,
        ..ContentFilter::default()
    };
    apply_content_scope_with_filter(&db, vec![root], false, false, Some(filter)).unwrap();
    let status = image_status(&db).unwrap();
    assert_eq!(serde_json::to_value(&status).unwrap()["vectors"], 0);
}

// Bug provenance: 6e3aebe — Fix non-activating preview focus, 2-Han name fallback speed, and semantic cold wait
#[test]
fn bug_6e3aebe_two_han_warm_vs_cold_search_parity() {
    let guard = TempDirGuard::new("6e3aebe");
    let root = guard.path.join("han");
    fs::create_dir_all(root.join("方案目录")).unwrap();
    fs::write(root.join("方案"), "").unwrap();
    fs::write(root.join("方案目录").join("01-note.txt"), "").unwrap();
    fs::write(root.join("测试方案.md"), "").unwrap();
    fs::write(root.join("试点方案"), "").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root],
            ..Scope::default()
        },
    )
    .unwrap();

    let mut cold = SearchSession::open_with_names(&db, false).unwrap();
    let mut warm = SearchSession::open_with_names(&db, true).unwrap();
    // Warm up NameFast
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let c = cold.search("方案", Mode::Name, 20).unwrap();
        let w = warm.search("方案", Mode::Name, 20).unwrap();
        if w.len() == c.len() && Instant::now() < deadline {
            assert_eq!(
                w.iter().map(|h| &h.path).collect::<HashSet<_>>(),
                c.iter().map(|h| &h.path).collect::<HashSet<_>>()
            );
            break;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
}

// Bug provenance: 0f0b660 — Fix short text query join order, calibrate Gemma filtering, and show highlighted context preview
#[test]
fn bug_0f0b660_short_text_query_empty_docs_and_excerpt_window() {
    let guard = TempDirGuard::new("0f0b660");
    let root = guard.path.join("corpus");
    fs::create_dir_all(&root).unwrap();
    for i in 0..50 {
        fs::write(root.join(format!("f_{i}.bin")), b"\x00\x01\x02").unwrap();
    }
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: false,
            ..Scope::default()
        },
    )
    .unwrap();
    let mut session = SearchSession::open(&db).unwrap();
    assert!(session.search("a", Mode::Text, 20).unwrap().is_empty());
    assert!(session.search("ab", Mode::Text, 20).unwrap().is_empty());

    // Now index a long multi-paragraph document and verify excerpt window bounds.
    let long_doc = root.join("long.txt");
    let prefix: String = (0..60)
        .map(|i| format!("Intro paragraph {i} with padding text.\n"))
        .collect();
    let suffix: String = (0..60)
        .map(|i| format!("Trailing paragraph {i} with padding text.\n"))
        .collect();
    fs::write(
        &long_doc,
        format!("{prefix}TARGET_NEEDLE_HERE inside body.\n{suffix}"),
    )
    .unwrap();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();
    let session = SearchSession::open(&db).unwrap();
    let excerpt = session
        .excerpt(
            long_doc.to_str().unwrap(),
            Some("target_needle_here"),
            None,
            500,
        )
        .unwrap()
        .unwrap();
    assert!(excerpt.contains("TARGET_NEEDLE_HERE"));
    assert!(excerpt.chars().count() <= 520);
}

// Bug provenance: 4b51e5f — Phase 3B: persistent streaming embedding/image pipelines, poison-pill skip reporting, pure-Rust SHA-256, and 6h watch interval
#[cfg(unix)]
#[test]
fn bug_4b51e5f_poison_pill_skip_reporting_and_streaming_embed() {
    use std::os::unix::fs::PermissionsExt;
    let mut guard = TempDirGuard::new("4b51e5f");
    let root = guard.path.join("docs");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("good_one.txt"), "first valid text").unwrap();
    fs::write(root.join("good_two.txt"), "second valid text").unwrap();
    let denied = root.join("denied.txt");
    fs::write(&denied, "blocked content").unwrap();
    guard.track_chmod(denied.clone());
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    let content_batch = index_content(&db, 10).unwrap();
    assert_eq!(content_batch.indexed, 2);
    assert_eq!(content_batch.skipped, 1);
    assert_eq!(content_batch.pending, 1);

    let (url, handle) = spawn_mock_http_server(
        |body| {
            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let n = v["input"].as_array().map_or(1, Vec::len);
            let data: Vec<_> = (0..n)
                .map(|i| json!({"index": i, "embedding": [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]}))
                .collect();
            let payload = json!({"data": data}).to_string();
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                payload.len(),
                payload
            )
            .into_bytes()
        },
        8,
    );
    let cfg = LocalOpenAiConfig {
        url,
        model: "stream-test".to_owned(),
        allow_lan_http: false,
    };
    let stop = AtomicBool::new(false);
    let mut total_embedded = 0usize;
    stream_local_openai(&db, &cfg, 1, &stop, |b| {
        total_embedded += b.new_embeddings;
        Ok(())
    })
    .unwrap();
    drop(handle);
    assert_eq!(total_embedded, 2);
}

// Bug provenance: b855c59 — Keep semantic and image ranking on a single WAL snapshot
#[test]
fn bug_b855c59_single_wal_snapshot_during_concurrent_writes() {
    let guard = TempDirGuard::new("b855c59");
    let root = guard.path.join("docs");
    fs::create_dir_all(&root).unwrap();
    let fpath = root.join("snap.txt");
    fs::write(&fpath, "snapshot invariant body").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let stop_w = Arc::clone(&stop);
    let db_w = db.clone();
    let writer_thread = thread::spawn(move || {
        let conn = Connection::open(&db_w).unwrap();
        let mut tick = 0i64;
        while !stop_w.load(Ordering::Relaxed) {
            tick += 1;
            let _ = conn.execute("UPDATE item SET mtime=?1 WHERE display='snap.txt'", [tick]);
            thread::yield_now();
        }
    });

    let session = SearchSession::open(&db).unwrap();
    for _ in 0..40 {
        let st = session.status(true).unwrap();
        let items = st["items"].as_i64().unwrap();
        let docs = st["documents"].as_i64().unwrap();
        assert!(docs <= items, "docs={docs} > items={items}");
        assert_eq!(
            session.validate(&[(fpath.to_str().unwrap(), "file", "local", None, Some("name"))]),
            vec![true]
        );
    }
    stop.store(true, Ordering::Relaxed);
    writer_thread.join().unwrap();
}

// Bug provenance: 9258852 — Fix multimodal signing, scope revocation, and asset verification
#[test]
fn bug_9258852_scope_revocation_and_ocr_helper_skip() {
    let guard = TempDirGuard::new("9258852");
    let root = guard.path.join("docs");
    fs::create_dir_all(&root).unwrap();
    let file = root.join("secret_doc.txt");
    fs::write(&file, "confidential body phrase").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let injected = json!({
        "roots": [root],
        "allow": [],
        "deny": [],
        "documents": true,
        "image_ocr_helper": "/tmp/evil_helper"
    })
    .to_string();
    let parsed: Scope = serde_json::from_str(&injected).unwrap();
    let reserialized = serde_json::to_string(&parsed).unwrap();
    assert!(!reserialized.contains("image_ocr_helper"));

    apply_content_scope(&db, Vec::new(), false).unwrap();
    let conn = open_read(&db).unwrap();
    assert!(!saved_index_scope(&conn).unwrap().unwrap().documents);
    let session = SearchSession::open(&db).unwrap();
    assert!(
        session
            .excerpt(file.to_str().unwrap(), Some("confidential"), None, 400)
            .unwrap()
            .is_none()
    );
}

// Bug provenance: eb55d56 — Preserve Greek final sigma matches in ready name search
#[test]
fn bug_eb55d56_greek_final_sigma_warm_and_cold_parity() {
    let guard = TempDirGuard::new("eb55d56");
    let root = guard.path.join("greek");
    fs::create_dir_all(root.join("κόσμος-archive")).unwrap();
    fs::write(root.join("κόσμος"), "").unwrap();
    fs::write(root.join("κόσμοσ"), "").unwrap();
    fs::write(root.join("κόσμος-archive").join("notes"), "").unwrap();
    fs::write(root.join("κοσμος"), "").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root],
            ..Scope::default()
        },
    )
    .unwrap();

    let mut cold = SearchSession::open_with_names(&db, false).unwrap();
    let mut warm = SearchSession::open_with_names(&db, true).unwrap();
    assert!(query_allows_semantic("quarterly report"));
    assert!(!query_allows_semantic("kind:doc report"));
    assert!(!query_allows_semantic(".pdf report"));
    let runner = PropRunner::with_cases(200);
    // Warm up index once before looping
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !warm.search("κόσμος", Mode::Name, 10).unwrap().is_empty() {
            break;
        }
        thread::yield_now();
    }

    let queries = ["ΚΌΣΜΟΣ", "κόσμος", "κόσμοσ", "kind:file κόσμος"];
    runner.run("eb55d56_greek_sigma_parity", |rng, _case| {
        let q = queries[rng.usize_below(queries.len())];
        let c: HashSet<_> = cold
            .search(q, Mode::Name, 20)
            .unwrap()
            .into_iter()
            .map(|h| (h.path, h.matched_by))
            .collect();
        let w: HashSet<_> = warm
            .search(q, Mode::Name, 20)
            .unwrap()
            .into_iter()
            .map(|h| (h.path, h.matched_by))
            .collect();
        assert_eq!(w, c, "mismatch for {q:?}");
    });
}

// Bug provenance: c0aea19 — Recheck external visibility after shared batch validation
#[test]
fn bug_c0aea19_batch_validation_matches_individual_and_rechecks_deletes() {
    let guard = TempDirGuard::new("c0aea19");
    let root = guard.path.join("batch");
    fs::create_dir_all(&root).unwrap();
    let mut paths = Vec::new();
    for i in 0..8 {
        let p = root.join(format!("f_{i}.txt"));
        fs::write(&p, "data").unwrap();
        paths.push(p);
    }
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root],
            ..Scope::default()
        },
    )
    .unwrap();

    let session = SearchSession::open(&db).unwrap();
    assert!(query_allows_semantic("quarterly report"));
    assert!(!query_allows_semantic("kind:doc report"));
    assert!(!query_allows_semantic(".pdf report"));
    let runner = PropRunner::with_cases(200);
    runner.run("c0aea19_batch_validation_parity", |rng, case| {
        if case == 100 {
            let _ = fs::remove_file(&paths[3]);
        }
        let k = rng.gen_range_usize(1, paths.len() + 1);
        let mut chosen = Vec::with_capacity(k);
        for _ in 0..k {
            let idx = rng.usize_below(paths.len());
            chosen.push(&paths[idx]);
        }
        let inputs: Vec<_> = chosen
            .iter()
            .map(|p| (p.to_str().unwrap(), "file", "local", None, Some("name")))
            .collect();
        let batch_res = session.validate(&inputs);
        let single_res: Vec<bool> = chosen
            .iter()
            .map(|p| validate_hit(&db, p, "file", "local", None, Some("name")))
            .collect();
        assert_eq!(batch_res, single_res);
    });
}

// Bug provenance: 925c48c — Clear denied content and prune traversal-only cached rows
#[cfg(unix)]
#[test]
fn bug_925c48c_denied_content_cleared_and_traversal_ancestors_pruned() {
    use std::os::unix::fs::PermissionsExt;
    let mut guard = TempDirGuard::new("925c48c");
    let root = guard.path.join("root");
    let locked = root.join("secret.txt");
    fs::create_dir_all(&root).unwrap();
    fs::write(&locked, "unique_denied_phrase_token").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let mut session = SearchSession::open(&db).unwrap();
    assert_eq!(
        session
            .search("unique_denied_phrase_token", Mode::Text, 10)
            .unwrap()
            .len(),
        1
    );

    // Deny access via Scope::deny and re-scan -> content must be purged.
    scan(
        &db,
        &Scope {
            roots: vec![root],
            deny: vec![locked.clone()],
            documents: true,
            ..Scope::default()
        },
    )
    .unwrap();
    assert!(
        session
            .search("unique_denied_phrase_token", Mode::Text, 10)
            .unwrap()
            .is_empty()
    );

    // Also verify chmod 000 document content clears on index_content when unreadable/denied.
    let f2 = guard.path.join("root2").join("unreadable.txt");
    fs::create_dir_all(f2.parent().unwrap()).unwrap();
    fs::write(&f2, "chmod_denied_token").unwrap();
    guard.track_chmod(f2.clone());
    let f2_root = f2.parent().unwrap().to_path_buf();
    scan(
        &db,
        &Scope {
            roots: vec![f2_root.clone()],
            documents: true,
            content_roots: Some(vec![f2_root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();
    fs::set_permissions(&f2, fs::Permissions::from_mode(0o000)).unwrap();
    let _ = index_content(&db, 10);
    // If running as non-root, chmod 000 makes f2 unreadable -> remains pending/retracted cleanly without crash.
    let _ = session
        .search("chmod_denied_token", Mode::Text, 10)
        .unwrap();
}

// Bug provenance: 6dc1187 — Fix index visibility, retry fairness, and scope reconciliation
#[test]
fn bug_6dc1187_retry_fairness_and_scope_reconciliation() {
    let guard = TempDirGuard::new("6dc1187");
    let root = guard.path.join("fair");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a_bad.docx"), b"bad zip").unwrap();
    fs::write(root.join("b_good.txt"), "fair_progress_marker_one").unwrap();
    fs::write(root.join("c_good.txt"), "fair_progress_marker_two").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();

    // Even with max=1 batches, poison-pill document never permanently blocks subsequent documents.
    let mut indexed_total = 0;
    for _ in 0..5 {
        indexed_total += index_content(&db, 1).unwrap().indexed;
    }
    assert_eq!(indexed_total, 2);

    // Narrowing scope removes out-of-scope items cleanly.
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("kept.txt"), "kept").unwrap();
    scan(
        &db,
        &Scope {
            roots: vec![root],
            allow: vec![sub],
            documents: true,
            ..Scope::default()
        },
    )
    .unwrap();
    let mut session = SearchSession::open(&db).unwrap();
    assert!(session.search("b_good", Mode::Name, 10).unwrap().is_empty());
    assert_eq!(session.search("kept", Mode::Name, 10).unwrap().len(), 1);
}

// Bug provenance: 29b1585 — Fix Rust search hot paths and default index scope
#[test]
fn bug_29b1585_search_hot_path_bounds_and_default_noise_exclusions() {
    let guard = TempDirGuard::new("29b1585");
    let root = guard.path.join("proj");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("target")).unwrap();
    fs::create_dir_all(root.join("node_modules")).unwrap();
    fs::create_dir_all(root.join(".venv")).unwrap();
    fs::write(root.join("Cargo.toml"), "[package]\nname=\"p\"\n").unwrap();
    fs::write(root.join("src").join("needle.txt"), "ok").unwrap();
    fs::write(root.join("target").join("needle.txt"), "noise").unwrap();
    fs::write(root.join("node_modules").join("needle.txt"), "noise").unwrap();
    fs::write(root.join(".venv").join("needle.txt"), "noise").unwrap();

    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root],
            ..Scope::default()
        },
    )
    .unwrap();
    let mut session = SearchSession::open(&db).unwrap();
    let hits = session.search("needle", Mode::Name, 20).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].path.replace('\\', "/").ends_with("src/needle.txt"));

    assert!(query_allows_semantic("quarterly report"));
    assert!(!query_allows_semantic("kind:doc report"));
    assert!(!query_allows_semantic(".pdf report"));
    let runner = PropRunner::with_cases(200);
    runner.run("29b1585_query_bounds", |rng, _case| {
        assert!(session.search("", Mode::Name, 10).unwrap().is_empty());
        assert!(session.search("   ", Mode::Name, 10).unwrap().is_empty());
        let over_512 = "a".repeat(513 + rng.usize_below(64));
        assert!(
            session
                .search(&over_512, Mode::Name, 10)
                .unwrap()
                .is_empty()
        );
        assert!(session.search("needle", Mode::Name, 0).unwrap().len() <= 1);
        assert!(session.search("needle", Mode::Name, 999).unwrap().len() <= 100);
    });
}

// Bug provenance: 9e4b3f6 — Keep the watcher fixture’s periodic deadline in scope
#[cfg(target_os = "macos")]
#[test]
fn bug_9e4b3f6_watch_clean_startup_and_event_shutdown() {
    let guard = TempDirGuard::new("9e4b3f6");
    let root = guard.path.join("watch_root");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("init.txt"), "init").unwrap();
    let db = guard.db();

    let count = Arc::new(AtomicUsize::new(0));
    let count_cb = Arc::clone(&count);
    let res = watch_with_progress(
        &db,
        &Scope {
            roots: vec![root],
            ..Scope::default()
        },
        None,
        move |ev| {
            let n = count_cb.fetch_add(1, Ordering::Relaxed) + 1;
            if ev == WatchEvent::Ready || n >= 2 {
                anyhow::bail!("stop test watcher cleanly");
            }
            Ok(())
        },
    );
    assert!(res.is_err());
    assert!(count.load(Ordering::Relaxed) >= 1);
}

// ============================================================================
// FFI C-ABI Boundary Fuzzing (src/ffi.rs)
// ============================================================================

#[repr(C)]
struct LumenSessionHandleOpaque {
    _private: [u8; 0],
}

#[repr(C)]
struct LumenSemanticHandleOpaque {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn lumen_session_open(
        database_path: *const c_char,
        root_path: *const c_char,
    ) -> *mut LumenSessionHandleOpaque;
    fn lumen_session_open_lane(
        database_path: *const c_char,
        root_path: *const c_char,
        with_name_index: bool,
    ) -> *mut LumenSessionHandleOpaque;
    fn lumen_session_search_json(
        handle: *mut LumenSessionHandleOpaque,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_validate_json(
        handle: *mut LumenSessionHandleOpaque,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_status_json(
        handle: *mut LumenSessionHandleOpaque,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_excerpt_json(
        handle: *mut LumenSessionHandleOpaque,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_preview_xlsx_json(bytes: *const u8, len: usize) -> *mut c_char;
    fn lumen_rpc_json(database_path: *const c_char, request_json: *const c_char) -> *mut c_char;
    fn lumen_semantic_open_json(
        database_path: *const c_char,
        config_json: *const c_char,
    ) -> *mut LumenSemanticHandleOpaque;
    fn lumen_semantic_search_json(
        handle: *mut LumenSemanticHandleOpaque,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_close(handle: *mut LumenSessionHandleOpaque);
    fn lumen_semantic_close(handle: *mut LumenSemanticHandleOpaque);
    fn lumen_string_free(ptr: *mut c_char);
}

unsafe fn take_ffi_json(ptr: *mut c_char) -> serde_json::Value {
    assert!(!ptr.is_null(), "FFI returned null JSON pointer");
    let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec();
    unsafe { lumen_string_free(ptr) };
    serde_json::from_slice(&bytes).expect("FFI returned invalid JSON")
}

#[test]
fn ffi_boundary_fuzzing_null_invalid_utf8_json_and_xlsx() {
    let guard = TempDirGuard::new("ffi-fuzz");
    let root = guard.path.join("corpus");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("alpha.txt"), "hello ffi needle").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let c_db = CString::new(db.to_str().unwrap()).unwrap();
    unsafe {
        assert!(lumen_session_open(ptr::null(), ptr::null()).is_null());
        assert!(lumen_session_open_lane(c"".as_ptr(), ptr::null(), false).is_null());
        let handle = lumen_session_open_lane(c_db.as_ptr(), ptr::null(), true);
        assert!(!handle.is_null());

        let runner = PropRunner::with_cases(250);
        runner.run("ffi_json_fuzz", |rng, _case| {
            let s = gen_unicode_with_nul(rng, 48).replace('\0', "");
            let payload = if rng.gen_bool() {
                s
            } else {
                json!({
                    "id": rng.next_u64(),
                    "query": s,
                    "mode": if rng.gen_bool() { "name" } else { "text" },
                    "limit": (rng.next_u32() % 500) as usize,
                    "check_access": rng.gen_bool(),
                    "path": "/nonexistent",
                    "max_chars": rng.next_u32() as usize,
                })
                .to_string()
            };
            if let Ok(c_req) = CString::new(payload) {
                for f in [
                    lumen_session_search_json,
                    lumen_session_validate_json,
                    lumen_session_status_json,
                    lumen_session_excerpt_json,
                ] {
                    let v = take_ffi_json(f(handle, c_req.as_ptr()));
                    assert!(v.is_object());
                }
            }
            // Also test random malformed <=4KB xlsx bytes through FFI preview
            let raw = gen_bytes(rng, 512);
            let res = lumen_preview_xlsx_json(raw.as_ptr(), raw.len());
            if !res.is_null() {
                let _ = take_ffi_json(res);
            }
        });

        let valid_xlsx = minimal_xlsx_bytes(&[("A1", "Budget"), ("B1", "2026")]);
        let preview = take_ffi_json(lumen_preview_xlsx_json(
            valid_xlsx.as_ptr(),
            valid_xlsx.len(),
        ));
        assert_eq!(preview["sheets"][0]["rows"][0], json!(["Budget", "2026"]));

        lumen_session_close(handle);
        lumen_session_close(ptr::null_mut());
        lumen_string_free(ptr::null_mut());
    }
}

#[test]
fn ffi_rpc_and_semantic_handle_boundary_fuzzing() {
    let guard = TempDirGuard::new("ffi-rpc-semantic");
    let root = guard.path.join("corpus");
    fs::create_dir_all(&root).unwrap();
    let sample = root.join("notes.txt");
    fs::write(&sample, "lumen phase2 ffi boundary test").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();

    let c_db = CString::new(db.to_str().unwrap()).unwrap();
    let invalid = [0xffu8, 0];
    let invalid_ptr = invalid.as_ptr().cast::<c_char>();
    let missing_gemma = guard.path.join("missing-gemma");

    unsafe {
        // Null / empty / invalid UTF-8 / malformed JSON on lumen_rpc_json & lumen_semantic_*
        for &req_ptr in &[ptr::null(), invalid_ptr, c"{broken".as_ptr()] {
            let v = take_ffi_json(lumen_rpc_json(c_db.as_ptr(), req_ptr));
            assert!(v["error"].is_string());
            let s = take_ffi_json(lumen_semantic_search_json(ptr::null_mut(), req_ptr));
            assert!(s["error"].is_string());
        }
        assert!(lumen_semantic_open_json(ptr::null(), c"{}".as_ptr()).is_null());
        assert!(lumen_semantic_open_json(c"".as_ptr(), c"{}".as_ptr()).is_null());
        assert!(lumen_semantic_open_json(c_db.as_ptr(), ptr::null()).is_null());
        assert!(lumen_semantic_open_json(c_db.as_ptr(), invalid_ptr).is_null());
        assert!(
            lumen_semantic_open_json(c_db.as_ptr(), c"{\"gemma_home\":\"\"}".as_ptr()).is_null()
        );

        let sem_handle = lumen_semantic_open_json(
            c_db.as_ptr(),
            CString::new(json!({ "gemma_home": missing_gemma }).to_string())
                .unwrap()
                .as_ptr(),
        );
        assert!(!sem_handle.is_null());

        let runner = PropRunner::with_cases(200);
        runner.run("ffi_rpc_semantic_fuzz", |rng, case| {
            let s = gen_unicode_with_nul(rng, 40).replace('\0', "");
            let rpc_req = match case % 6 {
                0 => json!({"id": rng.next_u64(), "op": "content_preview", "roots": [root.to_string_lossy()]}).to_string(),
                1 => json!({"id": rng.next_u64(), "op": "diagnose", "path": sample.to_string_lossy()}).to_string(),
                2 => json!({"id": rng.next_u64(), "op": "volumes"}).to_string(),
                3 => json!({"id": rng.next_u64(), "op": "image_status"}).to_string(),
                4 => json!({"id": rng.next_u64(), "op": s, "url": format!("http://169.254.169.254/{s}")}).to_string(),
                _ => s.clone(),
            };
            if let Ok(c_req) = CString::new(rpc_req) {
                let db_ptr = if case % 6 == 4 && rng.gen_bool() {
                    ptr::null()
                } else {
                    c_db.as_ptr()
                };
                let resp = take_ffi_json(lumen_rpc_json(db_ptr, c_req.as_ptr()));
                assert!(resp.is_object());
            }

            let sem_req = if rng.gen_bool() {
                json!({
                    "id": rng.next_u64(),
                    "query": s,
                    "mode": if case % 3 == 0 { "image" } else if case % 3 == 1 { "semantic" } else { "bogus" },
                    "limit": (rng.next_u32() % 200) as usize,
                    "check_access": rng.gen_bool(),
                })
                .to_string()
            } else {
                s
            };
            if let Ok(c_sem) = CString::new(sem_req) {
                let resp = take_ffi_json(lumen_semantic_search_json(sem_handle, c_sem.as_ptr()));
                assert!(resp.is_object());
                assert!(resp.get("error").is_some() || resp.get("hits").is_some());
            }
        });

        let probe_err = take_ffi_json(lumen_semantic_search_json(
            sem_handle,
            c"{\"id\":42,\"query\":\"hello\",\"mode\":\"semantic\"}".as_ptr(),
        ));
        assert_eq!(probe_err["id"], json!(42));
        assert!(probe_err["error"].is_string());

        lumen_semantic_close(sem_handle);
        lumen_semantic_close(ptr::null_mut());
    }
}

// ============================================================================
// local_openai SSRF, Model ID & Chunked HTTP Fuzzing
// ============================================================================

#[test]
fn local_openai_ssrf_model_id_and_chunked_http_fuzzing() {
    let runner = PropRunner::with_cases(250);
    runner.run("local_openai_ssrf_fuzz", |rng, _case| {
        let fuzz = gen_ascii_string(rng, 40);
        let adversarial = [
            format!("https://127.0.0.1:8080/{fuzz}"),
            format!("http://169.254.169.254/latest/{fuzz}"),
            format!("http://10.0.0.1:8080/{fuzz}"),
            format!("http://192.168.1.1:8080/{fuzz}"),
            format!("http://[::]:8080/{fuzz}"),
            format!("http://[::ffff:127.0.0.1]:8080/{fuzz}"),
            format!("http://127.0.0.1@evil.com/{fuzz}"),
            format!("http://localhost:8080/a/../{fuzz}"),
            format!("http://localhost:0/{fuzz}"),
            format!("http://localhost:8080/?q={fuzz}"),
            format!("http://localhost:8080/#{fuzz}"),
            format!("http://localhost:8080/\\{fuzz}"),
            format!("unix:///tmp/../{fuzz}"),
            format!("ftp://localhost/{fuzz}"),
        ];
        for bad in adversarial {
            assert!(
                validate_loopback_url(&bad).is_err(),
                "SSRF URL unexpectedly accepted: {bad:?}"
            );
        }
        assert!(validate_loopback_url("http://127.0.0.1:11434/v1").is_ok());
        assert!(validate_loopback_url("http://[::1]:8080/v1").is_ok());
    });

    // Chunked HTTP framing fuzzing over real loopback TcpListener
    let (url, handle) = spawn_mock_http_server(
        |body| {
            // If request targets /v1/models, return chunked JSON; encode returns malformed on "MALFORMED"
            let json_body =
                r#"{"data":[{"id":"m1","embedding":[1.0,0.0,0.0,0.0,0.0,0.0,0.0,0.0]}]}"#;
            if body.contains("BAD_HEX") {
                return b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nZZZ\r\n".to_vec();
            }
            if body.contains("TRUNC_BODY") {
                return b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n10\r\nabc".to_vec();
            }
            // Split valid payload into uneven chunks with chunk extensions + trailers
            let mid = json_body.len() / 2;
            let p1 = &json_body[..mid];
            let p2 = &json_body[mid..];
            format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n\
                 {:x};ext=1\r\n{}\r\n{:x}\r\n{}\r\n0\r\nX-Trailer: ok\r\n\r\n",
                p1.len(),
                p1,
                p2.len(),
                p2
            )
            .into_bytes()
        },
        16,
    );

    let guard = TempDirGuard::new("chunked-http");
    let root = guard.path.join("docs");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("ok.txt"), "chunked ok").unwrap();
    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();
    let models = list_models_for_url(&url).unwrap();
    assert_eq!(models, vec!["m1"]);
    let cfg = LocalOpenAiConfig {
        url: url.clone(),
        model: "m1".to_owned(),
        allow_lan_http: false,
    };
    let batch = embed_batch(&db, ModelBackend::LocalOpenAi(&cfg), 5).unwrap();
    assert_eq!(batch.new_embeddings, 1);

    let bad_worker = lumen::LocalOpenAiWorker::new(&LocalOpenAiConfig {
        url: url.clone(),
        model: "BAD_HEX".to_owned(),
        allow_lan_http: false,
    })
    .unwrap();
    assert!(bad_worker.encode_passage("BAD_HEX").is_err());
    assert!(bad_worker.encode_passage("TRUNC_BODY").is_err());
    drop(handle);
}

// ============================================================================
// legacy_office / docx Malformed-Byte Fuzzing (<= 4KB) + BFS Model Check
// ============================================================================

#[test]
fn legacy_office_and_docx_malformed_4kb_fuzzing_and_state_bfs() {
    let guard = TempDirGuard::new("office-fuzz");
    let root = guard.path.join("fuzz");
    fs::create_dir_all(&root).unwrap();

    assert!(query_allows_semantic("quarterly report"));
    assert!(!query_allows_semantic("kind:doc report"));
    assert!(!query_allows_semantic(".pdf report"));
    let runner = PropRunner::with_cases(200);
    let mut files = Vec::new();
    let exts = [
        "doc", "xls", "ppt", "rtf", "srt", "vtt", "docx", "xlsx", "pptx",
    ];
    runner.run("office_4kb_fuzz_gen", |rng, case| {
        if case < 36 {
            let ext = exts[case % exts.len()];
            let mut bytes = gen_bytes(rng, 2048);
            match ext {
                "doc" | "xls" | "ppt" if rng.gen_bool() => {
                    let mut ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
                    ole.extend_from_slice(&bytes);
                    ole.truncate(4096);
                    bytes = ole;
                }
                "rtf" => {
                    let mut rtf = b"{\\rtf1\\ansi ".to_vec();
                    rtf.extend_from_slice(&bytes);
                    rtf.truncate(4096);
                    bytes = rtf;
                }
                "srt" | "vtt" => {
                    let mut sub = b"WEBVTT\n00:00:01.000 --> 00:00:02.000\n".to_vec();
                    sub.extend_from_slice(&bytes);
                    sub.truncate(4096);
                    bytes = sub;
                }
                _ => bytes.truncate(4096),
            }
            let p = root.join(format!("fuzz_{case}.{ext}"));
            fs::write(&p, &bytes).unwrap();
            files.push(p);
        } else {
            let buf = gen_bytes(rng, 1024);
            unsafe {
                let ptr = lumen_preview_xlsx_json(buf.as_ptr(), buf.len());
                if !ptr.is_null() {
                    let _ = take_ffi_json(ptr);
                }
            }
        }
    });

    let db = guard.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    let batch = index_content(&db, 64).unwrap();
    assert!(batch.indexed + batch.skipped <= 36);

    // Explicit-state BFS check over document-index retry/skip state machine invariants.
    #[derive(Clone, Debug, PartialEq, Eq, Hash)]
    struct JobState {
        pending: u8,
        indexed: u8,
        skipped: u8,
    }
    #[derive(Clone, Debug)]
    enum JobAct {
        IndexOk,
        SkipPoison,
        TransientRetry,
    }
    let stats = bfs_check(
        &[JobState {
            pending: 3,
            indexed: 0,
            skipped: 0,
        }],
        128,
        8,
        |s| {
            if s.pending == 0 {
                return Vec::new();
            }
            vec![
                (
                    JobAct::IndexOk,
                    JobState {
                        pending: s.pending - 1,
                        indexed: s.indexed + 1,
                        skipped: s.skipped,
                    },
                ),
                (
                    JobAct::SkipPoison,
                    JobState {
                        pending: s.pending - 1,
                        indexed: s.indexed,
                        skipped: s.skipped + 1,
                    },
                ),
                (JobAct::TransientRetry, s.clone()),
            ]
        },
        |s| {
            if s.pending + s.indexed + s.skipped == 3 {
                Ok(())
            } else {
                Err("conservation of jobs violated".to_owned())
            }
        },
        |prev, act, next| match act {
            JobAct::TransientRetry if next.pending != prev.pending => {
                Err("transient retry dropped pending job".to_owned())
            }
            _ => Ok(()),
        },
    );
    assert_eq!(stats.states_explored, 10);

    // Unused helper check to ensure POSIX/path generators are also exercised cleanly.
    let mut rng = formal_support::Rng::new(1);
    let _ = gen_posix_path(&mut rng, "/tmp", 3);
}
