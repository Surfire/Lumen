//! Regression suite for performance, battery power policy, E-core QoS,
//! O(1) semantic coverage, semantic budget decoupling, and fast image coverage.

use lumen::{
    ContentFilter, IMAGE_MODEL_ID, LocalOpenAiConfig, Mode, Scope, apply_content_scope_with_filter,
    embed_local_openai_batch, gemma_coverage, image_coverage, image_status, index_content,
    local_openai_coverage, open_read, rag::perf_support::chunk_ranges, scan, search,
};
use rusqlite::{Connection, params};
use serde_json::json;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!(
            "lumen-perf-power-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct MockOpenAiServer {
    url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockOpenAiServer {
    fn start(dims: usize, poison_token: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut reader = BufReader::new(&mut stream);
                        let mut req_line = String::new();
                        if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                            continue;
                        }
                        let mut content_len = 0usize;
                        loop {
                            let mut line = String::new();
                            reader.read_line(&mut line).unwrap();
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            if trimmed.is_empty() {
                                break;
                            }
                            if let Some((k, v)) = trimmed.split_once(':')
                                && k.trim().eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap();
                            }
                        }
                        let mut body = vec![0_u8; content_len];
                        if content_len > 0 {
                            reader.read_exact(&mut body).unwrap();
                        }
                        let _ = reader;
                        let req: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let inputs = req["input"].as_array().unwrap();
                        if !poison_token.is_empty()
                            && inputs
                                .iter()
                                .any(|v| v.as_str().is_some_and(|s| s.contains(poison_token)))
                        {
                            let err = r#"{"error":{"message":"input is too large to process"}}"#;
                            let resp = format!(
                                "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                err.len(),
                                err
                            );
                            stream.write_all(resp.as_bytes()).unwrap();
                            let _ = stream.flush();
                            continue;
                        }
                        let data: Vec<_> = (0..inputs.len())
                            .map(|i| {
                                let mut vec = vec![0.0_f32; dims];
                                vec[0] = 1.0;
                                json!({"index": i, "embedding": vec})
                            })
                            .collect();
                        let payload = json!({"data": data}).to_string();
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        stream.write_all(resp.as_bytes()).unwrap();
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}/v1"),
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockOpenAiServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[test]
fn o1_semantic_coverage_tracks_vectors_skipped_and_availability_transitions() {
    let dir = TempDirGuard::new("o1-sem-cov");
    let docs = dir.0.join("docs");
    fs::create_dir_all(&docs).unwrap();
    fs::write(
        docs.join("alpha.md"),
        "Quarterly solar production metrics and panel diagnostics.",
    )
    .unwrap();
    fs::write(
        docs.join("beta.txt"),
        "Battery conservation thermal envelope documentation.",
    )
    .unwrap();
    fs::write(
        docs.join("poison.txt"),
        "UNENCODABLE_POISON_PAYLOAD triggers skipped count tracking.",
    )
    .unwrap();

    let db = dir.0.join("index.sqlite");
    scan(
        &db,
        &Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let server = MockOpenAiServer::start(16, "UNENCODABLE_POISON_PAYLOAD");
    let cfg = LocalOpenAiConfig {
        url: server.url.clone(),
        model: "perf-test-embed".into(),
        allow_lan_http: false,
    };
    let model_id = "openai-local:perf-test-embed@16";

    let batch = embed_local_openai_batch(&db, &cfg, 16).unwrap();
    assert_eq!(batch.new_embeddings, 2);
    assert_eq!(batch.skipped_chunks, 1);
    assert!(!batch.has_more);

    let reader = open_read(&db).unwrap();
    let cov = local_openai_coverage(&reader, model_id, 16).unwrap();
    assert_eq!(cov.embedded_chunks, 2);
    assert_eq!(cov.skipped_chunks, 1);
    assert!(!cov.pending);

    // Verify `semantic_vector_count` directly carries both vectors and skipped and uses O(1) PK lookup.
    let raw_counts: (i64, i64) = reader
        .query_row(
            "SELECT vectors, skipped FROM semantic_vector_count WHERE model=?1",
            [model_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(raw_counts, (2, 1));
    let plan: String = reader
        .query_row(
            "EXPLAIN QUERY PLAN SELECT vectors, skipped FROM semantic_vector_count WHERE model=?1",
            [model_id],
            |r| r.get(3),
        )
        .unwrap();
    assert!(
        plan.contains("SEARCH semantic_vector_count USING PRIMARY KEY (model=?)"),
        "expected O(1) PK lookup on semantic_vector_count, got: {plan}"
    );
    drop(reader);

    // Flipping alpha.md unverified -> local keeps O(1) count synchronized without scanning semantic_vector.
    let writer = Connection::open(&db).unwrap();
    writer
        .execute(
            "UPDATE item SET availability='unverified' WHERE display='alpha.md'",
            [],
        )
        .unwrap();
    let reader = open_read(&db).unwrap();
    let cov_unv = local_openai_coverage(&reader, model_id, 16).unwrap();
    assert_eq!((cov_unv.embedded_chunks, cov_unv.skipped_chunks), (1, 1));
    drop(reader);

    writer
        .execute(
            "UPDATE item SET availability='local' WHERE display='alpha.md'",
            [],
        )
        .unwrap();
    let reader = open_read(&db).unwrap();
    let cov_restored = local_openai_coverage(&reader, model_id, 16).unwrap();
    assert_eq!(
        (cov_restored.embedded_chunks, cov_restored.skipped_chunks),
        (2, 1)
    );
    drop(reader);

    // Legacy read-only catalog with >1024 vectors in 2-column `semantic_vector_count` stays O(1).
    writer
        .execute_batch(
            "DROP TRIGGER IF EXISTS semantic_versioned_chunk_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_inserted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_skipped_inserted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_skipped_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_vector_updated;
             DROP TRIGGER IF EXISTS semantic_versioned_item_availability_left;
             DROP TRIGGER IF EXISTS semantic_versioned_item_availability_entered;
             DROP TRIGGER IF EXISTS semantic_versioned_item_deleted;
             DROP TRIGGER IF EXISTS semantic_versioned_doc_state_inserted;
             DROP TRIGGER IF EXISTS semantic_versioned_doc_state_deleted;
             DROP TABLE semantic_vector_count;
             CREATE TABLE semantic_vector_count(model TEXT PRIMARY KEY, vectors INTEGER NOT NULL CHECK(vectors>=0)) WITHOUT ROWID;",
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO semantic_vector_count(model, vectors) VALUES(?1, 5000)",
            [model_id],
        )
        .unwrap();
    drop(writer);

    let reader = open_read(&db).unwrap();
    let legacy_large = local_openai_coverage(&reader, model_id, 16).unwrap();
    assert_eq!(legacy_large.embedded_chunks, 5000);
    assert_eq!(legacy_large.skipped_chunks, 0);
}

#[test]
fn semantic_budget_decouples_code_and_structured_data_while_keeping_fts5_lexical_search() {
    let dir = TempDirGuard::new("budget-decouple");
    let workspace = dir.0.join("workspace");
    fs::create_dir_all(&workspace).unwrap();

    // Natural-language documents (eligible for BOTH FTS5 and semantic vectors).
    fs::write(
        workspace.join("architecture.md"),
        "UniqueProseMarkdownToken explains the distributed consensus design.",
    )
    .unwrap();
    fs::write(
        workspace.join("notes.txt"),
        "UniqueProseTextToken summarizes meeting action items.",
    )
    .unwrap();

    // Code and structured/log files (FTS5 lexical-only; NEVER chunked or embedded).
    fs::write(
        workspace.join("engine.rs"),
        "pub fn unique_rust_code_token() -> usize { 42 }\n",
    )
    .unwrap();
    fs::write(
        workspace.join("settings.json"),
        "{\"unique_json_token\": \"enabled\"}\n",
    )
    .unwrap();
    fs::write(
        workspace.join("runtime.log"),
        "INFO unique_log_token boot sequence finished\n",
    )
    .unwrap();
    fs::write(
        workspace.join("metrics.csv"),
        "metric,value\nunique_csv_token,99\n",
    )
    .unwrap();
    fs::write(
        workspace.join("export.tsv"),
        "col1\tcol2\nunique_tsv_token\t100\n",
    )
    .unwrap();

    let db = dir.0.join("index.sqlite");
    scan(
        &db,
        &Scope {
            roots: vec![workspace.clone()],
            documents: true,
            content_roots: Some(vec![workspace.clone()]),
            content_filter: ContentFilter {
                enable_code: true,
                ..ContentFilter::default()
            },
            ..Scope::default()
        },
    )
    .unwrap();
    apply_content_scope_with_filter(
        &db,
        vec![workspace.clone()],
        false,
        false,
        Some(ContentFilter {
            enable_code: true,
            ..ContentFilter::default()
        }),
    )
    .unwrap();
    index_content(&db, 20).unwrap();

    // All 7 files MUST remain searchable via FTS5 lexical full-text search.
    let reader = open_read(&db).unwrap();
    for (token, expected_file) in [
        ("UniqueProseMarkdownToken", "architecture.md"),
        ("UniqueProseTextToken", "notes.txt"),
        ("unique_rust_code_token", "engine.rs"),
        ("unique_json_token", "settings.json"),
        ("unique_log_token", "runtime.log"),
        ("unique_csv_token", "metrics.csv"),
        ("unique_tsv_token", "export.tsv"),
    ] {
        let hits = search(&reader, token, Mode::Text, 10, None).unwrap();
        assert!(
            hits.iter().any(|h| h.name == expected_file),
            "FTS5 lexical search must still find {expected_file} for {token}: {hits:?}"
        );
    }
    drop(reader);

    // Semantic embedding must ONLY chunk & embed the 2 natural-language files.
    let server = MockOpenAiServer::start(16, "");
    let cfg = LocalOpenAiConfig {
        url: server.url.clone(),
        model: "decouple-embed".into(),
        allow_lan_http: false,
    };
    let model_id = "openai-local:decouple-embed@16";
    let batch = embed_local_openai_batch(&db, &cfg, 32).unwrap();
    assert_eq!(batch.new_embeddings, 2);
    assert_eq!(batch.skipped_chunks, 0);
    assert!(!batch.has_more);

    let reader = open_read(&db).unwrap();
    let cov = local_openai_coverage(&reader, model_id, 16).unwrap();
    assert_eq!(cov.embedded_chunks, 2);
    assert!(!cov.pending);

    let chunked_files: Vec<String> = reader
        .prepare(
            "SELECT DISTINCT i.display FROM semantic_chunk c JOIN item i ON i.id=c.document_id ORDER BY i.display",
        )
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(chunked_files, ["architecture.md", "notes.txt"]);
}

#[test]
fn lexical_only_code_and_log_repo_reports_zero_semantic_pending() {
    let dir = TempDirGuard::new("lexical-only-pending");
    let repo = dir.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    fs::write(repo.join("lib.rs"), "fn alpha() {}").unwrap();
    fs::write(repo.join("events.log"), "2026-01-01 started").unwrap();
    fs::write(repo.join("rows.csv"), "a,b\n1,2\n").unwrap();

    let db = dir.0.join("index.sqlite");
    scan(
        &db,
        &Scope {
            roots: vec![repo.clone()],
            documents: true,
            content_roots: Some(vec![repo.clone()]),
            content_filter: ContentFilter {
                enable_code: true,
                ..ContentFilter::default()
            },
            ..Scope::default()
        },
    )
    .unwrap();
    index_content(&db, 10).unwrap();

    let reader = open_read(&db).unwrap();
    let cov = gemma_coverage(&reader).unwrap();
    assert_eq!(cov.embedded_chunks, 0);
    assert!(
        !cov.pending,
        "code/log/csv-only catalog must not report pending semantic embeddings"
    );
}

#[test]
fn max_document_chunks_caps_large_documents_at_128_and_preserves_inv47() {
    let large_doc = (0..400)
        .map(|i| {
            format!(
                "Paragraph {i}: {}\n\n",
                "semantic budget regression detail ".repeat(14)
            )
        })
        .collect::<String>();
    assert!(large_doc.len() > 150_000);
    let ranges = chunk_ranges(&large_doc);
    assert_eq!(ranges.len(), 128);
    assert_eq!(ranges.first().unwrap().start, 0);
    assert!(large_doc[ranges.last().unwrap().clone()].contains("Paragraph 399"));
    for pair in ranges.windows(2) {
        assert!(pair[0].start < pair[0].end && pair[0].end <= large_doc.len());
        assert!(pair[1].start > pair[0].start, "INV-47 strictly increasing");
        assert!(large_doc.is_char_boundary(pair[0].start));
        assert!(large_doc.is_char_boundary(pair[0].end));
    }
}

#[test]
fn image_coverage_cross_join_drives_from_image_embedding_and_counts_accurately() {
    let dir = TempDirGuard::new("fast-image-count");
    let media = dir.0.join("media");
    let outside = dir.0.join("outside");
    fs::create_dir_all(&media).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let in_scope = media.join("photo.png");
    let out_scope = outside.join("ignored.png");
    fs::write(&in_scope, "png").unwrap();
    fs::write(&out_scope, "png").unwrap();

    let db = dir.0.join("index.sqlite");
    scan(
        &db,
        &Scope {
            roots: vec![dir.0.clone()],
            documents: true,
            content_roots: Some(vec![media.clone()]),
            ..Scope::default()
        },
    )
    .unwrap();

    let mut writer = Connection::open(&db).unwrap();
    {
        let tx = writer.transaction().unwrap();
        for i in 0..3_000 {
            let p = media.join(format!("noise_{i:04}.txt"));
            let ps = p.to_string_lossy();
            tx.execute(
                "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,'file','local',?2,'','',?1,100)",
                params![ps.as_ref(), format!("noise_{i:04}.txt")],
            )
            .unwrap();
        }
        let dummy_vec = vec![0_u8; 768 * 2];
        for p in [&in_scope, &out_scope] {
            let id: i64 = tx
                .query_row(
                    "SELECT id FROM item WHERE path=?1",
                    [p.to_str().unwrap()],
                    |r| r.get(0),
                )
                .unwrap();
            tx.execute(
                "INSERT INTO image_embedding(id,model,stamp,vector) VALUES(?1,?2,'0:0:3:1:0',?3)",
                params![id, IMAGE_MODEL_ID, &dummy_vec],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    writer.execute_batch("ANALYZE;").unwrap();
    drop(writer);

    let reader = open_read(&db).unwrap();
    let cov = image_coverage(&reader).unwrap();
    assert!(cov.enabled);
    assert_eq!(cov.vectors, 1);
    assert!(!cov.pending);

    let status = image_status(&db).unwrap();
    assert_eq!(serde_json::to_value(&status).unwrap()["vectors"], 1);

    // Confirm CROSS JOIN query plan drives from `image_embedding` rather than `sqlite_autoindex_item_1`.
    let sql = "EXPLAIN QUERY PLAN
        SELECT i.path FROM image_embedding e CROSS JOIN item i USING(id)
        WHERE e.model=?1 AND i.kind='file'
        AND i.availability IN ('local','provider_metadata_only')
        AND typeof(e.vector)='blob' AND length(e.vector) IN (?2/2,?2)";
    let plan: Vec<String> = reader
        .prepare(sql)
        .unwrap()
        .query_map(params![IMAGE_MODEL_ID, (768 * 4) as i64], |r| r.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let joined = plan.join(" | ");
    assert!(
        joined.contains("SCAN e") && joined.contains("SEARCH i USING INTEGER PRIMARY KEY"),
        "expected SCAN e -> SEARCH i PK, got: {joined}"
    );
    assert!(
        !joined.contains("sqlite_autoindex_item_1"),
        "must not scan item path index: {joined}"
    );
}
