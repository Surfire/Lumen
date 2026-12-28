use lumen::{Hit, LocalOpenAiConfig, Mode, ModelBackend, Scope};
use serde_json::{Value, json};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs,
    io::{BufRead, BufReader, Cursor, Read, Write},
    mem::size_of,
    net::TcpListener,
    path::PathBuf,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

// Mirror `include/lumen_core.h` verbatim so this integration test proves real C ABI linkage.
#[repr(C)]
struct LumenSessionHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct LumenSemanticHandle {
    _private: [u8; 0],
}

const LUMEN_BIN_MAGIC: u32 = 0x4E4D_554C;
const LUMEN_BIN_VERSION: u16 = 2;

const LUMEN_BIN_OK: i32 = 0;
const LUMEN_BIN_ERR_BUFFER_SMALL: i32 = 1;
const LUMEN_BIN_ERR_INVALID_ARG: i32 = -1;

const LUMEN_MODE_NAME: u32 = 0;
const LUMEN_MODE_TEXT: u32 = 1;

const LUMEN_HIT_FLAG_HAS_SNIPPET: u32 = 1 << 0;
const LUMEN_HIT_FLAG_HAS_DOCUMENT_STAMP: u32 = 1 << 1;
const LUMEN_HIT_FLAG_HAS_PDF_PAGE: u32 = 1 << 2;
const LUMEN_HIT_FLAG_HAS_SCORE: u32 = 1 << 3;
const LUMEN_HIT_FLAG_HAS_MTIME: u32 = 1 << 4;
const LUMEN_HIT_FLAG_HAS_SIZE_BYTES: u32 = 1 << 5;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct LumenBinHitsHeader {
    magic: u32,
    version: u16,
    flags: u16,
    hit_count: u32,
    total_bytes: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct LumenBinHitRecord {
    path_off: u32,
    path_len: u32,
    name_off: u32,
    name_len: u32,
    kind_off: u32,
    kind_len: u32,
    availability_off: u32,
    availability_len: u32,
    matched_by_off: u32,
    matched_by_len: u32,
    snippet_off: u32,
    snippet_len: u32,
    document_stamp_off: u32,
    document_stamp_len: u32,
    pdf_page: u32,
    flags: u32,
    score: f64,
    mtime: i64,
    size_bytes: u64,
}

type LumenP256VerifyCallback =
    unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut c_void) -> bool;

unsafe extern "C" {
    fn lumen_session_open(db: *const c_char, root: *const c_char) -> *mut LumenSessionHandle;
    fn lumen_session_close(handle: *mut LumenSessionHandle);
    fn lumen_session_search_json(
        handle: *mut LumenSessionHandle,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_recent_json(
        handle: *mut LumenSessionHandle,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_status_json(
        handle: *mut LumenSessionHandle,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_excerpt_json(
        handle: *mut LumenSessionHandle,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_validate_json(
        handle: *mut LumenSessionHandle,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_session_search_bin(
        handle: *mut LumenSessionHandle,
        query_ptr: *const u8,
        query_len: usize,
        mode: u32,
        limit: u32,
        check_access: bool,
        out_buf: *mut u8,
        out_cap: usize,
        out_required_bytes: *mut usize,
    ) -> i32;
    fn lumen_session_recent_bin(
        handle: *mut LumenSessionHandle,
        limit: u32,
        check_access: bool,
        out_buf: *mut u8,
        out_cap: usize,
        out_required_bytes: *mut usize,
    ) -> i32;
    fn lumen_semantic_open_json(
        db: *const c_char,
        config_json: *const c_char,
    ) -> *mut LumenSemanticHandle;
    fn lumen_semantic_search_json(
        handle: *mut LumenSemanticHandle,
        request_json: *const c_char,
    ) -> *mut c_char;
    fn lumen_semantic_trim_idle(handle: *mut LumenSemanticHandle, max_idle_secs: u64) -> i32;
    fn lumen_semantic_close(handle: *mut LumenSemanticHandle);
    fn lumen_string_free(ptr: *mut c_char);
    fn lumen_preview_xlsx_json(bytes: *const u8, len: usize) -> *mut c_char;
    fn lumen_domain_calc_json(request_json: *const c_char) -> *mut c_char;
    fn lumen_domain_snippet_expand_json(request_json: *const c_char) -> *mut c_char;
    fn lumen_domain_window_layout_json(request_json: *const c_char) -> *mut c_char;
    fn lumen_domain_update_verify_json(
        request_json: *const c_char,
        verify_cb: Option<LumenP256VerifyCallback>,
        verify_ctx: *mut c_void,
    ) -> *mut c_char;
    fn lumen_preview_markdown_html_json(request_json: *const c_char) -> *mut c_char;
    fn lumen_preview_sanitize_html_json(request_json: *const c_char) -> *mut c_char;
}

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        for _ in 0..64 {
            let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("lumen-ffi-bin-{name}-{}-{seq}", std::process::id()));
            match fs::create_dir(&candidate) {
                Ok(()) => return Self(candidate),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => panic!("failed to create fixture {}: {err}", candidate.display()),
            }
        }
        panic!("failed to allocate unique temp fixture");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn cjson(v: &Value) -> CString {
    CString::new(v.to_string()).unwrap()
}

fn take_json_reply(ptr: *mut c_char) -> Value {
    assert!(!ptr.is_null(), "FFI returned unexpected NULL string");
    let bytes = unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec();
    unsafe { lumen_string_free(ptr) };
    serde_json::from_slice(&bytes).unwrap()
}

fn decode_bin_hits(buf: &[u8]) -> Vec<Hit> {
    assert!(buf.len() >= size_of::<LumenBinHitsHeader>());
    let header: LumenBinHitsHeader =
        unsafe { ptr::read_unaligned(buf.as_ptr().cast::<LumenBinHitsHeader>()) };
    assert_eq!(header.magic, LUMEN_BIN_MAGIC);
    assert_eq!(header.version, LUMEN_BIN_VERSION);
    assert_eq!(header.flags, 0);
    assert!(buf.len() >= header.total_bytes as usize);

    let slice_str = |off: u32, len: u32| -> String {
        let start = off as usize;
        let end = start + len as usize;
        std::str::from_utf8(&buf[start..end]).unwrap().to_owned()
    };

    let mut hits = Vec::with_capacity(header.hit_count as usize);
    for i in 0..header.hit_count as usize {
        let rec_off = size_of::<LumenBinHitsHeader>() + i * size_of::<LumenBinHitRecord>();
        let rec: LumenBinHitRecord =
            unsafe { ptr::read_unaligned(buf.as_ptr().add(rec_off).cast::<LumenBinHitRecord>()) };
        let snippet = if (rec.flags & LUMEN_HIT_FLAG_HAS_SNIPPET) != 0 {
            Some(slice_str(rec.snippet_off, rec.snippet_len))
        } else {
            None
        };
        let document_stamp = if (rec.flags & LUMEN_HIT_FLAG_HAS_DOCUMENT_STAMP) != 0 {
            Some(slice_str(rec.document_stamp_off, rec.document_stamp_len))
        } else {
            None
        };
        let pdf_page = if (rec.flags & LUMEN_HIT_FLAG_HAS_PDF_PAGE) != 0 {
            Some(rec.pdf_page)
        } else {
            None
        };
        let score = if (rec.flags & LUMEN_HIT_FLAG_HAS_SCORE) != 0 {
            Some(rec.score)
        } else {
            None
        };
        let mtime = if (rec.flags & LUMEN_HIT_FLAG_HAS_MTIME) != 0 {
            Some(rec.mtime)
        } else {
            None
        };
        let size_bytes = if (rec.flags & LUMEN_HIT_FLAG_HAS_SIZE_BYTES) != 0 {
            Some(rec.size_bytes)
        } else {
            None
        };
        hits.push(Hit {
            path: slice_str(rec.path_off, rec.path_len),
            name: slice_str(rec.name_off, rec.name_len),
            kind: slice_str(rec.kind_off, rec.kind_len),
            availability: slice_str(rec.availability_off, rec.availability_len),
            matched_by: slice_str(rec.matched_by_off, rec.matched_by_len),
            snippet,
            document_stamp,
            pdf_page,
            score,
            mtime,
            size_bytes,
        });
    }
    hits
}

fn assert_hits_equal(lhs: &[Hit], rhs: &[Hit]) {
    assert_eq!(lhs.len(), rhs.len(), "hit count mismatch");
    for (idx, (a, b)) in lhs.iter().zip(rhs.iter()).enumerate() {
        assert_eq!(a.path, b.path, "hit[{idx}].path mismatch");
        assert_eq!(a.name, b.name, "hit[{idx}].name mismatch");
        assert_eq!(a.kind, b.kind, "hit[{idx}].kind mismatch");
        assert_eq!(
            a.availability, b.availability,
            "hit[{idx}].availability mismatch"
        );
        assert_eq!(a.matched_by, b.matched_by, "hit[{idx}].matched_by mismatch");
        assert_eq!(a.snippet, b.snippet, "hit[{idx}].snippet mismatch");
        assert_eq!(
            a.document_stamp, b.document_stamp,
            "hit[{idx}].document_stamp mismatch"
        );
        assert_eq!(a.pdf_page, b.pdf_page, "hit[{idx}].pdf_page mismatch");
        assert_eq!(a.score, b.score, "hit[{idx}].score mismatch");
        assert_eq!(a.mtime, b.mtime, "hit[{idx}].mtime mismatch");
        assert_eq!(a.size_bytes, b.size_bytes, "hit[{idx}].size_bytes mismatch");
    }
}

struct ControllableOpenAiServer {
    url: String,
    stop: Arc<AtomicBool>,
    fail_next: Arc<AtomicBool>,
    embed_requests: Arc<AtomicUsize>,
    probe_requests: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}

impl ControllableOpenAiServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let fail_next = Arc::new(AtomicBool::new(false));
        let embed_requests = Arc::new(AtomicUsize::new(0));
        let probe_requests = Arc::new(AtomicUsize::new(0));

        let stop_flag = stop.clone();
        let fail_flag = fail_next.clone();
        let req_counter = embed_requests.clone();
        let probe_counter = probe_requests.clone();

        let thread = thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                        let mut reader = BufReader::new(&mut stream);
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                            continue;
                        }
                        let mut content_len = 0usize;
                        loop {
                            let mut line = String::new();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                break;
                            }
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            if trimmed.is_empty() {
                                break;
                            }
                            if let Some((k, v)) = trimmed.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                        let mut body = vec![0u8; content_len];
                        if content_len > 0 {
                            let _ = reader.read_exact(&mut body);
                        }
                        drop(reader);

                        if fail_flag.swap(false, Ordering::AcqRel) {
                            let err_body = r#"{"error":{"message":"transient upstream overload"}}"#;
                            let resp = format!(
                                "HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                                err_body.len(),
                                err_body
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            let _ = stream.flush();
                            continue;
                        }

                        req_counter.fetch_add(1, Ordering::AcqRel);
                        let req: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
                        let inputs = req["input"]
                            .as_array()
                            .cloned()
                            .unwrap_or_else(|| vec![req["input"].clone()]);

                        // LocalOpenAiWorker::probe sends a short single probe string ("probe" or "lumen").
                        if inputs.len() == 1
                            && let Some(text) = inputs[0].as_str()
                            && (text == "probe" || text == "lumen" || text == "hello")
                        {
                            probe_counter.fetch_add(1, Ordering::AcqRel);
                        }

                        let data: Vec<_> = inputs
                            .iter()
                            .enumerate()
                            .map(|(i, value)| {
                                let text = value.as_str().unwrap_or("").to_ascii_lowercase();
                                let mut v = vec![0.0_f32; 16];
                                if text.contains("photovoltaic")
                                    || text.contains("briefing")
                                    || text == "solar"
                                    || text.contains("primary")
                                {
                                    // Strong semantic cluster on axis 0.
                                    v[0] = 1.0;
                                } else if text.contains("renewable")
                                    || text.contains("wind turbine")
                                {
                                    // Secondary semantic cluster on axis 1.
                                    v[1] = 1.0;
                                } else if text.contains("secondary") {
                                    v[0] = 0.8;
                                    v[1] = 0.6;
                                } else {
                                    // Orthogonal noise axis 3.
                                    v[3] = 1.0;
                                }
                                json!({"index": i, "embedding": v})
                            })
                            .collect();
                        let payload = json!({"data": data}).to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            url: format!("http://127.0.0.1:{port}/v1"),
            stop,
            fail_next,
            embed_requests,
            probe_requests,
            thread: Some(thread),
        }
    }
}

impl Drop for ControllableOpenAiServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn binary_search_and_recent_match_json_byte_for_byte_and_benchmark_speedup() {
    let fixture = Fixture::new("parity-bench");
    let root = fixture.0.join("corpus");
    fs::create_dir_all(root.join("nested")).unwrap();

    for i in 0..48 {
        fs::write(
            root.join(format!("quarterly-report-{i:02}.txt")),
            format!("Quarterly telemetry report #{i} containing benchmark needle alpha-{i}."),
        )
        .unwrap();
    }
    fs::write(
        root.join("nested/季度报告.txt"),
        "这是一份中文季度报告正文，包含关键检索词 benchmark needle。",
    )
    .unwrap();
    let deleted_later = root.join("quarterly-report-00.txt");

    let db = fixture.0.join("index.sqlite");
    lumen::scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            ..Scope::default()
        },
    )
    .unwrap();

    let c_db = cstr(db.to_str().unwrap());
    let handle = unsafe { lumen_session_open(c_db.as_ptr(), ptr::null()) };
    assert!(!handle.is_null());

    // Wait briefly so the background NameFast SoA index is warm for realistic benchmarking.
    thread::sleep(std::time::Duration::from_millis(80));

    let mut reuse_buf = vec![0u8; 64 * 1024];
    let mut required = 0usize;

    // 1. Exact parity on Name & Text modes (ASCII + CJK + check_access).
    for (query, mode, mode_str, limit) in [
        ("quarterly", LUMEN_MODE_NAME, "name", 20u32),
        ("季度报告", LUMEN_MODE_NAME, "name", 10u32),
        ("benchmark needle", LUMEN_MODE_TEXT, "text", 20u32),
        ("关键检索词", LUMEN_MODE_TEXT, "text", 10u32),
    ] {
        let json_req = cjson(&json!({
            "id": 1,
            "query": query,
            "mode": mode_str,
            "limit": limit,
            "check_access": false
        }));
        let json_reply =
            take_json_reply(unsafe { lumen_session_search_json(handle, json_req.as_ptr()) });
        let json_hits: Vec<Hit> = serde_json::from_value(json_reply["hits"].clone()).unwrap();
        assert!(!json_hits.is_empty(), "expected non-empty hits for {query}");

        let status = unsafe {
            lumen_session_search_bin(
                handle,
                query.as_ptr(),
                query.len(),
                mode,
                limit,
                false,
                reuse_buf.as_mut_ptr(),
                reuse_buf.len(),
                &mut required,
            )
        };
        assert_eq!(status, LUMEN_BIN_OK);
        let bin_hits = decode_bin_hits(&reuse_buf[..required]);
        assert_hits_equal(&bin_hits, &json_hits);
    }

    // 2. Verify unaligned destination buffer works without UB and matches identically.
    let unaligned_query = "quarterly";
    let status = unsafe {
        lumen_session_search_bin(
            handle,
            unaligned_query.as_ptr(),
            unaligned_query.len(),
            LUMEN_MODE_NAME,
            10,
            false,
            reuse_buf.as_mut_ptr().add(1),
            reuse_buf.len() - 1,
            &mut required,
        )
    };
    assert_eq!(status, LUMEN_BIN_OK);
    let unaligned_hits = decode_bin_hits(&reuse_buf[1..1 + required]);
    assert_eq!(unaligned_hits.len(), 10);

    // 3. Verify check_access=true drops deleted file identically in binary & JSON paths.
    fs::remove_file(&deleted_later).unwrap();
    let checked_json = take_json_reply(unsafe {
        lumen_session_search_json(
            handle,
            cjson(&json!({"id": 2, "query": "quarterly-report-0", "mode": "name", "limit": 5, "check_access": true})).as_ptr(),
        )
    });
    let checked_json_hits: Vec<Hit> = serde_json::from_value(checked_json["hits"].clone()).unwrap();
    let status = unsafe {
        lumen_session_search_bin(
            handle,
            b"quarterly-report-0".as_ptr(),
            b"quarterly-report-0".len(),
            LUMEN_MODE_NAME,
            5,
            true,
            reuse_buf.as_mut_ptr(),
            reuse_buf.len(),
            &mut required,
        )
    };
    assert_eq!(status, LUMEN_BIN_OK);
    let checked_bin_hits = decode_bin_hits(&reuse_buf[..required]);
    assert_hits_equal(&checked_bin_hits, &checked_json_hits);
    assert!(
        !checked_bin_hits
            .iter()
            .any(|h| h.name == "quarterly-report-00.txt")
    );

    // 4. Verify lumen_session_recent_bin matches lumen_session_recent_json identically.
    let recent_json = take_json_reply(unsafe {
        lumen_session_recent_json(
            handle,
            cjson(&json!({"id": 3, "limit": 8, "check_access": true})).as_ptr(),
        )
    });
    let recent_json_hits: Vec<Hit> = serde_json::from_value(recent_json["hits"].clone()).unwrap();
    let status = unsafe {
        lumen_session_recent_bin(
            handle,
            8,
            true,
            reuse_buf.as_mut_ptr(),
            reuse_buf.len(),
            &mut required,
        )
    };
    assert_eq!(status, LUMEN_BIN_OK);
    let recent_bin_hits = decode_bin_hits(&reuse_buf[..required]);
    assert_hits_equal(&recent_bin_hits, &recent_json_hits);

    // 5. Latency benchmark: binary zero-JSON hot path vs JSON+CString marshaling.
    // Interleave rounds in alternating order and compare medians so a transient
    // CPU spike on a shared CI runner cannot skew one side of a single block.
    const ROUNDS: usize = 9;
    const ITERS_PER_ROUND: usize = 50;
    let bench_query = "quarterly";
    // Warm up both paths.
    for _ in 0..20 {
        let req = cjson(&json!({"id": 99, "query": bench_query, "mode": "name", "limit": 20}));
        let _ = take_json_reply(unsafe { lumen_session_search_json(handle, req.as_ptr()) });
        let st = unsafe {
            lumen_session_search_bin(
                handle,
                bench_query.as_ptr(),
                bench_query.len(),
                LUMEN_MODE_NAME,
                20,
                false,
                reuse_buf.as_mut_ptr(),
                reuse_buf.len(),
                &mut required,
            )
        };
        assert_eq!(st, LUMEN_BIN_OK);
    }

    let mut json_rounds = Vec::with_capacity(ROUNDS);
    let mut bin_rounds = Vec::with_capacity(ROUNDS);
    let mut json_total_hits = 0usize;
    let mut bin_total_hits = 0usize;
    for round in 0..ROUNDS {
        let run_json = |total_hits: &mut usize| -> Duration {
            let t = Instant::now();
            for i in 0..ITERS_PER_ROUND {
                let id = round * ITERS_PER_ROUND + i;
                let req =
                    cjson(&json!({"id": id, "query": bench_query, "mode": "name", "limit": 20}));
                let parsed =
                    take_json_reply(unsafe { lumen_session_search_json(handle, req.as_ptr()) });
                *total_hits += parsed["hits"].as_array().unwrap().len();
            }
            t.elapsed()
        };
        let run_bin = |buf: &mut [u8], req_out: &mut usize, total_hits: &mut usize| -> Duration {
            let t = Instant::now();
            for _ in 0..ITERS_PER_ROUND {
                let st = unsafe {
                    lumen_session_search_bin(
                        handle,
                        bench_query.as_ptr(),
                        bench_query.len(),
                        LUMEN_MODE_NAME,
                        20,
                        false,
                        buf.as_mut_ptr(),
                        buf.len(),
                        req_out,
                    )
                };
                assert_eq!(st, LUMEN_BIN_OK);
                let header: LumenBinHitsHeader =
                    unsafe { ptr::read_unaligned(buf.as_ptr().cast::<LumenBinHitsHeader>()) };
                *total_hits += header.hit_count as usize;
            }
            t.elapsed()
        };
        if round % 2 == 0 {
            json_rounds.push(run_json(&mut json_total_hits));
            bin_rounds.push(run_bin(&mut reuse_buf, &mut required, &mut bin_total_hits));
        } else {
            bin_rounds.push(run_bin(&mut reuse_buf, &mut required, &mut bin_total_hits));
            json_rounds.push(run_json(&mut json_total_hits));
        }
    }

    assert_eq!(json_total_hits, bin_total_hits);
    json_rounds.sort();
    bin_rounds.sort();
    let json_median = json_rounds[ROUNDS / 2];
    let bin_median = bin_rounds[ROUNDS / 2];
    let speedup = json_median.as_secs_f64() / bin_median.as_secs_f64().max(1e-9);
    eprintln!(
        "[ffi_binary_perf] {ROUNDS}x{ITERS_PER_ROUND} search(limit=20) median: json={:.2}ms bin={:.2}ms speedup={:.2}x",
        json_median.as_secs_f64() * 1000.0,
        bin_median.as_secs_f64() * 1000.0,
        speedup
    );
    assert!(
        bin_median < json_median,
        "expected binary FFI hot path median ({bin_median:?}) to beat JSON+CString median ({json_median:?})"
    );

    unsafe { lumen_session_close(handle) };
}

#[test]
fn binary_ffi_undersized_buffer_utf8_nul_invalid_args_and_panic_safety() {
    let fixture = Fixture::new("edge-cases");
    let root = fixture.0.join("corpus");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("alpha-note.txt"), "hello world").unwrap();
    let db = fixture.0.join("index.sqlite");
    lumen::scan(
        &db,
        &Scope {
            roots: vec![root],
            documents: true,
            ..Scope::default()
        },
    )
    .unwrap();

    let c_db = cstr(db.to_str().unwrap());
    let handle = unsafe { lumen_session_open(c_db.as_ptr(), ptr::null()) };
    assert!(!handle.is_null());

    let mut required = 0usize;

    // 1. Undersized buffer retry protocol (NULL -> required-1 -> exact required).
    let query = b"alpha";
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                query.as_ptr(),
                query.len(),
                LUMEN_MODE_NAME,
                10,
                false,
                ptr::null_mut(),
                0,
                &mut required,
            )
        },
        LUMEN_BIN_ERR_BUFFER_SMALL
    );
    assert!(required > size_of::<LumenBinHitsHeader>() + size_of::<LumenBinHitRecord>());

    let mut small_buf = vec![0xAAu8; required - 1];
    let mut required2 = 0usize;
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                query.as_ptr(),
                query.len(),
                LUMEN_MODE_NAME,
                10,
                false,
                small_buf.as_mut_ptr(),
                small_buf.len(),
                &mut required2,
            )
        },
        LUMEN_BIN_ERR_BUFFER_SMALL
    );
    assert_eq!(required2, required);
    // Undersized buffer must remain untouched.
    assert!(small_buf.iter().all(|&b| b == 0xAA));

    let mut exact_buf = vec![0u8; required];
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                query.as_ptr(),
                query.len(),
                LUMEN_MODE_NAME,
                10,
                false,
                exact_buf.as_mut_ptr(),
                exact_buf.len(),
                &mut required2,
            )
        },
        LUMEN_BIN_OK
    );
    assert_eq!(required2, required);
    let hits = decode_bin_hits(&exact_buf);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "alpha-note.txt");

    // 2. Recent binary undersized buffer retry.
    assert_eq!(
        unsafe { lumen_session_recent_bin(handle, 5, false, ptr::null_mut(), 0, &mut required) },
        LUMEN_BIN_ERR_BUFFER_SMALL
    );
    assert!(required >= size_of::<LumenBinHitsHeader>());
    let mut recent_buf = vec![0u8; required];
    assert_eq!(
        unsafe {
            lumen_session_recent_bin(
                handle,
                5,
                false,
                recent_buf.as_mut_ptr(),
                recent_buf.len(),
                &mut required2,
            )
        },
        LUMEN_BIN_OK
    );
    assert_eq!(decode_bin_hits(&recent_buf).len(), 1);

    // 3. Embedded NUL is rejected cleanly as invalid arg; empty slice returns 0 hits.
    let nul_query = b"alpha\0beta";
    let mut buf = vec![0u8; 4096];
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                nul_query.as_ptr(),
                nul_query.len(),
                LUMEN_MODE_NAME,
                10,
                false,
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
            )
        },
        LUMEN_BIN_ERR_INVALID_ARG
    );
    assert_eq!(required, 0);

    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                ptr::null(),
                0,
                LUMEN_MODE_NAME,
                0,
                false,
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
            )
        },
        LUMEN_BIN_OK
    );
    assert!(decode_bin_hits(&buf[..required]).is_empty());

    // 4. Invalid arguments (null handle, invalid UTF-8, null ptr with len > 0, invalid mode).
    let invalid_utf8 = [0xffu8, 0xfe];
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                ptr::null_mut(),
                query.as_ptr(),
                query.len(),
                LUMEN_MODE_NAME,
                10,
                false,
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
            )
        },
        LUMEN_BIN_ERR_INVALID_ARG
    );
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                invalid_utf8.as_ptr(),
                invalid_utf8.len(),
                LUMEN_MODE_NAME,
                10,
                false,
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
            )
        },
        LUMEN_BIN_ERR_INVALID_ARG
    );
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                ptr::null(),
                4,
                LUMEN_MODE_NAME,
                10,
                false,
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
            )
        },
        LUMEN_BIN_ERR_INVALID_ARG
    );
    assert_eq!(
        unsafe {
            lumen_session_search_bin(
                handle,
                query.as_ptr(),
                query.len(),
                99,
                10,
                false,
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
            )
        },
        LUMEN_BIN_ERR_INVALID_ARG
    );
    assert_eq!(
        unsafe {
            lumen_session_recent_bin(
                ptr::null_mut(),
                5,
                false,
                buf.as_mut_ptr(),
                buf.len(),
                &mut required,
            )
        },
        LUMEN_BIN_ERR_INVALID_ARG
    );

    unsafe { lumen_session_close(handle) };
}

#[test]
fn session_handle_split_locks_allow_concurrent_search_and_aux_ops() {
    let fixture = Fixture::new("split-lock");
    let root = fixture.0.join("corpus");
    fs::create_dir(&root).unwrap();
    let doc_path = root.join("concurrent-doc.txt");
    fs::write(&doc_path, "Concurrent snapshot test needle paragraph.").unwrap();
    let db = fixture.0.join("index.sqlite");
    lumen::scan(
        &db,
        &Scope {
            roots: vec![root],
            documents: true,
            ..Scope::default()
        },
    )
    .unwrap();

    let c_db = cstr(db.to_str().unwrap());
    let handle = unsafe { lumen_session_open(c_db.as_ptr(), ptr::null()) };
    assert!(!handle.is_null());
    let raw_addr = handle as usize;
    let doc_path_str = doc_path.to_str().unwrap().to_owned();

    let t_search = thread::spawn(move || {
        let h = raw_addr as *mut LumenSessionHandle;
        let mut buf = vec![0u8; 16 * 1024];
        let mut req = 0usize;
        for _ in 0..80 {
            let st = unsafe {
                lumen_session_search_bin(
                    h,
                    b"concurrent".as_ptr(),
                    b"concurrent".len(),
                    LUMEN_MODE_NAME,
                    10,
                    false,
                    buf.as_mut_ptr(),
                    buf.len(),
                    &mut req,
                )
            };
            assert_eq!(st, LUMEN_BIN_OK);
            assert_eq!(decode_bin_hits(&buf[..req]).len(), 1);
        }
    });

    let t_aux = thread::spawn(move || {
        let h = raw_addr as *mut LumenSessionHandle;
        let status_req = cjson(&json!({"id": 10, "include_scope": true}));
        let excerpt_req = cjson(&json!({"id": 11, "path": doc_path_str, "query": "needle"}));
        let validate_req = cjson(&json!({
            "id": 12,
            "hits": [{
                "path": doc_path_str,
                "kind": "file",
                "availability": "local",
                "matched_by": "name"
            }]
        }));
        for _ in 0..80 {
            let s = take_json_reply(unsafe { lumen_session_status_json(h, status_req.as_ptr()) });
            assert_eq!(s["status"]["items"], json!(2));
            let e = take_json_reply(unsafe { lumen_session_excerpt_json(h, excerpt_req.as_ptr()) });
            assert!(e["context"].as_str().unwrap().contains("needle"));
            let v =
                take_json_reply(unsafe { lumen_session_validate_json(h, validate_req.as_ptr()) });
            assert_eq!(v["valid"], json!([true]));
        }
    });

    t_search.join().unwrap();
    t_aux.join().unwrap();
    unsafe { lumen_session_close(handle) };
}

#[test]
fn semantic_handle_preserves_warm_session_across_transient_errors() {
    let fixture = Fixture::new("warm-semantic");
    let root = fixture.0.join("corpus");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("primary-energy.txt"), "primary solar report").unwrap();
    fs::write(root.join("secondary-energy.txt"), "secondary wind report").unwrap();
    fs::write(root.join("noise.txt"), "unrelated catalog memo").unwrap();

    let db = fixture.0.join("index.sqlite");
    lumen::scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    lumen::index_content(&db, 16).unwrap();

    let server = ControllableOpenAiServer::start();
    let cfg = LocalOpenAiConfig {
        url: server.url.clone(),
        model: "bge-m3".into(),
        allow_lan_http: false,
    };
    assert_eq!(
        lumen::embed_local_openai_batch(&db, &cfg, 16)
            .unwrap()
            .new_embeddings,
        3
    );

    let c_db = cstr(db.to_str().unwrap());
    let handle = unsafe {
        lumen_semantic_open_json(
            c_db.as_ptr(),
            cjson(&json!({
                "gemma_home": fixture.0.join("absent-gemma"),
                "openai_url": server.url,
                "openai_model": "bge-m3"
            }))
            .as_ptr(),
        )
    };
    assert!(!handle.is_null());

    // Query #1 warms the session + QuantizedMatrixCache.
    let r1 = take_json_reply(unsafe {
        lumen_semantic_search_json(
            handle,
            cjson(&json!({"id": 1, "query": "primary", "mode": "semantic", "limit": 2})).as_ptr(),
        )
    });
    assert_eq!(r1["hits"][0]["name"], json!("primary-energy.txt"));
    let probes_after_warm = server.probe_requests.load(Ordering::Acquire);
    let reqs_after_warm = server.embed_requests.load(Ordering::Acquire);

    // Inject transient HTTP 503 failure on Query #2.
    server.fail_next.store(true, Ordering::Release);
    let r2 = take_json_reply(unsafe {
        lumen_semantic_search_json(
            handle,
            cjson(&json!({"id": 2, "query": "primary", "mode": "semantic", "limit": 2})).as_ptr(),
        )
    });
    assert_eq!(r2["id"], json!(2));
    assert!(
        r2["error"].is_string(),
        "expected transient 503 error reply, got {r2}"
    );

    // Query #3 must succeed immediately WITHOUT reopening/re-probing the warm session!
    let r3 = take_json_reply(unsafe {
        lumen_semantic_search_json(
            handle,
            cjson(&json!({"id": 3, "query": "primary", "mode": "semantic", "limit": 2})).as_ptr(),
        )
    });
    assert_eq!(r3["hits"][0]["name"], json!("primary-energy.txt"));
    assert_eq!(
        server.probe_requests.load(Ordering::Acquire),
        probes_after_warm,
        "transient HTTP 503 must not tear down or re-probe the warm semantic handle"
    );
    assert_eq!(
        server.embed_requests.load(Ordering::Acquire),
        reqs_after_warm + 1,
        "expected exactly 1 query embedding call (no reopen probe) after transient error"
    );

    // Trim check confirms warm handle is intact and not corrupted.
    assert_eq!(unsafe { lumen_semantic_trim_idle(handle, 3600) }, 0);
    unsafe { lumen_semantic_close(handle) };
}

#[test]
fn mode_all_hybrid_rrf_surfaces_semantic_hits_while_keeping_exact_filename_first() {
    let fixture = Fixture::new("mode-all-rrf");
    let root = fixture.0.join("corpus");
    fs::create_dir(&root).unwrap();

    // 1. Exact filename stem match for query "solar" (orthogonal body so it's lexical-only).
    fs::write(root.join("solar.txt"), "table of contents placeholder").unwrap();
    // 2. Dual-evidence hit: matches lexical "solar" AND dense semantic vector ("briefing").
    fs::write(
        root.join("solar-briefing.txt"),
        "executive solar briefing analysis",
    )
    .unwrap();
    // 3. Lexical-only name hits filling limit=4 without semantic.
    fs::write(root.join("solar-notes-a.txt"), "meeting minutes a").unwrap();
    fs::write(root.join("solar-notes-b.txt"), "meeting minutes b").unwrap();
    fs::write(root.join("solar-notes-c.txt"), "meeting minutes c").unwrap();
    // 4. Pure semantic hit: does NOT contain "solar" in filename or body!
    fs::write(
        root.join("photovoltaic-grid.txt"),
        "photovoltaic panel storage architecture",
    )
    .unwrap();

    let db = fixture.0.join("index.sqlite");
    lumen::scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root]),
            ..Scope::default()
        },
    )
    .unwrap();
    lumen::index_content(&db, 32).unwrap();

    let server = ControllableOpenAiServer::start();
    let cfg = LocalOpenAiConfig {
        url: server.url.clone(),
        model: "bge-m3".into(),
        allow_lan_http: false,
    };
    assert_eq!(
        lumen::embed_local_openai_batch(&db, &cfg, 32)
            .unwrap()
            .new_embeddings,
        6
    );

    let conn = lumen::open_read(&db).unwrap();

    // Lexical-only Mode::All (model=None) fills limit=4 with solar* filenames and misses photovoltaic-grid.txt.
    let lex_only = lumen::search_with_backend(&conn, "solar", Mode::All, 4, None).unwrap();
    let lex_names: Vec<&str> = lex_only.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(lex_names.len(), 4);
    assert_eq!(lex_names[0], "solar.txt");
    assert!(!lex_names.contains(&"photovoltaic-grid.txt"));

    // Hybrid Mode::All with active semantic model fuses lexical + dense semantic via RRF:
    // - Exact filename match `solar.txt` stays pinned #1!
    // - Dual-evidence `solar-briefing.txt` gets RRF dual boost!
    // - Pure semantic `photovoltaic-grid.txt` is surfaced even though lexical already had >= 4 hits!
    let hybrid = lumen::search_with_backend(
        &conn,
        "solar",
        Mode::All,
        4,
        Some(ModelBackend::LocalOpenAi(&cfg)),
    )
    .unwrap();
    let hybrid_names: Vec<&str> = hybrid.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(hybrid_names.len(), 4, "hybrid hits: {hybrid_names:?}");
    assert_eq!(
        hybrid_names[0], "solar.txt",
        "exact filename match must stay #1: {hybrid_names:?}"
    );
    assert_eq!(
        hybrid_names[1], "solar-briefing.txt",
        "dual lexical+semantic hit must boost to #2 behind exact filename: {hybrid_names:?}"
    );
    assert!(
        hybrid_names.contains(&"photovoltaic-grid.txt"),
        "strong semantic hit must surface alongside lexical hits: {hybrid_names:?}"
    );

    // Explicit filter query (`.md`) disables semantic retrieval (`INV-22`).
    let filtered = lumen::search_with_backend(
        &conn,
        "solar .md",
        Mode::All,
        4,
        Some(ModelBackend::LocalOpenAi(&cfg)),
    )
    .unwrap();
    assert!(filtered.is_empty());
}

#[test]
fn domain_preview_ffi_and_safe_xlsx_roundtrip() {
    // 1. Workspace crate re-exports are directly usable on `lumen`.
    assert!(lumen::net::is_loopback_base_url("http://127.0.0.1:8080/v1"));
    assert_eq!(
        lumen::domain::calc::evaluate("2 + 3 * 4")
            .unwrap()
            .copy_value,
        "14"
    );
    assert!(lumen::preview::escape_html("<b>").contains("&lt;b&gt;"));

    // 2. lumen_domain_calc_json
    let calc_arith = take_json_reply(unsafe {
        lumen_domain_calc_json(cjson(&json!({"query": "2 + 3 * 4"})).as_ptr())
    });
    assert_eq!(calc_arith["result"]["copy_value"], json!("14"));

    let calc_fx = take_json_reply(unsafe {
        lumen_domain_calc_json(
            cjson(&json!({
                "query": "100 usd to cny",
                "options": {
                    "default_target_currency": "CNY",
                    "secondary_target_currency": "USD",
                    "prefer_chinese": true
                }
            }))
            .as_ptr(),
        )
    });
    assert!(
        calc_fx["result"]["display"]
            .as_str()
            .unwrap()
            .contains("724")
    );

    let calc_none = take_json_reply(unsafe {
        lumen_domain_calc_json(cjson(&json!({"query": "hello world"})).as_ptr())
    });
    assert!(calc_none["result"].is_null());

    // 3. lumen_domain_snippet_expand_json (single-pass non-recursive)
    let expanded = take_json_reply(unsafe {
        lumen_domain_snippet_expand_json(
            cjson(&json!({
                "template": "Date={{date}} Time={{time}} Clip={{clipboard}}",
                "clipboard": "literal {{date}} token",
                "now": {"year": 2026, "month": 12, "day": 8, "hour": 9, "minute": 5}
            }))
            .as_ptr(),
        )
    });
    assert_eq!(
        expanded["result"]["expanded"],
        json!("Date=2026-12-08 Time=09:05 Clip=literal {{date}} token")
    );
    assert_eq!(expanded["result"]["has_variables"], json!(true));

    // 4. lumen_domain_window_layout_json (parse_command + placement + auto_tile)
    let parsed_cmd = take_json_reply(unsafe {
        lumen_domain_window_layout_json(
            cjson(&json!({
                "op": "parse_command",
                "query": "win 21"
            }))
            .as_ptr(),
        )
    });
    assert_eq!(
        parsed_cmd["result"]["command"]["kind"],
        json!("auto-tile-ratio")
    );

    let displays = json!([{
        "frame": {"x": 0.0, "y": 0.0, "width": 1920.0, "height": 1080.0},
        "visible_frame": {"x": 0.0, "y": 0.0, "width": 1920.0, "height": 1040.0}
    }]);
    let placed = take_json_reply(unsafe {
        lumen_domain_window_layout_json(
            cjson(&json!({
                "op": "placement",
                "displays": displays,
                "query": "win left",
                "current": {"x": 100.0, "y": 100.0, "width": 800.0, "height": 600.0}
            }))
            .as_ptr(),
        )
    });
    assert_eq!(placed["result"]["rect"]["width"], json!(960.0));
    assert_eq!(placed["result"]["rect"]["height"], json!(1040.0));

    let tiled = take_json_reply(unsafe {
        lumen_domain_window_layout_json(
            cjson(&json!({
                "op": "auto_tile",
                "displays": displays,
                "window_count": 2,
                "display_index": 0,
                "ratio": "2:1"
            }))
            .as_ptr(),
        )
    });
    let cells = tiled["result"]["cells"].as_array().unwrap();
    assert_eq!(cells.len(), 2);
    assert_eq!(cells[0]["width"], json!(1280.0));
    assert_eq!(cells[1]["width"], json!(640.0));

    // 5. lumen_domain_update_verify_json (fail-closed null cb, false cb, valid cb, anti-rollback)
    let payload_json = json!({
        "version": "0.10.0",
        "build": "100",
        "channel": "stable",
        "platform": "macos-arm64",
        "seq": 10,
        "published_at": "2026-12-08T12:00:00Z",
        "url": "https://github.com/lumen-search/lumen/releases/download/v0.10.0/Lumen.dmg",
        "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "size": 1024000,
        "notes": "Thunderbolt Wave 2",
        "delta_patches": []
    });
    let payload_b64 = lumen::domain::crypto::base64_encode(payload_json.to_string().as_bytes());
    let sig_b64 = lumen::domain::crypto::base64_encode(&[0x42u8; 64]);
    let envelope = json!({
        "schema_version": 1,
        "payload_b64": payload_b64,
        "sig_p256_b64": sig_b64
    });
    let state = json!({
        "current_version": "0.9.0",
        "current_build": "90",
        "installed_sha256": null,
        "last_accepted_seq": 5,
        "channel": "stable",
        "expected_platform": "macos-arm64",
        "allow_loopback_urls": false
    });
    let verify_req = cjson(&json!({"envelope": envelope, "state": state}));

    // Fail-closed when callback is NULL.
    let no_cb = take_json_reply(unsafe {
        lumen_domain_update_verify_json(verify_req.as_ptr(), None, ptr::null_mut())
    });
    assert!(no_cb["error"].is_string());

    unsafe extern "C" fn reject_cb(
        _p: *const u8,
        _plen: usize,
        _s: *const u8,
        _slen: usize,
        _ctx: *mut c_void,
    ) -> bool {
        false
    }
    unsafe extern "C" fn accept_cb(
        p: *const u8,
        plen: usize,
        s: *const u8,
        slen: usize,
        _ctx: *mut c_void,
    ) -> bool {
        !p.is_null() && plen > 0 && !s.is_null() && slen == 64
    }

    let rejected = take_json_reply(unsafe {
        lumen_domain_update_verify_json(verify_req.as_ptr(), Some(reject_cb), ptr::null_mut())
    });
    assert!(rejected["error"].is_string());

    let accepted = take_json_reply(unsafe {
        lumen_domain_update_verify_json(verify_req.as_ptr(), Some(accept_cb), ptr::null_mut())
    });
    assert_eq!(
        accepted["result"]["Available"]["payload"]["version"],
        json!("0.10.0")
    );

    // Anti-rollback violation rejected even with valid signature.
    let rollback_req = cjson(&json!({
        "envelope": envelope,
        "state": {
            "current_version": "0.9.0",
            "current_build": "90",
            "installed_sha256": null,
            "last_accepted_seq": 99,
            "channel": "stable",
            "expected_platform": "macos-arm64",
            "allow_loopback_urls": false
        }
    }));
    let rollback = take_json_reply(unsafe {
        lumen_domain_update_verify_json(rollback_req.as_ptr(), Some(accept_cb), ptr::null_mut())
    });
    assert!(
        rollback["error"]
            .as_str()
            .unwrap()
            .contains("anti-rollback")
    );

    // 6. lumen_preview_markdown_html_json
    let md_reply = take_json_reply(unsafe {
        lumen_preview_markdown_html_json(cjson(&json!({
            "markdown": "# Title\n\nline1\\\nline2\n\n![remote](https://example.com/a.png)\n![local](pic.png)",
            "image_map": {"pic.png": "lumen-local://pic.png"},
            "include_ast": true
        }))
        .as_ptr())
    });
    let md_html = md_reply["result"]["html"].as_str().unwrap();
    assert!(md_html.contains("<h1"));
    assert!(md_html.contains("<br>"));
    assert!(md_html.contains("lumen-remote-badge"));
    assert!(md_html.contains("lumen-local://pic.png"));
    assert!(md_reply["result"]["blocks"].is_array());

    // 7. lumen_preview_sanitize_html_json (fragment + standalone_csp)
    let frag =
        take_json_reply(unsafe {
            lumen_preview_sanitize_html_json(cjson(&json!({
            "html": "<p>Safe</p><script>alert(1)</script><img src=\"https://evil.test/x.png\">",
            "mode": "fragment"
        }))
        .as_ptr())
        });
    let frag_html = frag["result"]["html"].as_str().unwrap();
    assert!(frag_html.contains("<p>Safe</p>"));
    assert!(!frag_html.contains("<script"));
    assert!(!frag_html.contains("evil.test"));

    let csp = take_json_reply(unsafe {
        lumen_preview_sanitize_html_json(cjson(&json!({
            "html": "<html><head><meta http-equiv=\"refresh\" content=\"0;url=https://evil.test\"></head><body><p>Doc</p></body></html>",
            "mode": "standalone_csp"
        }))
        .as_ptr())
    });
    let csp_html = csp["result"]["html"].as_str().unwrap();
    assert!(!csp_html.to_ascii_lowercase().contains("refresh"));
    assert!(csp_html.contains("Content-Security-Policy"));

    // 8. Safe Rust `lumen::preview_xlsx_json` matches C FFI `lumen_preview_xlsx_json` identically.
    assert!(lumen::preview_xlsx_json(&[]).is_none());
    assert!(lumen::preview_xlsx_json(b"not-a-zip").is_none());

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in [
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                             xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                     <sheets><sheet name="Summary" sheetId="1" r:id="rId1"/></sheets>
                   </workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                     <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
                   </Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                     <sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>KPI</t></is></c><c r="B1"><v>99</v></c></row></sheetData>
                   </worksheet>"#,
            ),
        ] {
            zip.start_file(name, options).unwrap();
            zip.write_all(content.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }
    let xlsx_bytes = cursor.into_inner();
    let safe_json: Value =
        serde_json::from_str(&lumen::preview_xlsx_json(&xlsx_bytes).unwrap()).unwrap();
    let ffi_json =
        take_json_reply(unsafe { lumen_preview_xlsx_json(xlsx_bytes.as_ptr(), xlsx_bytes.len()) });
    assert_eq!(safe_json, ffi_json);
    assert_eq!(
        safe_json,
        json!({"sheets":[{"name":"Summary","rows":[["KPI","99"]],"truncated":false}]})
    );
}
