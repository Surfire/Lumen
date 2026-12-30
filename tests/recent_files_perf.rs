use lumen::{Mode, Scope, SearchSession, scan};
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

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str()
            && let Some(stripped) = s.strip_prefix(r"\\?\")
            && !stripped.starts_with("UNC\\")
        {
            return PathBuf::from(stripped);
        }
    }
    path
}

impl TempCatalog {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "lumen-recent-perf-{}-{tag}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self {
            dir: strip_windows_verbatim(fs::canonicalize(&dir).unwrap()),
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

fn insert_item(
    conn: &Connection,
    id: i64,
    path: &str,
    display: &str,
    kind: &str,
    availability: &str,
    mtime: i64,
) {
    let name = display.to_lowercase();
    let searchable_path = path.to_lowercase();
    conn.execute(
        "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
         VALUES(?1,?2,?3,?4,?5,?6,'','',?7,?8)",
        params![
            id,
            path,
            display,
            kind,
            availability,
            name,
            searchable_path,
            mtime
        ],
    )
    .unwrap();
}

fn percentile_us(samples: &mut [Duration], pct: f64) -> f64 {
    assert!(!samples.is_empty());
    samples.sort_unstable();
    let idx = (((samples.len() - 1) as f64) * pct).round() as usize;
    samples[idx.min(samples.len() - 1)].as_secs_f64() * 1_000_000.0
}

#[test]
fn recent_files_parity_excludes_provider_placeholder_noise_directory_zero_mtime_and_tombstones() {
    let cat = TempCatalog::new("parity");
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

    let writer = Connection::open(&db).unwrap();
    writer
        .execute_batch("PRAGMA synchronous = OFF; PRAGMA temp_store = MEMORY; BEGIN IMMEDIATE;")
        .unwrap();
    // 5 valid local files (mtime 2_000_000_101..=105, newer than seed.txt)
    for i in 1..=5_i64 {
        let display = format!("local_{i}.txt");
        let path = root.join(&display).display().to_string();
        insert_item(
            &writer,
            100 + i,
            &path,
            &display,
            "file",
            "local",
            2_000_000_100 + i,
        );
    }
    // Disallowed entries with strictly HIGHER mtimes than all valid local files:
    insert_item(
        &writer,
        201,
        &root.join("cloud_provider.pdf").display().to_string(),
        "cloud_provider.pdf",
        "file",
        "provider_metadata_only",
        2_000_000_901,
    );
    insert_item(
        &writer,
        202,
        &root.join("cloud_placeholder.pdf").display().to_string(),
        "cloud_placeholder.pdf",
        "file",
        "placeholder",
        2_000_000_902,
    );
    insert_item(
        &writer,
        203,
        &root.join("recent_dir").display().to_string(),
        "recent_dir",
        "directory",
        "local",
        2_000_000_903,
    );
    insert_item(
        &writer,
        204,
        &root
            .join("node_modules")
            .join("pkg")
            .join("index.js")
            .display()
            .to_string(),
        "index.js",
        "file",
        "local",
        2_000_000_904,
    );
    insert_item(
        &writer,
        205,
        &root.join("zero_mtime.txt").display().to_string(),
        "zero_mtime.txt",
        "file",
        "local",
        0,
    );
    let to_delete_path = root.join("will_be_deleted.txt").display().to_string();
    insert_item(
        &writer,
        206,
        &to_delete_path,
        "will_be_deleted.txt",
        "file",
        "local",
        2_000_000_906,
    );
    writer.execute_batch("COMMIT;").unwrap();

    let mut warm = SearchSession::open(&db).unwrap();
    wait_ready(&mut warm, "local_1");

    // Before delete: `will_be_deleted.txt` is #1; provider/placeholder/dir/noise/zero_mtime are excluded.
    let before = warm.recent_files(5).unwrap();
    let before_names: Vec<&str> = before.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(
        before_names,
        vec![
            "will_be_deleted.txt",
            "local_5.txt",
            "local_4.txt",
            "local_3.txt",
            "local_2.txt"
        ]
    );

    // Tombstone `will_be_deleted.txt` via item_delta trigger.
    writer
        .execute("DELETE FROM item WHERE id = 206", [])
        .unwrap();

    let after = warm.recent_files(5).unwrap();
    let after_names: Vec<&str> = after.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(
        after_names,
        vec![
            "local_5.txt",
            "local_4.txt",
            "local_3.txt",
            "local_2.txt",
            "local_1.txt"
        ]
    );

    // Delete the node_modules row and verify exact SQL parity for local availability & exclusions.
    writer
        .execute("DELETE FROM item WHERE id = 204", [])
        .unwrap();
    let mut sql_only = SearchSession::open_with_names(&db, false).unwrap();
    let sql_hits = sql_only.recent_files(5).unwrap();
    let warm_hits = warm.recent_files(5).unwrap();
    let sql_names: Vec<&str> = sql_hits.iter().map(|h| h.name.as_str()).collect();
    let warm_names: Vec<&str> = warm_hits.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(warm_names, sql_names);
}

#[test]
fn recent_files_cache_invalidates_on_scope_mtime_and_delete_deltas() {
    let cat = TempCatalog::new("cache-invalidation");
    let root = cat.dir.join("workspace");
    let hidden_dir = root.join(".hidden_notes");
    fs::create_dir_all(&hidden_dir).unwrap();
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
    writer
        .execute_batch("PRAGMA synchronous = OFF; PRAGMA temp_store = MEMORY; BEGIN IMMEDIATE;")
        .unwrap();
    for i in 1..=6_i64 {
        let display = format!("doc_{i}.txt");
        let path = root.join(&display).display().to_string();
        insert_item(
            &writer,
            300 + i,
            &path,
            &display,
            "file",
            "local",
            1_800_000_200 + i,
        );
    }
    let hidden_path = hidden_dir.join("secret_top.md").display().to_string();
    insert_item(
        &writer,
        399,
        &hidden_path,
        "secret_top.md",
        "file",
        "local",
        1_800_009_999,
    );
    writer.execute_batch("COMMIT;").unwrap();

    let mut session = SearchSession::open(&db).unwrap();
    wait_ready(&mut session, "doc_1");

    // Warm the O(1) recent_cache twice.
    let first = session.recent_files(5).unwrap();
    let second = session.recent_files(5).unwrap();
    assert_eq!(first[0].name, "doc_6.txt");
    assert_eq!(second[0].name, "doc_6.txt");
    assert!(
        !first.iter().any(|h| h.name == "secret_top.md"),
        "hidden dir file should be NOISE-excluded before scope update"
    );

    // 1. mtime update via item_delta immediately invalidates recent_cache.
    writer
        .execute("UPDATE item SET mtime = 1800000900 WHERE id = 301", [])
        .unwrap();
    let after_mtime = session.recent_files(5).unwrap();
    assert_eq!(
        after_mtime[0].name, "doc_1.txt",
        "mtime update must invalidate O(1) recent cache immediately"
    );

    // 2. delete via item_delta immediately invalidates recent_cache.
    writer
        .execute("DELETE FROM item WHERE id = 301", [])
        .unwrap();
    let after_delete = session.recent_files(5).unwrap();
    assert_eq!(
        after_delete[0].name, "doc_6.txt",
        "delete delta must invalidate O(1) recent cache immediately"
    );

    // 3. info.scope change immediately invalidates recent_cache via scope_hash.
    let updated_scope = Scope {
        roots: vec![root.clone(), hidden_dir.clone()],
        ..Scope::default()
    };
    let scope_json = serde_json::to_string(&updated_scope).unwrap();
    writer
        .execute(
            "INSERT INTO info(key,value) VALUES('scope', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [scope_json],
        )
        .unwrap();
    let after_scope = session.recent_files(5).unwrap();
    assert_eq!(
        after_scope[0].name, "secret_top.md",
        "info.scope change must invalidate O(1) recent cache immediately"
    );
}

#[test]
fn recent_files_if_ready_returns_none_when_cold_and_some_when_warm() {
    let cat = TempCatalog::new("if-ready");
    let root = cat.dir.join("workspace");
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("alpha.txt"), "alpha").unwrap();
    let db = cat.db();
    scan(
        &db,
        &Scope {
            roots: vec![root.clone()],
            ..Scope::default()
        },
    )
    .unwrap();

    // Session without NameFast is always cold -> Ok(None), never blocks on SQL.
    let mut no_names = SearchSession::open_with_names(&db, false).unwrap();
    assert!(no_names.recent_files_if_ready(5).unwrap().is_none());

    // Warm session returns Ok(Some(hits)) matching recent_files(5).
    let mut warm = SearchSession::open(&db).unwrap();
    wait_ready(&mut warm, "alpha");
    let ready_hits = warm
        .recent_files_if_ready(5)
        .unwrap()
        .expect("warm index should be ready");
    let direct_hits = warm.recent_files(5).unwrap();
    assert_eq!(
        ready_hits.iter().map(|h| &h.path).collect::<Vec<_>>(),
        direct_hits.iter().map(|h| &h.path).collect::<Vec<_>>()
    );
}

#[test]
fn recent_files_benchmark_100k_sql_vs_warm_vs_cached() {
    let cat = TempCatalog::new("bench-100k");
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

    // Insert 100,002 synthetic records with incremental triggers kept intact!
    let writer = Connection::open(&db).unwrap();
    let trigger_count: i64 = writer
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='trigger' AND name='item_name_generation_insert'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        trigger_count, 1,
        "incremental item_delta trigger must remain intact"
    );

    writer
        .execute_batch("PRAGMA synchronous = OFF; PRAGMA temp_store = MEMORY; BEGIN IMMEDIATE;")
        .unwrap();
    {
        let mut stmt = writer
            .prepare(
                "INSERT INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,?3,'file',?4,?5,'','',?6,?7)",
            )
            .unwrap();
        for i in 1..=100_000_i64 {
            let display = format!("file_{i:06}.txt");
            let path = root.join(&display).display().to_string();
            let name = display.to_lowercase();
            let searchable_path = path.to_lowercase();
            stmt.execute(params![
                1000 + i,
                path,
                display,
                "local",
                name,
                searchable_path,
                2_000_000_000 + i
            ])
            .unwrap();
        }
        // 2 cloud-only entries with highest mtime (must be excluded by both SQL and NameIndex).
        let prov_path = root.join("cloud_provider_newest.pdf").display().to_string();
        stmt.execute(params![
            200_001_i64,
            &prov_path,
            "cloud_provider_newest.pdf",
            "provider_metadata_only",
            "cloud_provider_newest.pdf",
            prov_path.to_lowercase(),
            2_100_000_001_i64
        ])
        .unwrap();
        let ph_path = root
            .join("cloud_placeholder_newest.pdf")
            .display()
            .to_string();
        stmt.execute(params![
            200_002_i64,
            &ph_path,
            "cloud_placeholder_newest.pdf",
            "placeholder",
            "cloud_placeholder_newest.pdf",
            ph_path.to_lowercase(),
            2_100_000_002_i64
        ])
        .unwrap();
    }
    writer.execute_batch("COMMIT;").unwrap();

    // 1. SQL baseline (`recent_files_sql`).
    let mut sql_session = SearchSession::open_with_names(&db, false).unwrap();
    let sql_top5 = sql_session.recent_files(5).unwrap();
    let sql_names: Vec<String> = sql_top5.iter().map(|h| h.name.clone()).collect();
    assert_eq!(
        sql_names,
        vec![
            "file_100000.txt",
            "file_099999.txt",
            "file_099998.txt",
            "file_099997.txt",
            "file_099996.txt"
        ]
    );
    let mut sql_samples = Vec::with_capacity(15);
    for _ in 0..15 {
        let t0 = Instant::now();
        let hits = sql_session.recent_files(5).unwrap();
        sql_samples.push(t0.elapsed());
        assert_eq!(hits.len(), 5);
    }

    // 2. Warm NameIndex: first call (cache miss -> full 100k SoA scan).
    let mut warm_session = SearchSession::open(&db).unwrap();
    wait_ready(&mut warm_session, "file_100000");
    let t_first = Instant::now();
    let warm_top5 = warm_session.recent_files(5).unwrap();
    let first_call_dur = t_first.elapsed();
    let warm_names: Vec<String> = warm_top5.iter().map(|h| h.name.clone()).collect();
    assert_eq!(
        warm_names, sql_names,
        "warm NameIndex Top-5 must match SQL baseline"
    );

    // Measure 15 warm-miss scans by bumping a low-mtime row via item_delta each iteration.
    let mut warm_miss_samples = Vec::with_capacity(15);
    warm_miss_samples.push(first_call_dur);
    for iter in 1..15_i64 {
        writer
            .execute(
                "UPDATE item SET mtime = ?1 WHERE id = 1001",
                [2_000_000_001 + iter],
            )
            .unwrap();
        let t0 = Instant::now();
        let hits = warm_session.recent_files(5).unwrap();
        warm_miss_samples.push(t0.elapsed());
        assert_eq!(
            hits.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            sql_names.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    // 3. O(1) cached repeat calls.
    let mut cached_samples = Vec::with_capacity(200);
    for _ in 0..200 {
        let t0 = Instant::now();
        let hits = warm_session.recent_files_if_ready(5).unwrap().unwrap();
        cached_samples.push(t0.elapsed());
        assert_eq!(
            hits.iter().map(|h| h.name.as_str()).collect::<Vec<_>>(),
            sql_names.iter().map(String::as_str).collect::<Vec<_>>()
        );
    }

    let sql_p50 = percentile_us(&mut sql_samples, 0.50);
    let sql_p95 = percentile_us(&mut sql_samples, 0.95);
    let warm_p50 = percentile_us(&mut warm_miss_samples, 0.50);
    let warm_p95 = percentile_us(&mut warm_miss_samples, 0.95);
    let cached_p50 = percentile_us(&mut cached_samples, 0.50);
    let cached_p95 = percentile_us(&mut cached_samples, 0.95);

    println!(
        "[recent_files_perf 100k] SQL: p50={sql_p50:.1}us p95={sql_p95:.1}us | Warm-RAM-scan: p50={warm_p50:.1}us p95={warm_p95:.1}us | O(1)-cached: p50={cached_p50:.1}us p95={cached_p95:.1}us"
    );
}
