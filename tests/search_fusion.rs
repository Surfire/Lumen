use lumen::{Mode, Scope, SearchSession, index_content, open_read, scan, search};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

struct TempFixture(PathBuf);

impl TempFixture {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "lumen-search-fusion-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Build the canonical Astra §2.1 "青松月报" crowded-path corpus:
/// - Folder `青松月报/` containing 70 files (`file_00.txt`..`file_69.txt`, none mentioning 青松月报 in body)
/// - `青松月报清单.txt` matching both filename and body text
/// - `会议纪要.md` matching `青松月报` (and `青松 月报`) ONLY in body text
fn build_qingsong_corpus(fixture: &TempFixture) -> (PathBuf, PathBuf) {
    let root = fixture.path().join("workspace");
    let crowded_dir = root.join("青松月报");
    fs::create_dir_all(&crowded_dir).unwrap();

    for i in 0..70 {
        fs::write(
            crowded_dir.join(format!("file_{i:02}.txt")),
            format!("routine archive item number {i}"),
        )
        .unwrap();
    }
    fs::write(
        root.join("青松月报清单.txt"),
        "本月青松月报清单：汇总交付进度与验收节点。",
    )
    .unwrap();
    fs::write(
        root.join("会议纪要.md"),
        "# 周会纪要\n\n重点核对青松月报（青松 月报）审校和发布排期。\n",
    )
    .unwrap();

    let db = fixture.path().join("index.sqlite");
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
    let batch = index_content(&db, 200).unwrap();
    assert!(
        batch.indexed >= 72,
        "expected >= 72 indexed docs, got indexed={} processed={} pending={}",
        batch.indexed,
        batch.processed,
        batch.pending
    );
    (root, db)
}

fn assert_qingsong_fusion(hits: &[lumen::Hit], label: &str) {
    assert_eq!(hits.len(), 24, "{label}: expected 24 hits, got {hits:?}");

    let body_pos = hits
        .iter()
        .position(|h| h.name == "会议纪要.md" && h.matched_by == "text")
        .unwrap_or_else(|| panic!("{label}: missing body-text hit 会议纪要.md in {hits:?}"));
    let strong_list_pos = hits
        .iter()
        .position(|h| h.name == "青松月报清单.txt")
        .unwrap_or_else(|| panic!("{label}: missing strong name hit 青松月报清单.txt in {hits:?}"));
    let first_weak_pos = hits
        .iter()
        .position(|h| h.matched_by == "path")
        .unwrap_or_else(|| panic!("{label}: expected trailing weak path hits in {hits:?}"));

    assert!(
        strong_list_pos < body_pos,
        "{label}: strong name hit ({strong_list_pos}) must rank ahead of body hit ({body_pos})"
    );
    assert!(
        body_pos < first_weak_pos,
        "{label}: body hit ({body_pos}) must rank strictly ahead of weak path filler ({first_weak_pos})"
    );
    // Same-file strong name + body match merges body evidence onto the strong-name hit without duplicating.
    let strong_hit = &hits[strong_list_pos];
    assert_eq!(strong_hit.matched_by, "name");
    assert!(
        strong_hit
            .snippet
            .as_deref()
            .is_some_and(|s| s.contains("青松月报")),
        "{label}: strong name hit should carry merged body snippet, got {strong_hit:?}"
    );
    assert!(
        strong_hit.document_stamp.is_some(),
        "{label}: strong name hit should carry merged document_stamp"
    );
    assert_eq!(
        hits.iter().filter(|h| h.name == "青松月报清单.txt").count(),
        1,
        "{label}: dual-matched file must not be duplicated"
    );
    // Strong lexical count excludes weak path filler.
    let strong_count = lumen::domain::search_fusion::strong_lexical_count(hits, |h| {
        lumen::domain::search_fusion::is_weak_path_match(&h.matched_by)
    });
    assert!(
        strong_count < 5,
        "{label}: expected < 5 strong hits (got {strong_count})"
    );
}

#[test]
fn mode_all_single_and_multi_term_never_starve_body_hits_under_crowded_paths() {
    let fixture = TempFixture::new("qingsong-core");
    let (_root, db) = build_qingsong_corpus(&fixture);

    // 1. Cold disk SQLite path — single-term Mode::All
    let conn = open_read(&db).unwrap();
    let cold_single = search(&conn, "青松月报", Mode::All, 24, None).unwrap();
    assert_qingsong_fusion(&cold_single, "cold single-term Mode::All");

    // 2. Warm NameFast session — single-term Mode::All
    let mut session = SearchSession::open(&db).unwrap();
    let warm_single = session.search("青松月报", Mode::All, 24).unwrap();
    assert_qingsong_fusion(&warm_single, "warm NameFast single-term Mode::All");

    // 3. Cold disk SQLite path — multi-term Mode::All (`query::search`)
    let cold_multi = search(&conn, "青松 月报", Mode::All, 24, None).unwrap();
    assert_qingsong_fusion(&cold_multi, "cold multi-term Mode::All");

    // 4. Warm NameFast session — multi-term Mode::All (`query::search` with cached_names)
    let warm_multi = session.search("青松 月报", Mode::All, 24).unwrap();
    assert_qingsong_fusion(&warm_multi, "warm NameFast multi-term Mode::All");

    // 5. Pinyin query surfaces strong pinyin hits cleanly.
    let pinyin_hits = session.search("qingsongyuebao", Mode::All, 24).unwrap();
    assert!(
        pinyin_hits
            .iter()
            .any(|h| h.name == "青松月报清单.txt" && h.matched_by == "pinyin"),
        "expected pinyin match for 青松月报清单.txt, got {pinyin_hits:?}"
    );

    // 6. Scoped extension filter `ext:md 青松月报` surfaces only the body hit `会议纪要.md`.
    let md_hits = session.search("ext:md 青松月报", Mode::All, 24).unwrap();
    assert_eq!(md_hits.len(), 1);
    assert_eq!(md_hits[0].name, "会议纪要.md");
    assert_eq!(md_hits[0].matched_by, "text");

    // 7. Folder-only filter `kind:folder 青松月报` skips body text cleanly and finds the directory.
    let folder_hits = session
        .search("kind:folder 青松月报", Mode::All, 24)
        .unwrap();
    assert_eq!(folder_hits.len(), 1);
    assert_eq!(folder_hits[0].name, "青松月报");
    assert_eq!(folder_hits[0].kind, "directory");

    // 8. Single-lane modes remain intact: Mode::Name has no text hits/snippets; Mode::Text has only text hits.
    let name_only = session.search("青松月报", Mode::Name, 24).unwrap();
    assert_eq!(name_only.len(), 24);
    assert!(
        name_only
            .iter()
            .all(|h| h.matched_by != "text" && h.snippet.is_none())
    );
    assert!(!name_only.iter().any(|h| h.name == "会议纪要.md"));

    let text_only = session.search("青松月报", Mode::Text, 24).unwrap();
    assert!(text_only.iter().all(|h| h.matched_by == "text"));
    assert!(text_only.iter().any(|h| h.name == "会议纪要.md"));
    assert!(text_only.iter().any(|h| h.name == "青松月报清单.txt"));

    // 9. No-results query returns empty cleanly.
    let empty = session.search("不存在的查询词xyz", Mode::All, 24).unwrap();
    assert!(empty.is_empty());
}
