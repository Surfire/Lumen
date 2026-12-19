use lumen::{
    ContentFilter, DiagnoseReason, MAX_CODE_DOCUMENT, MAX_DOCUMENT, Mode, Scope, SearchSession,
    apply_content_scope, apply_content_scope_with_filter, diagnose, index_content, open_read, rag,
    scan, status, status_with_scope,
};
use rusqlite::{Connection, params};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!(
            "lumen-filter-storage-v6-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn db(&self) -> PathBuf {
        self.0.join("index.sqlite")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn indexed_paths(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT path FROM item ORDER BY path")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn indexed_doc_paths(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT i.path FROM document d JOIN item i ON i.id=d.id ORDER BY i.path")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn has_path(list: &[String], target: &Path) -> bool {
    let expected = target.to_str().unwrap();
    list.iter().any(|p| p == expected)
}

fn assert_content_fts_integrity(db: &Path) {
    let conn = Connection::open(db).unwrap();
    conn.execute_batch("INSERT INTO content_fts(content_fts) VALUES('integrity-check');")
        .unwrap();
}

#[test]
fn gate1_explicit_im_content_root_still_blocks_internals_and_keeps_wework_files() {
    let tmp = TempDir::new("gate1-im");
    let xwechat = tmp
        .0
        .join("Containers/com.tencent.xinWeChat/Data/Documents/xwechat_files");
    let wxid = xwechat.join("wxid_alice");

    let keep_doc = wxid.join("msg/file/2026-12/contract.txt");
    let keep_img = wxid.join("msg/attach/2026-12/receipt.png");
    let db_storage_file = wxid.join("db_storage/msg.txt");
    let cache_txt = wxid.join("cache/cached_note.txt");
    let cache_img = wxid.join("cache/cached_pic.png");
    let temp_txt = wxid.join("temp/scratch.txt");
    let tmp_img = wxid.join("tmp/scratch.png");
    let thumb_img = wxid.join("msg/attach/2026-12/Thumb/preview.png");
    let thumbs_txt = wxid.join("msg/attach/2026-12/Thumbs/meta.txt");

    for (path, body) in [
        (&keep_doc, "WeChat contract body"),
        (&keep_img, "png"),
        (&db_storage_file, "secret db"),
        (&cache_txt, "cache noise"),
        (&cache_img, "png"),
        (&temp_txt, "temp noise"),
        (&tmp_img, "png"),
        (&thumb_img, "png"),
        (&thumbs_txt, "thumbs noise"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    // WeWork Caches/Files carve-out (INV-10) + sibling exclusion + nested cache exclusion.
    let wework_docs = tmp
        .0
        .join("Containers/com.tencent.WeWorkMac/Data/Documents");
    let wework_ok = wework_docs.join("Profiles/p1/Caches/Files/2026-12/deck.txt");
    let wework_sibling = wework_docs.join("Profiles/p1/Caches/OtherCache/junk.txt");
    let wework_nested_cache = wework_docs.join("Profiles/p1/Caches/Files/cache/nested.txt");
    for (path, body) in [
        (&wework_ok, "WeWork allowed deck text"),
        (&wework_sibling, "WeWork sibling cache junk"),
        (&wework_nested_cache, "WeWork nested cache junk"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    // Windows WXWork/<account>/Cache/File carve-out.
    let wxwork_root = tmp.0.join("Documents/WXWork");
    let wxwork_ok = wxwork_root.join("16888/Cache/File/proposal.txt");
    let wxwork_img = wxwork_root.join("16888/Cache/Image/thumb.png");
    for (path, body) in [
        (&wxwork_ok, "WXWork allowed proposal"),
        (&wxwork_img, "png"),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    let db = tmp.db();
    let scope = Scope {
        roots: vec![tmp.0.clone()],
        documents: true,
        content_roots: Some(vec![
            xwechat.clone(),
            wework_docs.clone(),
            wxwork_root.clone(),
        ]),
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();
    index_content(&db, 64).unwrap();

    let reader = open_read(&db).unwrap();
    let names = indexed_paths(&reader);
    let docs = indexed_doc_paths(&reader);

    // db_storage must be excluded from BOTH names and content.
    assert!(!has_path(&names, &db_storage_file));
    assert!(!has_path(&docs, &db_storage_file));

    // cache/temp/tmp/Thumb/Thumbs must be excluded from content even with explicit xwechat_files content_root.
    assert!(has_path(&docs, &keep_doc));
    for blocked in [&cache_txt, &temp_txt, &thumbs_txt] {
        assert!(
            !has_path(&docs, blocked),
            "IM internal doc escaped content filter: {}",
            blocked.display()
        );
    }

    // Preview and image coverage must count ONLY keep_img (excluding cache_img, tmp_img, thumb_img, wxwork_img).
    let preview = lumen::preview_content_scope(
        &db,
        vec![xwechat.clone(), wework_docs.clone(), wxwork_root.clone()],
        None,
    )
    .unwrap();
    assert_eq!(
        preview.by_category.images, 1,
        "only keep_img should be eligible for image indexing"
    );
    let img_cov = lumen::image_coverage(&reader).unwrap();
    assert!(img_cov.enabled);
    assert!(img_cov.pending, "keep_img should be pending image indexing");
    drop(reader);
    fs::remove_file(&keep_img).unwrap();
    scan(&db, &scope).unwrap();
    let reader_after = open_read(&db).unwrap();
    let img_cov_after = lumen::image_coverage(&reader_after).unwrap();
    assert!(
        !img_cov_after.pending,
        "cache/tmp/Thumb/WXWork-Image files must never be pending for image indexing"
    );

    // WeWork Caches/Files and WXWork Cache/File carve-outs are preserved; siblings & nested caches blocked.
    assert!(has_path(&docs, &wework_ok));
    assert!(!has_path(&docs, &wework_sibling));
    assert!(!has_path(&docs, &wework_nested_cache));
    assert!(has_path(&docs, &wxwork_ok));
}

#[test]
fn gate2a_excludes_build_blackholes_and_cachedir_tag_while_preserving_personal_dirs_and_inv13() {
    let tmp = TempDir::new("gate2a");
    let root = tmp.0.join("workspace");
    fs::create_dir_all(&root).unwrap();

    // 1. Unconditional Tier-A directories
    let unconditional_dirs = [
        "_build",
        "cmake-build-debug",
        "bazel-bin",
        "bazel-out",
        "bazel-testlogs",
        "__MACOSX",
        "xcuserdata",
        "apktool_out",
        ".mypy_cache",
        ".pytest_cache",
        ".ruff_cache",
        ".tox",
        ".nox",
        ".turbo",
        ".parcel-cache",
        ".svelte-kit",
        ".vite",
    ];
    for dir in unconditional_dirs {
        let p = root.join("uncond").join(dir).join("artifact.txt");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "noise").unwrap();
    }

    // 2. Project-marker-guarded build output directories
    let cargo_proj = root.join("rust_proj");
    fs::create_dir_all(cargo_proj.join("target/debug")).unwrap();
    fs::create_dir_all(cargo_proj.join("src")).unwrap();
    fs::write(cargo_proj.join("Cargo.toml"), "[package]\nname=\"demo\"\n").unwrap();
    fs::write(cargo_proj.join("target/debug/out.txt"), "rust build").unwrap();
    fs::write(cargo_proj.join("src/main.rs"), "fn main() {}").unwrap();

    let node_proj = root.join("web_proj");
    for sub in [
        "dist",
        "build",
        "out",
        ".next",
        ".nuxt",
        ".output",
        "web-build",
        "app_build",
    ] {
        fs::create_dir_all(node_proj.join(sub)).unwrap();
        fs::write(node_proj.join(sub).join("bundle.js"), "built").unwrap();
    }
    fs::write(node_proj.join("package.json"), "{}").unwrap();
    fs::write(node_proj.join("index.ts"), "export const x = 1;").unwrap();

    let dotnet_proj = root.join("dotnet_proj");
    fs::create_dir_all(dotnet_proj.join("obj")).unwrap();
    fs::create_dir_all(dotnet_proj.join("Debug")).unwrap();
    fs::create_dir_all(dotnet_proj.join("Release")).unwrap();
    fs::write(dotnet_proj.join("App.csproj"), "<Project/>").unwrap();
    fs::write(dotnet_proj.join("obj/a.txt"), "obj").unwrap();
    fs::write(dotnet_proj.join("Debug/a.txt"), "dbg").unwrap();
    fs::write(dotnet_proj.join("Release/a.txt"), "rel").unwrap();

    let cmake_orphan = root.join("orphan_cmake/build");
    fs::create_dir_all(&cmake_orphan).unwrap();
    fs::write(
        cmake_orphan.join("CMakeCache.txt"),
        "CMAKE_BUILD_TYPE:STRING=Release\n",
    )
    .unwrap();
    fs::write(cmake_orphan.join("a.o"), "obj").unwrap();

    // 3. Personal folders with build-like names and NO project markers MUST stay indexed by name!
    let personal_build = root.join("Personal/build/renovation_plan.md");
    let personal_dist = root.join("Personal/dist/shipping_list.txt");
    let personal_out = root.join("Personal/out/outing_notes.md");
    let personal_release = root.join("Personal/Release/press_release.txt");
    let personal_target = root.join("Personal/Target/q4_goals.txt");
    for (p, body) in [
        (&personal_build, "home remodel"),
        (&personal_dist, "shipping"),
        (&personal_out, "trip"),
        (&personal_release, "press release announcement"),
        (&personal_target, "quarterly goals"),
    ] {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    // 4. Arbitrary directory containing CACHEDIR.TAG must be excluded completely.
    let cachedir = root.join("custom_app_cache");
    fs::create_dir_all(&cachedir).unwrap();
    fs::write(
        cachedir.join("CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    let cachedir_file = cachedir.join("blob.txt");
    fs::write(&cachedir_file, "cached blob").unwrap();

    let db = tmp.db();
    let scope = Scope {
        roots: vec![root.clone()],
        documents: true,
        content_roots: Some(vec![root.clone()]),
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();
    index_content(&db, 128).unwrap();

    let reader = open_read(&db).unwrap();
    let names = indexed_paths(&reader);
    let docs = indexed_doc_paths(&reader);

    for dir in unconditional_dirs {
        assert!(
            !has_path(&names, &root.join("uncond").join(dir).join("artifact.txt")),
            "Tier-A unconditional dir leaked into item: {dir}"
        );
    }
    assert!(!has_path(&names, &cargo_proj.join("target/debug/out.txt")));
    assert!(has_path(&names, &cargo_proj.join("src/main.rs")));
    for sub in [
        "dist",
        "build",
        "out",
        ".next",
        ".nuxt",
        ".output",
        "web-build",
        "app_build",
    ] {
        assert!(
            !has_path(&names, &node_proj.join(sub).join("bundle.js")),
            "project build output leaked into item: {sub}"
        );
    }
    assert!(has_path(&names, &node_proj.join("index.ts")));
    for sub in ["obj", "Debug", "Release"] {
        assert!(
            !has_path(&names, &dotnet_proj.join(sub).join("a.txt")),
            "csproj build output leaked into item: {sub}"
        );
    }
    assert!(!has_path(&names, &cmake_orphan.join("a.o")));

    // Personal non-project folders remain in filename catalog!
    for keep in [
        &personal_build,
        &personal_dist,
        &personal_out,
        &personal_release,
        &personal_target,
    ] {
        assert!(
            has_path(&names, keep),
            "personal folder falsely dropped from names: {}",
            keep.display()
        );
    }
    // Personal Release/Target keep content; build/dist/out skip content (Tier-B).
    assert!(has_path(&docs, &personal_release));
    assert!(has_path(&docs, &personal_target));
    assert!(!has_path(&docs, &personal_build));
    assert!(!has_path(&docs, &personal_dist));
    assert!(!has_path(&docs, &personal_out));

    // CACHEDIR.TAG directory & children excluded + diagnose agrees.
    assert!(!has_path(&names, &cachedir));
    assert!(!has_path(&names, &cachedir_file));
    assert_eq!(diagnose(&db, &cachedir_file).name, DiagnoseReason::Excluded);

    // INV-13: Explicitly scanning a CACHEDIR.TAG dir or a project's `target` as a scan root MUST work!
    let root_db = tmp.0.join("explicit-root.sqlite");
    scan(
        &root_db,
        &Scope {
            roots: vec![cachedir.clone(), cargo_proj.join("target")],
            ..Scope::default()
        },
    )
    .unwrap();
    let root_reader = open_read(&root_db).unwrap();
    let root_names = indexed_paths(&root_reader);
    assert!(has_path(&root_names, &cachedir_file));
    assert!(has_path(
        &root_names,
        &cargo_proj.join("target/debug/out.txt")
    ));
}

#[test]
fn gate2b_tier_b_content_noise_differentiated_caps_and_minified_skip() {
    let tmp = TempDir::new("gate2b");
    // Deliberately nest the content root inside a folder named `fixtures` to prove
    // ContentFilter::excludes evaluates strictly BELOW the deepest matching root.
    let root = tmp.0.join("fixtures/docs_root");
    fs::create_dir_all(&root).unwrap();

    let tier_b_dirs = [
        "cache",
        "caches",
        "third_party",
        "deps",
        "_deps",
        "worktrees",
        "generated",
        "gen",
        "htmlcov",
        "storybook-static",
        "__snapshots__",
        "benchmarks",
        "fixtures",
        "testdata",
    ];
    for dir in tier_b_dirs {
        let p = root.join(dir).join("note.txt");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, format!("content inside {dir}")).unwrap();
    }

    // Natural-language doc > 256 KiB and <= 2 MiB MUST be indexed.
    let big_prose = root.join("handbook.md");
    let prose_body = format!(
        "Handbook header\n{}\nUniqueHandbookNeedle2026\n",
        "This is a natural language paragraph line.\n".repeat(7_000)
    );
    assert!(prose_body.len() as u64 > MAX_CODE_DOCUMENT);
    assert!((prose_body.len() as u64) < MAX_DOCUMENT);
    fs::write(&big_prose, &prose_body).unwrap();

    // Code/structured files > 256 KiB MUST be skipped by MAX_CODE_DOCUMENT cap.
    let big_json = root.join("huge.json");
    let big_csv = root.join("huge.csv");
    let big_log = root.join("huge.log");
    let big_rs = root.join("huge.rs");
    let big_struct_body = "key,value,description_line\n".repeat(12_000);
    assert!(big_struct_body.len() as u64 > MAX_CODE_DOCUMENT);
    fs::write(
        &big_json,
        format!("{{\"rows\":[\n{}\n]}}\n", "\"item\",\n".repeat(35_000)),
    )
    .unwrap();
    fs::write(&big_csv, &big_struct_body).unwrap();
    fs::write(&big_log, &big_struct_body).unwrap();
    fs::write(&big_rs, "fn helper() { let _x = 1; }\n".repeat(11_000)).unwrap();

    // Small multi-line code/structured files (<= 256 KiB) MUST be indexed.
    let small_json = root.join("config.json");
    let small_csv = root.join("metrics.csv");
    let small_rs = root.join("lib.rs");
    fs::write(
        &small_json,
        "{\n  \"service\": \"SmallJsonNeedle\",\n  \"port\": 8080\n}\n",
    )
    .unwrap();
    fs::write(&small_csv, "col1,col2\nalpha,SmallCsvNeedle\n").unwrap();
    fs::write(
        &small_rs,
        "pub fn small_rust_needle() -> u32 {\n    42\n}\n",
    )
    .unwrap();

    // Minified single-line blobs (> 8 KiB) MUST be skipped.
    let min_js = root.join("vendor_bundle.js");
    let min_json = root.join("packed.json");
    let min_txt_dump = root.join("base64_dump.txt");
    fs::write(&min_js, "function f(a){return a+1;}".repeat(600)).unwrap();
    fs::write(&min_json, r#"{"k":"v","n":1},"#.repeat(900)).unwrap();
    fs::write(&min_txt_dump, "QWxhZGRpbjpvcGVuIHNlc2FtZQ==".repeat(600)).unwrap();

    // Normal single-paragraph natural-language text (with spaces) MUST NOT be treated as minified.
    let long_prose_para = root.join("essay.txt");
    fs::write(
        &long_prose_para,
        format!(
            "{}EssayParagraphNeedle",
            "natural prose sentence with spaces ".repeat(400)
        ),
    )
    .unwrap();

    let db = tmp.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        },
    )
    .unwrap();
    let code_filter = ContentFilter {
        enable_code: true,
        ..ContentFilter::default()
    };
    apply_content_scope_with_filter(&db, vec![root.clone()], false, false, Some(code_filter))
        .unwrap();
    let batch = index_content(&db, 200).unwrap();
    assert_eq!(batch.pending, 0, "all jobs should be processed/stamped");

    let reader = open_read(&db).unwrap();
    let names = indexed_paths(&reader);
    let docs = indexed_doc_paths(&reader);

    // Tier-B dirs keep filenames in `item` but skip `document`.
    for dir in tier_b_dirs {
        let p = root.join(dir).join("note.txt");
        assert!(
            has_path(&names, &p),
            "Tier-B filename should be kept: {dir}"
        );
        assert!(
            !has_path(&docs, &p),
            "Tier-B content should be skipped: {dir}"
        );
    }

    // Differentiated caps & minified filter results.
    assert!(
        has_path(&docs, &big_prose),
        "300 KiB markdown should be indexed"
    );
    assert!(has_path(&docs, &small_json));
    assert!(has_path(&docs, &small_csv));
    assert!(has_path(&docs, &small_rs));
    assert!(has_path(&docs, &long_prose_para));

    for skipped in [
        &big_json,
        &big_csv,
        &big_log,
        &big_rs,
        &min_js,
        &min_json,
        &min_txt_dump,
    ] {
        assert!(
            has_path(&names, skipped),
            "oversized/minified file should remain in filename index: {}",
            skipped.display()
        );
        assert!(
            !has_path(&docs, skipped),
            "oversized/minified file should NOT enter document table: {}",
            skipped.display()
        );
    }
}

#[test]
fn schema_v6_external_content_fts_migration_from_v5_and_lifecycle_integrity() {
    let tmp = TempDir::new("schema-v6");
    let docs = tmp.0.join("docs");
    fs::create_dir_all(&docs).unwrap();
    let en_path = docs.join("architecture.md");
    let zh_path = docs.join("财务复盘.txt");
    let pdf_path = docs.join("manual.pdf");
    fs::write(
        &en_path,
        "External content FTS5 reduces sqlite storage footprint dramatically.",
    )
    .unwrap();
    fs::write(&zh_path, "年度预算决策复盘与核心战略指标分析。").unwrap();
    fs::write(&pdf_path, "placeholder pdf bytes").unwrap();

    let db = tmp.db();
    let scope = Scope {
        roots: vec![docs.clone()],
        documents: true,
        content_roots: Some(vec![docs.clone()]),
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();
    index_content(&db, 64).unwrap();

    // 1. Fresh v6 catalog invariants: version=6, no content_fts_content, no semantic_pending, integrity ok.
    {
        let reader = open_read(&db).unwrap();
        let version: i64 = reader
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 6);
        let has_content_shadow: bool = reader
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='content_fts_content')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !has_content_shadow,
            "v6 external-content content_fts must not create content_fts_content"
        );
        let has_semantic_pending: bool = reader
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='semantic_pending')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !has_semantic_pending,
            "v6 must drop legacy semantic_pending index"
        );
        drop(reader);
        assert_content_fts_integrity(&db);
    }

    // 2. Downgrade the DB on disk into a realistic Schema v5 catalog with standalone
    //    `content_fts(body)` (creating `content_fts_content`) + `semantic_pending` + PDF page span.
    {
        let conn = Connection::open(&db).unwrap();
        let pdf_id: i64 = conn
            .query_row(
                "SELECT id FROM item WHERE path=?1",
                [pdf_path.to_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        let page1 = "Page one introduction.\n";
        let page2 = "Page two warranty: battery replacement covered for 24 months.\n";
        let full_pdf = format!("{page1}{page2}");
        conn.execute(
            "INSERT INTO document(id, body, normalized) VALUES(?1, ?2, ?3)",
            params![pdf_id, full_pdf, full_pdf.to_lowercase()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO document_state(id, stamp) VALUES(?1, '1:2:3:4:5:pdf-v1')",
            [pdf_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO pdf_page VALUES(?1, 1, 0, ?2), (?1, 2, ?2, ?3)",
            params![pdf_id, page1.len() as i64, full_pdf.len() as i64],
        )
        .unwrap();

        // Replace external-content content_fts with legacy standalone v5 content_fts(body)
        // and restore legacy semantic_pending index + user_version = 5.
        conn.execute_batch(
            "DROP TABLE content_fts;
             CREATE VIRTUAL TABLE content_fts USING fts5(body, tokenize='trigram');
             INSERT INTO content_fts(rowid, body) SELECT id, normalized FROM document;
             CREATE INDEX IF NOT EXISTS semantic_pending ON semantic_chunk(id) WHERE vector IS NULL;
             PRAGMA user_version = 5;",
        )
        .unwrap();
        let has_shadow_v5: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='content_fts_content')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            has_shadow_v5,
            "simulated v5 DB must have standalone content_fts_content"
        );
    }

    // 3. Re-open through Lumen write path (`apply_content_scope`), triggering v5 -> v6 migration!
    apply_content_scope(&db, vec![docs.clone()], false).unwrap();
    {
        let reader = open_read(&db).unwrap();
        let version: i64 = reader
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(version, 6);
        let has_shadow_v6: bool = reader
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='content_fts_content')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !has_shadow_v6,
            "v5->v6 migration must eliminate content_fts_content shadow table"
        );
        let has_semantic_pending: bool = reader
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND name='semantic_pending')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            !has_semantic_pending,
            "v5->v6 migration must drop semantic_pending"
        );
        assert_content_fts_integrity(&db);

        // Verify English, CJK (2-char bigram & 3+-char FTS5), multi-term query, and RAG all work!
        let mut session = SearchSession::open(&db).unwrap();
        let en_hits = session.search("footprint", Mode::Text, 10).unwrap();
        assert_eq!(en_hits.len(), 1);
        assert_eq!(en_hits[0].name, "architecture.md");

        let zh3_hits = session.search("预算决策", Mode::Text, 10).unwrap();
        assert_eq!(zh3_hits.len(), 1);
        assert_eq!(zh3_hits[0].name, "财务复盘.txt");

        let zh2_hits = session.search("决策", Mode::Text, 10).unwrap();
        assert_eq!(zh2_hits.len(), 1);
        assert_eq!(zh2_hits[0].name, "财务复盘.txt");

        let multi_hits = session.search("external storage", Mode::Text, 10).unwrap();
        assert_eq!(multi_hits.len(), 1);
        assert_eq!(multi_hits[0].name, "architecture.md");

        let pdf_hits = session.search("warranty", Mode::Text, 10).unwrap();
        assert_eq!(pdf_hits.len(), 1);
        assert_eq!(pdf_hits[0].name, "manual.pdf");
        assert_eq!(pdf_hits[0].pdf_page, Some(2));

        let rag_ctx = rag::retrieve(
            Some(&reader),
            &rag::RagRequest {
                query: "What reduces sqlite storage footprint?".into(),
                scope_dir: Some(docs.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            rag_ctx
                .citations
                .iter()
                .any(|c| c.name == "architecture.md"),
            "RAG FTS5 retrieval failed after v6 migration: {:?}",
            rag_ctx.citations
        );
    }

    // 4. Exercise update, file deletion (purge), and disabling documents ('delete-all'),
    //    verifying FTS5 external-content integrity after every single mutation!
    fs::write(
        &en_path,
        "Updated architecture document with quantum indexing.",
    )
    .unwrap();
    scan(&db, &scope).unwrap();
    index_content(&db, 64).unwrap();
    {
        let mut session = SearchSession::open(&db).unwrap();
        assert!(
            session
                .search("footprint", Mode::Text, 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(session.search("quantum", Mode::Text, 10).unwrap().len(), 1);
        drop(session);
        assert_content_fts_integrity(&db);
    }

    fs::remove_file(&en_path).unwrap();
    scan(&db, &scope).unwrap();
    {
        let mut session = SearchSession::open(&db).unwrap();
        assert!(
            session
                .search("quantum", Mode::Text, 10)
                .unwrap()
                .is_empty()
        );
        drop(session);
        assert_content_fts_integrity(&db);
    }

    // Disable documents completely -> exercises `'delete-all'` path in restrict_scope.
    apply_content_scope(&db, vec![], false).unwrap();
    {
        let reader = open_read(&db).unwrap();
        let doc_count: i64 = reader
            .query_row("SELECT count(*) FROM document", [], |r| r.get(0))
            .unwrap();
        assert_eq!(doc_count, 0);
        drop(reader);
        assert_content_fts_integrity(&db);
    }
}

#[test]
fn scope_policy_v7_auto_prunes_legacy_v6_catalog_without_wiping_db() {
    let tmp = TempDir::new("policy-v7");
    let root = tmp.0.join("repo");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::create_dir_all(root.join("build")).unwrap();
    fs::create_dir_all(root.join("_build")).unwrap();
    fs::create_dir_all(root.join("my_cache")).unwrap();
    fs::write(root.join("Cargo.toml"), "[package]\nname=\"demo\"\n").unwrap();
    fs::write(root.join("src/keep.txt"), "important source").unwrap();
    fs::write(root.join("build/stale.txt"), "stale build").unwrap();
    fs::write(root.join("_build/stale2.txt"), "stale _build").unwrap();
    fs::write(
        root.join("my_cache/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n",
    )
    .unwrap();
    fs::write(root.join("my_cache/stale3.txt"), "stale cache").unwrap();

    let db = tmp.db();
    let scope = Scope {
        roots: vec![root.clone()],
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();

    // Simulate a pre-v7 catalog that still has legacy rows under build/, _build/, my_cache/
    // and only has `scope_policy_v6` recorded in `info`.
    {
        let conn = Connection::open(&db).unwrap();
        let stale_entries = [
            (root.join("build"), "build", "directory"),
            (root.join("build/stale.txt"), "stale.txt", "file"),
            (root.join("_build/stale2.txt"), "stale2.txt", "file"),
            (root.join("my_cache"), "my_cache", "directory"),
            (root.join("my_cache/stale3.txt"), "stale3.txt", "file"),
        ];
        for (path, display, kind) in stale_entries {
            let p = path.to_str().unwrap();
            let lower = display.to_ascii_lowercase();
            let p_lower = p.to_ascii_lowercase();
            conn.execute(
                "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,?3,'local',?4,'','',?5,1)",
                params![p, display, kind, lower, p_lower],
            )
            .unwrap();
            let id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO name_fts(rowid,name,full,initials,searchable_path) VALUES(?1,?2,'','',?3)",
                params![id, lower, p_lower],
            )
            .unwrap();
        }
        conn.execute_batch(
            "DELETE FROM info WHERE key='scope_policy_v7';
             INSERT OR REPLACE INTO info(key, value) VALUES('scope_policy_v6', 'true');",
        )
        .unwrap();
    }

    // Re-running scan with the exact same scope triggers scope_policy_v7 pruning automatically!
    scan(&db, &scope).unwrap();
    let reader = open_read(&db).unwrap();
    let names = indexed_paths(&reader);
    assert!(has_path(&names, &root.join("src/keep.txt")));
    assert!(!has_path(&names, &root.join("build/stale.txt")));
    assert!(!has_path(&names, &root.join("_build/stale2.txt")));
    assert!(!has_path(&names, &root.join("my_cache")));
    assert!(!has_path(&names, &root.join("my_cache/stale3.txt")));

    let has_v7: bool = reader
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM info WHERE key='scope_policy_v7')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(has_v7);

    // Status parity check via SearchSession
    let session = SearchSession::open(&db).unwrap();
    assert_eq!(session.status(false).unwrap(), status(&reader).unwrap());
    assert_eq!(
        session.status(true).unwrap(),
        status_with_scope(&reader, true).unwrap()
    );
}
