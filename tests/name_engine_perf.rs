use lumen::{Mode, Scope, SearchSession, open_read, scan};
use rusqlite::{Connection, params};
use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

struct TempCatalog {
    dir: PathBuf,
}

impl TempCatalog {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "lumen-name-perf-{}-{tag}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self {
            dir: fs::canonicalize(&dir).unwrap(),
        }
    }

    fn db(&self) -> PathBuf {
        self.dir.join("index.sqlite")
    }
}

impl Drop for TempCatalog {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn wait_ready(session: &mut SearchSession, probe_query: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let _ = session.search(probe_query, Mode::Name, 10).unwrap();
        if session
            .name_index_stats()
            .is_some_and(|stats| stats.ready && !stats.compacting)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for NameIndex to become ready: {:?}",
            session.name_index_stats()
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn insert_row(conn: &Connection, id: i64, path: &str, display: &str, mtime: i64) {
    let name = display.to_lowercase();
    let searchable_path = path.to_lowercase();
    conn.execute(
        "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
         VALUES(?1,?2,?3,'file','local',?4,'','',?5,?6)",
        params![id, path, display, name, searchable_path, mtime],
    )
    .unwrap();
}

#[test]
fn single_file_and_100_file_deltas_patch_incrementally_with_zero_disk_fallback() {
    let cat = TempCatalog::new("delta-patch");
    let root = cat.dir.join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("seed.txt"), "seed").unwrap();
    let db = cat.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        },
    )
    .unwrap();

    // Populate 2,000 baseline rows so compaction threshold (>15% tombstones) is not hit by 1..100 edits.
    let writer = Connection::open(&db).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    for i in 100..2100_i64 {
        let display = format!("baseline_{i:04}.rs");
        let path = format!("{}/{display}", root.display());
        insert_row(&writer, i, &path, &display, 1_700_000_000 + i);
    }
    writer.execute_batch("COMMIT;").unwrap();

    let mut session = SearchSession::open(&db).unwrap();
    wait_ready(&mut session, "baseline_0100");
    let before = session.name_index_stats().unwrap();
    assert!(before.ready);
    let fallbacks_before = before.disk_fallbacks;
    let reloads_before = before.full_reloads;

    // 1. Single-file create, update, and delete must all patch incrementally with ZERO disk fallback.
    let single_path = format!("{}/SingleDeltaTarget.rs", root.display());
    insert_row(
        &writer,
        5001,
        &single_path,
        "SingleDeltaTarget.rs",
        1_700_009_001,
    );
    let t0 = Instant::now();
    let hits = session.search("SingleDeltaTarget", Mode::Name, 10).unwrap();
    let single_elapsed = t0.elapsed();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "SingleDeltaTarget.rs");

    let after_single = session.name_index_stats().unwrap();
    assert_eq!(
        after_single.disk_fallbacks, fallbacks_before,
        "single-file delta must NOT fall back to SQLite disk search"
    );
    assert_eq!(
        after_single.full_reloads, reloads_before,
        "single-file delta must NOT trigger full reload"
    );
    assert!(after_single.delta_patches > before.delta_patches);

    // Rename/update the single file and verify old name disappears & new name appears immediately.
    let renamed_path = format!("{}/SingleDeltaRenamed.rs", root.display());
    writer
        .execute(
            "UPDATE item SET path=?1, display='SingleDeltaRenamed.rs', name='singledeltarenamed.rs', searchable_path=?2 WHERE id=5001",
            params![renamed_path, renamed_path.to_lowercase()],
        )
        .unwrap();
    assert!(
        session
            .search("SingleDeltaTarget", Mode::Name, 10)
            .unwrap()
            .is_empty()
    );
    let renamed_hits = session
        .search("SingleDeltaRenamed", Mode::Name, 10)
        .unwrap();
    assert_eq!(renamed_hits.len(), 1);
    assert_eq!(
        session.name_index_stats().unwrap().disk_fallbacks,
        fallbacks_before
    );

    // Delete the single file and verify it vanishes immediately with ZERO disk fallback.
    writer
        .execute("DELETE FROM item WHERE id=5001", [])
        .unwrap();
    assert!(
        session
            .search("SingleDeltaRenamed", Mode::Name, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        session.name_index_stats().unwrap().disk_fallbacks,
        fallbacks_before
    );

    // 2. 100-file mutation batch (50 creates, 25 updates, 25 deletes) with ZERO disk fallback.
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    for i in 0..50_i64 {
        let display = format!("batch_created_{i:03}.txt");
        let path = format!("{}/{display}", root.display());
        insert_row(&writer, 6000 + i, &path, &display, 1_700_010_000 + i);
    }
    for i in 0..25_i64 {
        let id = 100 + i;
        let display = format!("batch_updated_{i:03}.rs");
        let path = format!("{}/{display}", root.display());
        writer
            .execute(
                "UPDATE item SET path=?1, display=?2, name=?3, searchable_path=?4, mtime=?5 WHERE id=?6",
                params![path, display, display.to_lowercase(), path.to_lowercase(), 1_700_020_000 + i, id],
            )
            .unwrap();
    }
    for i in 25..50_i64 {
        writer
            .execute("DELETE FROM item WHERE id=?1", [100 + i])
            .unwrap();
    }
    writer.execute_batch("COMMIT;").unwrap();

    let t1 = Instant::now();
    let created_hits = session.search("batch_created_", Mode::Name, 60).unwrap();
    let batch_elapsed = t1.elapsed();
    assert_eq!(created_hits.len(), 50);

    let updated_hits = session.search("batch_updated_", Mode::Name, 30).unwrap();
    assert_eq!(updated_hits.len(), 25);

    assert!(
        session
            .search("baseline_0130", Mode::Name, 10)
            .unwrap()
            .is_empty(),
        "deleted row from 100-file batch must be tombstoned immediately"
    );

    let after_batch = session.name_index_stats().unwrap();
    assert_eq!(
        after_batch.disk_fallbacks, fallbacks_before,
        "100-file batch delta must NOT fall back to SQLite disk search"
    );
    assert_eq!(
        after_batch.full_reloads, reloads_before,
        "100-file batch below 15% tombstone ratio must NOT trigger full reload"
    );
    eprintln!(
        "[perf] single-file delta+search={single_elapsed:?}, 100-file delta+search={batch_elapsed:?}"
    );
}

#[test]
fn tombstone_threshold_triggers_background_compaction_and_preserves_exact_visibility() {
    let cat = TempCatalog::new("compaction");
    let root = cat.dir.join("vault");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("init.txt"), "init").unwrap();
    let db = cat.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        },
    )
    .unwrap();

    let writer = Connection::open(&db).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    for i in 10..110_i64 {
        let display = format!("note_{i:03}.md");
        let path = format!("{}/{display}", root.display());
        insert_row(&writer, i, &path, &display, 1_700_000_000 + i);
    }
    writer.execute_batch("COMMIT;").unwrap();

    let mut session = SearchSession::open(&db).unwrap();
    wait_ready(&mut session, "note_010");
    let baseline = session.name_index_stats().unwrap();
    let fallbacks_before = baseline.disk_fallbacks;
    let reloads_before = baseline.full_reloads;

    // Delete 10 rows (~10% <= 15%): patches incrementally without starting compaction.
    writer
        .execute("DELETE FROM item WHERE id >= 10 AND id < 20", [])
        .unwrap();
    assert!(
        session
            .search("note_015", Mode::Name, 10)
            .unwrap()
            .is_empty()
    );
    let mid = session.name_index_stats().unwrap();
    assert_eq!(mid.tombstones, 10);
    assert!(!mid.compacting);
    assert_eq!(mid.disk_fallbacks, fallbacks_before);

    // Delete 15 more rows + rename 5 + create 5 (> 15% tombstones):
    // must keep serving patched RAM hits with ZERO disk fallback AND kick off background compaction.
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    writer
        .execute("DELETE FROM item WHERE id >= 20 AND id < 35", [])
        .unwrap();
    for i in 35..40_i64 {
        let display = format!("renamed_{i:03}.md");
        let path = format!("{}/{display}", root.display());
        writer
            .execute(
                "UPDATE item SET path=?1, display=?2, name=?3, searchable_path=?4 WHERE id=?5",
                params![
                    path,
                    display,
                    display.to_lowercase(),
                    path.to_lowercase(),
                    i
                ],
            )
            .unwrap();
    }
    for i in 200..205_i64 {
        let display = format!("fresh_{i:03}.md");
        let path = format!("{}/{display}", root.display());
        insert_row(&writer, i, &path, &display, 1_700_050_000 + i);
    }
    writer.execute_batch("COMMIT;").unwrap();

    // Immediate query during compaction: ZERO disk fallback & exact visibility.
    assert!(
        session
            .search("note_025", Mode::Name, 10)
            .unwrap()
            .is_empty()
    );
    assert!(
        session
            .search("note_037", Mode::Name, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(session.search("renamed_", Mode::Name, 10).unwrap().len(), 5);
    assert_eq!(session.search("fresh_", Mode::Name, 10).unwrap().len(), 5);
    let during = session.name_index_stats().unwrap();
    assert_eq!(during.disk_fallbacks, fallbacks_before);

    // Wait for background compaction to swap in and clear tombstones.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let _ = session.search("fresh_200", Mode::Name, 10).unwrap();
        let st = session.name_index_stats().unwrap();
        if st.full_reloads > reloads_before && st.tombstones == 0 && !st.compacting {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "background compaction did not finish: {st:?}"
        );
        thread::sleep(Duration::from_millis(5));
    }

    let after = session.name_index_stats().unwrap();
    assert_eq!(after.tombstones, 0);
    assert_eq!(after.disk_fallbacks, fallbacks_before);
    assert!(
        session
            .search("note_025", Mode::Name, 10)
            .unwrap()
            .is_empty()
    );
    assert_eq!(session.search("renamed_", Mode::Name, 10).unwrap().len(), 5);
    assert_eq!(session.search("fresh_", Mode::Name, 10).unwrap().len(), 5);
    assert_eq!(session.search("note_050", Mode::Name, 10).unwrap().len(), 1);
}

#[test]
fn acronym_subsequence_and_myers_typo_match_and_rank_strictly_below_exact_and_prefix() {
    let cat = TempCatalog::new("fuzzy-rank");
    let root = cat.dir.join("seed");
    fs::create_dir_all(&root).unwrap();
    let db = cat.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        },
    )
    .unwrap();

    // Insert fixtures under a deterministic `/fixture/src/...` path so host
    // `TMPDIR` random characters cannot accidentally match `nf` in `searchable_path`.
    let writer = Connection::open(&db).unwrap();
    for (idx, file) in [
        "NameFast.rs",
        "LauncherFileActions.swift",
        "name_soa.rs",
        "burst-coalescer.rs",
        "document.pdf",
        "nf.txt",
        "README.md",
    ]
    .into_iter()
    .enumerate()
    {
        insert_row(
            &writer,
            1001 + idx as i64,
            &format!("/fixture/src/{file}"),
            file,
            1_700_000_000,
        );
    }

    let mut session = SearchSession::open(&db).unwrap();
    wait_ready(&mut session, "NameFast");

    // 1. Acronym `nf` hits `NameFast.rs`, and exact/prefix `nf.txt` strictly outranks `NameFast.rs`.
    let nf_hits = session.search("nf", Mode::Name, 20).unwrap();
    let nf_names: Vec<&str> = nf_hits.iter().map(|h| h.name.as_str()).collect();
    assert!(
        nf_names.contains(&"NameFast.rs"),
        "expected `nf` to hit NameFast.rs, got {nf_names:?}"
    );
    let nf_prefix_pos = nf_names
        .iter()
        .position(|&n| n == "nf.txt")
        .expect("nf.txt prefix hit");
    let nf_acronym_pos = nf_names
        .iter()
        .position(|&n| n == "NameFast.rs")
        .expect("NameFast.rs acronym hit");
    assert!(
        nf_prefix_pos < nf_acronym_pos,
        "prefix hit nf.txt must outrank acronym hit NameFast.rs: {nf_names:?}"
    );

    // Filtered acronym query `nf ext:rs` returns NameFast.rs and excludes nf.txt.
    let nf_rs = session.search("nf ext:rs", Mode::Name, 20).unwrap();
    assert_eq!(
        nf_rs.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
        ["NameFast.rs"]
    );

    // 2. CamelCase, snake_case, and kebab-case acronyms.
    let lfa_hits = session.search("lfa", Mode::Name, 10).unwrap();
    assert!(
        lfa_hits
            .iter()
            .any(|h| h.name == "LauncherFileActions.swift"),
        "expected `lfa` to hit LauncherFileActions.swift, got {:?}",
        lfa_hits.iter().map(|h| &h.name).collect::<Vec<_>>()
    );
    let ns_hits = session.search("ns", Mode::Name, 10).unwrap();
    assert!(
        ns_hits.iter().any(|h| h.name == "name_soa.rs"),
        "expected `ns` to hit name_soa.rs"
    );
    let bc_hits = session.search("bc", Mode::Name, 10).unwrap();
    assert!(
        bc_hits.iter().any(|h| h.name == "burst-coalescer.rs"),
        "expected `bc` to hit burst-coalescer.rs"
    );

    // 3. Myers 1-edit typo fallback `docment` hits `document.pdf`.
    let typo_hits = session.search("docment", Mode::Name, 10).unwrap();
    assert!(
        typo_hits.iter().any(|h| h.name == "document.pdf"),
        "expected `docment` to hit document.pdf, got {:?}",
        typo_hits.iter().map(|h| &h.name).collect::<Vec<_>>()
    );

    // Quoted literal `"docment"` (INV-18) must NOT trigger fuzzy fallback.
    let quoted_hits = session.search("\"docment\"", Mode::Name, 10).unwrap();
    assert!(
        quoted_hits.is_empty(),
        "quoted literal must not trigger fuzzy fallback: {:?}",
        quoted_hits.iter().map(|h| &h.name).collect::<Vec<_>>()
    );

    // Adding an exact/prefix `docment_exact.txt` must strictly outrank 1-edit `document.pdf`.
    insert_row(
        &writer,
        9001,
        "/fixture/src/docment_exact.txt",
        "docment_exact.txt",
        1_700_000_000,
    );
    let ranked_typo = session.search("docment", Mode::Name, 10).unwrap();
    let names: Vec<&str> = ranked_typo.iter().map(|h| h.name.as_str()).collect();
    let prefix_pos = names
        .iter()
        .position(|&n| n == "docment_exact.txt")
        .expect("docment_exact.txt prefix hit");
    let typo_pos = names
        .iter()
        .position(|&n| n == "document.pdf")
        .expect("document.pdf typo hit");
    assert!(
        prefix_pos < typo_pos,
        "prefix hit must strictly outrank 1-edit typo hit: {names:?}"
    );
}

#[test]
fn mmap_pragma_and_legacy_db_without_item_delta_work_safely() {
    let cat = TempCatalog::new("mmap-legacy");
    let root = cat.dir.join("docs");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("alpha.txt"), "hello").unwrap();
    let db = cat.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        },
    )
    .unwrap();

    let reader = open_read(&db).unwrap();
    let mmap_size: i64 = reader
        .pragma_query_value(None, "mmap_size", |row| row.get(0))
        .unwrap();
    assert!(
        mmap_size >= 0,
        "mmap_size pragma should be configured cleanly"
    );
    #[cfg(target_os = "macos")]
    {
        let expected_mmap = match lumen::memory_tier() {
            lumen::MemoryTier::Low => 67_108_864,
            lumen::MemoryTier::Balanced => 268_435_456,
            lumen::MemoryTier::High => 536_870_912,
        };
        assert_eq!(mmap_size, expected_mmap);
    }
    drop(reader);

    // Simulate a legacy read-only catalog without `item_delta`: must still search cleanly.
    let writer = Connection::open(&db).unwrap();
    writer
        .execute_batch(
            "DROP TRIGGER IF EXISTS item_name_generation_insert;
             DROP TRIGGER IF EXISTS item_name_generation_delete;
             DROP TRIGGER IF EXISTS item_name_generation_update;
             DROP TRIGGER IF EXISTS item_size_name_generation_insert;
             DROP TRIGGER IF EXISTS item_size_name_generation_update;
             DROP TRIGGER IF EXISTS item_size_delta_delete;
             DROP TABLE IF EXISTS item_delta;",
        )
        .unwrap();
    drop(writer);

    let mut session = SearchSession::open(&db).unwrap();
    wait_ready(&mut session, "alpha");
    let hits = session.search("alpha", Mode::Name, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].name, "alpha.txt");
}

#[test]
fn hundred_thousand_entries_persistent_pool_and_incremental_delta_perf() {
    let cat = TempCatalog::new("100k-perf");
    let root = cat.dir.join("big");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("seed.txt"), "seed").unwrap();
    let db = cat.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        },
    )
    .unwrap();

    let writer = Connection::open(&db).unwrap();
    let trigger_sql: String = writer
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE type='trigger' AND name='item_name_generation_insert'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    writer
        .execute_batch(
            "DROP TRIGGER IF EXISTS item_name_generation_insert;
             BEGIN IMMEDIATE;
             WITH RECURSIVE seq(n) AS (VALUES(10) UNION ALL SELECT n+1 FROM seq WHERE n<100010)
             INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
             SELECT n,
                    printf('/scope/dir_%03d/file_%06d.txt', n%200, n),
                    printf('file_%06d.txt', n),
                    'file','local',
                    printf('file_%06d.txt', n),
                    '','',
                    printf('/scope/dir_%03d/file_%06d.txt', n%200, n),
                    1700000000 + n
             FROM seq;
             INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
             VALUES
               (200001, '/scope/src/NameFast.rs', 'NameFast.rs', 'file', 'local', 'namefast.rs', '', '', '/scope/src/namefast.rs', 1700200001),
               (200002, '/scope/docs/document.pdf', 'document.pdf', 'file', 'local', 'document.pdf', '', '', '/scope/docs/document.pdf', 1700200002);
             COMMIT;
             UPDATE info SET value=CAST(value AS INTEGER)+1 WHERE key='name_generation';",
        )
        .unwrap();
    writer.execute_batch(&trigger_sql).unwrap();

    let mut session = SearchSession::open(&db).unwrap();
    wait_ready(&mut session, "file_099999");
    let before = session.name_index_stats().unwrap();
    assert!(before.total_rows >= 100_000);
    let fallbacks_before = before.disk_fallbacks;

    // Warm up the persistent worker pool once, then measure 20 searches across exact, acronym, and typo.
    let _ = session.search("file_099999", Mode::Name, 20).unwrap();

    let t_exact = Instant::now();
    for _ in 0..20 {
        let hits = session.search("file_099999", Mode::Name, 20).unwrap();
        assert_eq!(hits[0].name, "file_099999.txt");
    }
    let exact_avg = t_exact.elapsed() / 20;

    let t_acronym = Instant::now();
    let nf_hits = session.search("nf", Mode::Name, 20).unwrap();
    let acronym_elapsed = t_acronym.elapsed();
    assert!(nf_hits.iter().any(|h| h.name == "NameFast.rs"));

    let t_typo = Instant::now();
    let typo_hits = session.search("docment", Mode::Name, 20).unwrap();
    let typo_elapsed = t_typo.elapsed();
    assert!(typo_hits.iter().any(|h| h.name == "document.pdf"));

    // Incremental single-file delta on 100k-entry index must patch with ZERO disk fallback.
    insert_row(
        &writer,
        200_003,
        "/scope/src/LiveDeltaHotPath.rs",
        "LiveDeltaHotPath.rs",
        1_700_300_000,
    );
    let t_delta = Instant::now();
    let delta_hits = session.search("LiveDeltaHotPath", Mode::Name, 10).unwrap();
    let delta_elapsed = t_delta.elapsed();
    assert_eq!(delta_hits.len(), 1);
    assert_eq!(delta_hits[0].name, "LiveDeltaHotPath.rs");
    assert_eq!(
        session.name_index_stats().unwrap().disk_fallbacks,
        fallbacks_before,
        "100k catalog single-file delta must NOT fall back to SQLite"
    );

    eprintln!(
        "[perf 100k] exact_avg={exact_avg:?}, acronym={acronym_elapsed:?}, typo={typo_elapsed:?}, delta+search={delta_elapsed:?}"
    );
}
