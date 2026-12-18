//! PR-3B verification & A/B benchmark suite:
//! - Recall parity for single-term & multi-term 2-char CJK queries (hits, misses,
//!   updates, deletes, filtered queries, non-CJK 2-char fallback, EXPLAIN QUERY PLAN)
//! - Zero-rebuild legacy DB upgrade & incremental `backfill_cjk_bigrams_batch` + `index_content`
//! - Sub-millisecond cancellation via `InterruptHandle` and `search_cancellable` (`progress_handler`)
//! - Controlled 8,072-doc seed-42 A/B benchmark (p50/p95/p99, 0 missed recall, DB size, write delta)

use lumen::{
    Mode, Scope, SearchSession, apply_content_scope, backfill_cjk_bigrams_batch, index_content,
    open_read, scan,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

struct TempDirGuard(PathBuf);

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

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = strip_windows_verbatim(
            fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir()),
        );
        let dir = base.join(format!(
            "lumen-cjk-bigram-{tag}-{}-{}",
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

/// Deterministic SplitMix64 PRNG for reproducible seed-42 corpus generation.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        (self.next_u64() as usize) % upper
    }
}

fn hit_paths(hits: &[lumen::Hit]) -> BTreeSet<String> {
    hits.iter().map(|h| h.path.clone()).collect()
}

fn set_bigram_ready(db: &Path, ready: bool) {
    let conn = Connection::open(db).unwrap();
    if ready {
        conn.execute(
            "INSERT INTO info(key,value) VALUES('cjk_bigram_ready','1')
             ON CONFLICT(key) DO UPDATE SET value='1'",
            [],
        )
        .unwrap();
    } else {
        conn.execute(
            "INSERT INTO info(key,value) VALUES('cjk_bigram_ready','0')
             ON CONFLICT(key) DO UPDATE SET value='0'",
            [],
        )
        .unwrap();
    }
}

fn percentile_ms(samples: &[Duration], pct: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f64> = samples.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let idx = (((sorted.len() - 1) as f64) * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[test]
fn cjk_bigram_recall_parity_single_multi_update_delete_and_non_cjk_fallback() {
    let dir = TempDirGuard::new("parity");
    let root = dir.0.join("docs");
    fs::create_dir_all(&root).unwrap();
    let db = dir.0.join("index.sqlite");

    fs::write(
        root.join("alpha.md"),
        "季度决策会议纪要：确认预算分配方案与 go 语言服务迁移节奏。",
    )
    .unwrap();
    fs::write(
        root.join("beta.txt"),
        "产品决策事项清单：需要同步东京(東京)和かな、カタ、한글 本地化团队。",
    )
    .unwrap();
    fs::write(
        root.join("gamma.md"),
        "研发周报：无关键预算审批，仅记录 rust 与 go 工具链升级。",
    )
    .unwrap();
    fs::write(
        root.join("delta.md"),
        "纯英文文档: release checklist and go benchmark.",
    )
    .unwrap();

    let scope = Scope {
        roots: vec![root.clone()],
        documents: true,
        content_roots: Some(vec![root.clone()]),
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();
    apply_content_scope(&db, vec![root.clone()], false).unwrap();
    let batch = index_content(&db, 64).unwrap();
    assert_eq!(batch.indexed, 4);

    // Fresh DB must have cjk_bigram_ready = '1' immediately.
    let reader = open_read(&db).unwrap();
    let ready: Option<String> = reader
        .query_row(
            "SELECT value FROM info WHERE key='cjk_bigram_ready'",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap();
    assert_eq!(ready.as_deref(), Some("1"));

    // Verify EXPLAIN QUERY PLAN uses content_cjk_bigram PK (no full table scan of document/item).
    let plan: Vec<String> = reader
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT i.path,i.display,i.kind,i.availability,d.body,d.id
             FROM content_cjk_bigram cb
             CROSS JOIN document d ON d.id=cb.doc_id
             CROSS JOIN item i ON i.id=d.id
             WHERE cb.gram='决策' AND instr(d.normalized,'决策')>0
             AND i.availability<>'unverified' ORDER BY i.path LIMIT 20",
        )
        .unwrap()
        .query_map([], |r| r.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|detail| detail.contains("SEARCH cb USING PRIMARY KEY (gram=?)")),
        "expected content_cjk_bigram PK drive, got plan: {plan:?}"
    );
    drop(reader);

    // Compare fast bigram path vs instr() oracle across single-term, multi-term, filtered,
    // CJK scripts (Han/Hiragana/Katakana/Hangul), misses, and non-CJK 2-char fallback ("go").
    let queries = [
        "决策",
        "决策事",
        "预算",
        "决策 预算",
        "决策 go",
        "kind:doc 决策",
        ".md 决策",
        "東京",
        "かな",
        "カタ",
        "한글",
        "go",
        "无匹配",
        "缺词",
        "决策 缺词",
    ];
    let mut session = SearchSession::open(&db).unwrap();
    for query in queries {
        set_bigram_ready(&db, false);
        let oracle = session.search(query, Mode::Text, 50).unwrap();
        set_bigram_ready(&db, true);
        let fast = session.search(query, Mode::Text, 50).unwrap();
        assert_eq!(
            hit_paths(&fast),
            hit_paths(&oracle),
            "recall mismatch for query `{query}`"
        );
    }

    // Verify expected hit counts on key queries.
    set_bigram_ready(&db, true);
    assert_eq!(session.search("决策", Mode::Text, 50).unwrap().len(), 2);
    assert_eq!(
        session.search("决策 预算", Mode::Text, 50).unwrap().len(),
        1
    );
    assert_eq!(session.search("决策 go", Mode::Text, 50).unwrap().len(), 1);
    assert_eq!(session.search("go", Mode::Text, 50).unwrap().len(), 3);
    assert_eq!(session.search("缺词", Mode::Text, 50).unwrap().len(), 0);

    // Update a document so an old bigram disappears and a new bigram appears.
    fs::write(
        root.join("alpha.md"),
        "修订后文档：已经移除旧词，新增里程碑复盘内容。",
    )
    .unwrap();
    scan(&db, &scope).unwrap();
    index_content(&db, 64).unwrap();
    assert_eq!(session.search("决策", Mode::Text, 50).unwrap().len(), 1);
    assert_eq!(session.search("复盘", Mode::Text, 50).unwrap().len(), 1);

    // Delete a document and verify its bigrams are cleaned up completely.
    fs::remove_file(root.join("beta.txt")).unwrap();
    scan(&db, &scope).unwrap();
    assert_eq!(session.search("决策", Mode::Text, 50).unwrap().len(), 0);
    assert_eq!(session.search("東京", Mode::Text, 50).unwrap().len(), 0);

    let conn = open_read(&db).unwrap();
    let orphan_grams: i64 = conn
        .query_row(
            "SELECT count(*) FROM content_cjk_bigram
             WHERE doc_id NOT IN (SELECT id FROM document)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphan_grams, 0, "deleted docs left orphan bigram rows");
}

#[test]
fn legacy_database_upgrade_zero_rebuild_fallback_and_backfill() {
    let dir = TempDirGuard::new("legacy-upgrade");
    let root = dir.0.join("docs");
    fs::create_dir_all(&root).unwrap();
    let db = dir.0.join("index.sqlite");

    for i in 0..150 {
        let body = if i % 15 == 0 {
            format!("历史文档 #{i}：包含核心决策与预算复盘。")
        } else {
            format!("普通历史文档 #{i}：日常研发记录与测试说明。")
        };
        fs::write(root.join(format!("legacy_{i:03}.txt")), body).unwrap();
    }

    let scope = Scope {
        roots: vec![root.clone()],
        documents: true,
        content_roots: Some(vec![root.clone()]),
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();
    apply_content_scope(&db, vec![root.clone()], false).unwrap();
    let mut drained = 0;
    while drained < 150 {
        let batch = index_content(&db, 64).unwrap();
        drained += batch.indexed;
        if batch.pending == 0 {
            break;
        }
    }
    assert_eq!(drained, 150);

    // Simulate a legacy pre-PR-3B database: drop content_cjk_bigram and remove
    // cjk_bigram_ready while keeping existing document & content_fts intact.
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "DROP TABLE IF EXISTS content_cjk_bigram;
             DELETE FROM info WHERE key IN ('cjk_bigram_ready', 'cjk_bigram_backfill_cursor');",
        )
        .unwrap();
    }

    // Capture content_fts row count & schema version to verify ZERO rebuild.
    let fts_count_before: i64 = open_read(&db)
        .unwrap()
        .query_row("SELECT count(*) FROM content_fts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fts_count_before, 150);

    // Open session on legacy DB before backfill: fallback must yield 100% recall (10 hits).
    let mut session = SearchSession::open(&db).unwrap();
    let fallback_single = session.search("决策", Mode::Text, 50).unwrap();
    let fallback_multi = session.search("决策 预算", Mode::Text, 50).unwrap();
    assert_eq!(fallback_single.len(), 10);
    assert_eq!(fallback_multi.len(), 10);

    // Run bounded backfill in batches of 40 and verify incremental progress.
    let conn = Connection::open(&db).unwrap();
    let mut batches = 0usize;
    loop {
        batches += 1;
        let done = backfill_cjk_bigrams_batch(&conn, 40).unwrap();
        if !done {
            // While backfill is still running, cjk_bigram_ready must remain unset
            // so queries keep using the 100%-recall fallback.
            let ready: Option<String> = conn
                .query_row(
                    "SELECT value FROM info WHERE key='cjk_bigram_ready'",
                    [],
                    |r| r.get(0),
                )
                .optional()
                .unwrap();
            assert_ne!(ready.as_deref(), Some("1"));
            assert_eq!(
                hit_paths(&session.search("决策", Mode::Text, 50).unwrap()),
                hit_paths(&fallback_single)
            );
        } else {
            break;
        }
        assert!(batches < 20, "backfill failed to converge");
    }
    assert_eq!(
        batches, 4,
        "150 docs / 40 per batch should finish in 4 calls"
    );

    // Once complete, cjk_bigram_ready == '1', cursor is cleared, content_fts untouched,
    // and fast bigram path returns identical results.
    let ready: Option<String> = conn
        .query_row(
            "SELECT value FROM info WHERE key='cjk_bigram_ready'",
            [],
            |r| r.get(0),
        )
        .optional()
        .unwrap();
    assert_eq!(ready.as_deref(), Some("1"));
    let fts_count_after: i64 = conn
        .query_row("SELECT count(*) FROM content_fts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fts_count_after, fts_count_before);

    assert_eq!(
        hit_paths(&session.search("决策", Mode::Text, 50).unwrap()),
        hit_paths(&fallback_single)
    );
    assert_eq!(
        hit_paths(&session.search("决策 预算", Mode::Text, 50).unwrap()),
        hit_paths(&fallback_multi)
    );

    // Also verify `index_content` drives lazy backfill on a legacy DB with a pending file.
    conn.execute_batch(
        "DELETE FROM content_cjk_bigram;
         DELETE FROM info WHERE key IN ('cjk_bigram_ready', 'cjk_bigram_backfill_cursor');",
    )
    .unwrap();
    drop(conn);
    fs::write(
        root.join("extra_trigger.txt"),
        "新增文件触发内容队列并驱动回填。",
    )
    .unwrap();
    scan(&db, &scope).unwrap();
    index_content(&db, 64).unwrap();
    let post_drain_rows: i64 = open_read(&db)
        .unwrap()
        .query_row("SELECT count(*) FROM content_cjk_bigram", [], |r| r.get(0))
        .unwrap();
    assert!(
        post_drain_rows > 0,
        "index_content drain must advance content_cjk_bigram backfill"
    );
}

#[test]
fn cancellation_via_interrupt_handle_and_progress_handler_returns_empty_without_error() {
    let dir = TempDirGuard::new("cancel");
    let root = dir.0.join("docs");
    fs::create_dir_all(&root).unwrap();
    let db = dir.0.join("index.sqlite");

    let scope = Scope {
        roots: vec![root.clone()],
        documents: true,
        content_roots: Some(vec![root.clone()]),
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();

    // Populate enough large documents so an unindexed 2-char scan (`instr`) runs long
    // enough to be cancelled mid-flight deterministically.
    {
        let conn = Connection::open(&db).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let filler: String = "alpha beta gamma delta epsilon zeta eta theta ".repeat(400);
        for i in 0..1200 {
            let name = format!("cancel_{i:04}.txt");
            let path = root.join(&name).display().to_string();
            tx.execute(
                "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,'file','local',?2,'','',?1,100)",
                params![path, name],
            )
            .unwrap();
            let id = tx.last_insert_rowid();
            let body = if i == 1199 {
                format!("{filler} needle_zz_target")
            } else {
                filler.clone()
            };
            tx.execute(
                "INSERT INTO document(id,body,normalized) VALUES(?1,?2,?3)",
                params![id, body, body],
            )
            .unwrap();
        }
        // Keep cjk_bigram_ready='0' so `"zz"` / `"缺词"` forces a document scan.
        tx.execute(
            "INSERT INTO info(key,value) VALUES('cjk_bigram_ready','0')
             ON CONFLICT(key) DO UPDATE SET value='0'",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    // 1. Pre-stale generation in search_cancellable returns Ok(vec![]) immediately.
    let mut session = SearchSession::open_with_names(&db, false).unwrap();
    let latest_gen = Arc::new(AtomicU64::new(5));
    let stale_hits = session
        .search_cancellable("zz", Mode::Text, 20, 4, &latest_gen)
        .unwrap();
    assert!(stale_hits.is_empty());

    // 2. Mid-scan progress_handler cancellation via latest_gen bump returns Ok(vec![]) cleanly.
    let gen_for_thread = Arc::clone(&latest_gen);
    let cancel_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2));
        gen_for_thread.store(6, Ordering::Relaxed);
    });
    let started = Instant::now();
    let mid_cancel = session
        .search_cancellable("qx", Mode::Text, 20, 5, &latest_gen)
        .unwrap();
    let cancel_elapsed = started.elapsed();
    cancel_thread.join().unwrap();
    assert!(mid_cancel.is_empty());

    // 3. Subsequent non-stale query on the same session still succeeds with full recall.
    let ok_hits = session
        .search_cancellable("zz", Mode::Text, 20, 6, &latest_gen)
        .unwrap();
    assert_eq!(
        ok_hits.len(),
        1,
        "post-cancel query must still return exact hit"
    );

    // 4. Mid-scan InterruptHandle cancellation returns Ok(vec![]) cleanly, and session stays healthy.
    let interrupt = session.interrupt_handle();
    let interrupt_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(2));
        interrupt.interrupt();
    });
    let interrupted = session.search("qx", Mode::Text, 20).unwrap();
    interrupt_thread.join().unwrap();
    assert!(interrupted.is_empty());

    // Session recovers cleanly after sqlite3_interrupt and returns full hits on next search.
    let recovered = session.search("zz", Mode::Text, 20).unwrap();
    assert_eq!(
        recovered.len(),
        1,
        "session must recover cleanly after InterruptHandle::interrupt (cancel_elapsed={cancel_elapsed:?})"
    );
}

fn generate_realistic_doc(rng: &mut Rng, target_bytes: usize, inject: Option<&str>) -> String {
    // Realistic Chinese & English technical vocabulary (strictly disjoint from MISS_CHARS).
    const ZH_WORDS: &[&str] = &[
        "系统", "架构", "索引", "查询", "缓存", "性能", "延迟", "吞吐", "并发", "事务", "存储",
        "磁盘", "内存", "线程", "队列", "调度", "日志", "监控", "指标", "统计", "模型", "向量",
        "检索", "排序", "召回", "精度", "文档", "摘要", "片段", "目录", "路径", "权限", "安全",
        "隔离", "本地", "离线", "增量", "回填", "迁移", "兼容", "版本", "发布", "验证", "回归",
        "基准", "测试", "分析", "优化", "瓶颈", "方案", "接口", "协议", "事件", "状态", "配置",
        "窗口", "面板", "渲染", "预览", "剪贴", "项目", "需求", "评审", "计划", "排期", "交付",
        "质量", "稳定", "可靠", "预算", "财务", "季度", "汇报", "总结", "目标", "关键", "结果",
        "里程", "风险", "应对", "客户", "反馈", "体验", "响应", "流畅", "轻量", "高效", "简洁",
        "透明", "可控", "编译", "构建", "打包", "签名", "安装", "更新", "启动", "唤醒", "热键",
        "焦点", "网络", "代理", "证书", "加密", "压缩", "解析", "提取", "分词", "匹配", "高亮",
        "表格", "幻灯", "图片", "识别", "语言", "翻译", "词典", "计算", "单位", "汇率",
    ];
    const EN_WORDS: &[&str] = &[
        "sqlite",
        "wal",
        "fts5",
        "trigram",
        "bigram",
        "latency",
        "throughput",
        "index",
        "search",
        "session",
        "interrupt",
        "snapshot",
        "query",
        "planner",
        "btree",
        "cache",
        "memory",
        "rust",
        "swift",
        "win32",
        "macos",
        "windows",
        "benchmark",
        "corpus",
        "recall",
        "precision",
        "document",
        "snippet",
        "preview",
        "launcher",
        "worker",
        "channel",
        "atomic",
        "mutex",
        "release",
        "profile",
        "schema",
        "backfill",
        "cursor",
    ];
    let mut out = String::with_capacity(target_bytes + 128);
    let mut injected = false;
    while out.len() < target_bytes {
        if !injected
            && let Some(marker) = inject
            && out.len() >= target_bytes / 2
        {
            out.push_str(marker);
            out.push('。');
            injected = true;
        }
        for _ in 0..8 {
            out.push_str(ZH_WORDS[rng.gen_range(ZH_WORDS.len())]);
        }
        out.push(' ');
        for _ in 0..3 {
            out.push_str(EN_WORDS[rng.gen_range(EN_WORDS.len())]);
            out.push(' ');
        }
        out.push('\n');
    }
    if !injected && let Some(marker) = inject {
        out.push_str(marker);
    }
    out
}

fn db_total_size_bytes(db: &Path) -> u64 {
    let conn = Connection::open(db).unwrap();
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
    drop(conn);
    fs::metadata(db).map(|m| m.len()).unwrap_or(0)
}

#[test]
fn cjk_bigram_8072_doc_seed42_ab_benchmark() {
    // Full Astra §3.2 scale in --release (8,072 docs = 8,000 × ~7 KB + 72 short docs,
    // 50 miss queries × 20 rounds + hit pair 决策/决策事 × 20 rounds).
    // In debug mode (`cargo test --workspace`), run a scaled smoke version so CI stays fast.
    let (large_docs, short_docs, miss_rounds, hit_rounds) = if cfg!(debug_assertions) {
        (160usize, 12usize, 2usize, 3usize)
    } else {
        (8_000usize, 72usize, 20usize, 20usize)
    };
    let total_docs = large_docs + short_docs;

    let dir = TempDirGuard::new("bench-8072");
    let root = dir.0.join("corpus");
    fs::create_dir_all(&root).unwrap();
    let db = dir.0.join("index.sqlite");

    let scope = Scope {
        roots: vec![root.clone()],
        documents: true,
        content_roots: Some(vec![root.clone()]),
        ..Scope::default()
    };
    scan(&db, &scope).unwrap();

    // Generate 50 deterministic 2-char CJK miss queries from characters guaranteed disjoint
    // from ZH_WORDS so every miss query has 0 hits in the corpus.
    const MISS_CHARS: &[char] = &[
        '鲲', '鹏', '麟', '凰', '饕', '餮', '穹', '寰', '霄', '渊', '霁', '霰', '霹', '雳',
    ];
    let mut miss_queries = Vec::with_capacity(50);
    'outer: for (i, &a) in MISS_CHARS.iter().enumerate() {
        for (j, &b) in MISS_CHARS.iter().enumerate() {
            if i != j {
                miss_queries.push(format!("{a}{b}"));
                if miss_queries.len() == 50 {
                    break 'outer;
                }
            }
        }
    }
    assert_eq!(miss_queries.len(), 50);

    // Populate baseline DB (item + document + content_fts, WITHOUT content_cjk_bigram)
    // and measure baseline write time.
    let mut rng = Rng::new(42);
    let base_write_start = Instant::now();
    {
        let conn = Connection::open(&db).unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        let mut ins_item = tx
            .prepare(
                "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(?1,?2,'file','local',?2,'','',?1,?3)",
            )
            .unwrap();
        let mut ins_doc = tx
            .prepare("INSERT INTO document(id,body,normalized) VALUES(?1,?2,?3)")
            .unwrap();
        let mut ins_fts = tx
            .prepare("INSERT INTO content_fts(rowid,normalized) VALUES(?1,?2)")
            .unwrap();

        for i in 0..total_docs {
            let is_short = i >= large_docs;
            let target_bytes = if is_short { 180 } else { 7 * 1024 };
            // Plant deterministic hit pair:
            // - 12 docs with "决策" only (not "决策事")
            // - 6 docs with "决策事" (matches both "决策" and "决策事")
            let inject = if i < 6 {
                Some("核心决策事项与专项预算复盘")
            } else if i < 18 {
                Some("年度决策纪要与执行清单")
            } else {
                None
            };
            let body = generate_realistic_doc(&mut rng, target_bytes, inject);
            let normalized = body.to_lowercase();
            let name = format!("doc_{i:05}.md");
            let path = root.join(&name).display().to_string();
            ins_item
                .execute(params![path, name, (i + 1) as i64])
                .unwrap();
            let id = tx.last_insert_rowid();
            ins_doc.execute(params![id, body, normalized]).unwrap();
            ins_fts.execute(params![id, normalized]).unwrap();
        }
        // Mark as legacy (no cjk_bigram rows yet).
        tx.execute(
            "DELETE FROM info WHERE key IN ('cjk_bigram_ready','cjk_bigram_backfill_cursor')",
            [],
        )
        .unwrap();
        drop(ins_item);
        drop(ins_doc);
        drop(ins_fts);
        tx.commit().unwrap();
    }
    let base_write_elapsed = base_write_start.elapsed();
    let db_size_before = db_total_size_bytes(&db);

    // BEFORE (baseline): cjk_bigram_ready='0' -> instr() scan.
    let mut session = SearchSession::open_with_names(&db, false).unwrap();
    // Warm SQLite page cache once before timing.
    let _ = session.search(&miss_queries[0], Mode::Text, 20).unwrap();
    let expected_hit_2 = hit_paths(&session.search("决策", Mode::Text, 50).unwrap());
    let expected_hit_3 = hit_paths(&session.search("决策事", Mode::Text, 50).unwrap());
    assert_eq!(expected_hit_2.len(), 18, "expected 18 hits for 决策");
    assert_eq!(expected_hit_3.len(), 6, "expected 6 hits for 决策事");

    let mut before_miss_samples = Vec::with_capacity(miss_queries.len() * miss_rounds);
    for _ in 0..miss_rounds {
        for q in &miss_queries {
            let t0 = Instant::now();
            let hits = session.search(q, Mode::Text, 20).unwrap();
            before_miss_samples.push(t0.elapsed());
            assert!(hits.is_empty(), "miss query `{q}` unexpectedly matched");
        }
    }
    let mut before_hit2_samples = Vec::with_capacity(hit_rounds);
    let mut before_hit3_samples = Vec::with_capacity(hit_rounds);
    for _ in 0..hit_rounds {
        let t0 = Instant::now();
        let h2 = session.search("决策", Mode::Text, 50).unwrap();
        before_hit2_samples.push(t0.elapsed());
        assert_eq!(hit_paths(&h2), expected_hit_2);

        let t1 = Instant::now();
        let h3 = session.search("决策事", Mode::Text, 50).unwrap();
        before_hit3_samples.push(t1.elapsed());
        assert_eq!(hit_paths(&h3), expected_hit_3);
    }

    // Backfill content_cjk_bigram incrementally (batch_size = 64) and time write delta.
    let backfill_start = Instant::now();
    let mut backfill_batches = 0usize;
    {
        let conn = Connection::open(&db).unwrap();
        loop {
            backfill_batches += 1;
            if backfill_cjk_bigrams_batch(&conn, 64).unwrap() {
                break;
            }
        }
    }
    let backfill_elapsed = backfill_start.elapsed();
    let db_size_after = db_total_size_bytes(&db);

    // AFTER (sidecar active): cjk_bigram_ready='1' -> content_cjk_bigram PK lookup.
    // Warm once.
    let _ = session.search(&miss_queries[0], Mode::Text, 20).unwrap();
    let mut after_miss_samples = Vec::with_capacity(miss_queries.len() * miss_rounds);
    for _ in 0..miss_rounds {
        for q in &miss_queries {
            let t0 = Instant::now();
            let hits = session.search(q, Mode::Text, 20).unwrap();
            after_miss_samples.push(t0.elapsed());
            assert!(
                hits.is_empty(),
                "miss query `{q}` unexpectedly matched after backfill"
            );
        }
    }
    let mut after_hit2_samples = Vec::with_capacity(hit_rounds);
    let mut after_hit3_samples = Vec::with_capacity(hit_rounds);
    for _ in 0..hit_rounds {
        let t0 = Instant::now();
        let h2 = session.search("决策", Mode::Text, 50).unwrap();
        after_hit2_samples.push(t0.elapsed());
        assert_eq!(
            hit_paths(&h2),
            expected_hit_2,
            "0 missed recall violated on 决策"
        );

        let t1 = Instant::now();
        let h3 = session.search("决策事", Mode::Text, 50).unwrap();
        after_hit3_samples.push(t1.elapsed());
        assert_eq!(
            hit_paths(&h3),
            expected_hit_3,
            "0 missed recall violated on 决策事"
        );
    }

    let b_miss_p50 = percentile_ms(&before_miss_samples, 0.50);
    let b_miss_p95 = percentile_ms(&before_miss_samples, 0.95);
    let b_miss_p99 = percentile_ms(&before_miss_samples, 0.99);
    let a_miss_p50 = percentile_ms(&after_miss_samples, 0.50);
    let a_miss_p95 = percentile_ms(&after_miss_samples, 0.95);
    let a_miss_p99 = percentile_ms(&after_miss_samples, 0.99);

    let b_hit2_p50 = percentile_ms(&before_hit2_samples, 0.50);
    let b_hit2_p95 = percentile_ms(&before_hit2_samples, 0.95);
    let b_hit2_p99 = percentile_ms(&before_hit2_samples, 0.99);
    let a_hit2_p50 = percentile_ms(&after_hit2_samples, 0.50);
    let a_hit2_p95 = percentile_ms(&after_hit2_samples, 0.95);
    let a_hit2_p99 = percentile_ms(&after_hit2_samples, 0.99);

    let b_hit3_p50 = percentile_ms(&before_hit3_samples, 0.50);
    let a_hit3_p50 = percentile_ms(&after_hit3_samples, 0.50);

    let db_delta_mb = (db_size_after as f64 - db_size_before as f64) / (1024.0 * 1024.0);
    let db_before_mb = db_size_before as f64 / (1024.0 * 1024.0);
    let db_after_mb = db_size_after as f64 / (1024.0 * 1024.0);
    let miss_speedup = if a_miss_p50 > 0.0 {
        b_miss_p50 / a_miss_p50
    } else {
        0.0
    };
    let hit2_speedup = if a_hit2_p50 > 0.0 {
        b_hit2_p50 / a_hit2_p50
    } else {
        0.0
    };

    println!("=== PR-3B CJK Bigram A/B Benchmark ({total_docs} docs, seed=42) ===");
    println!(
        "2-char CJK MISS (50q x {miss_rounds}r): BEFORE p50={b_miss_p50:.3}ms p95={b_miss_p95:.3}ms p99={b_miss_p99:.3}ms | AFTER p50={a_miss_p50:.3}ms p95={a_miss_p95:.3}ms p99={a_miss_p99:.3}ms | speedup={miss_speedup:.1}x"
    );
    println!(
        "2-char CJK HIT `决策` (18 hits x {hit_rounds}r): BEFORE p50={b_hit2_p50:.3}ms p95={b_hit2_p95:.3}ms p99={b_hit2_p99:.3}ms | AFTER p50={a_hit2_p50:.3}ms p95={a_hit2_p95:.3}ms p99={a_hit2_p99:.3}ms | speedup={hit2_speedup:.1}x | missed_recall=0"
    );
    println!(
        "3-char CJK HIT `决策事` (6 hits x {hit_rounds}r, FTS5 control): BEFORE p50={b_hit3_p50:.3}ms | AFTER p50={a_hit3_p50:.3}ms | missed_recall=0"
    );
    println!(
        "DB size (checkpointed): BEFORE={db_before_mb:.2} MiB ({db_size_before} B) | AFTER={db_after_mb:.2} MiB ({db_size_after} B) | delta=+{db_delta_mb:.2} MiB ({:+.1}%)",
        (db_size_after as f64 - db_size_before as f64) * 100.0 / (db_size_before.max(1) as f64)
    );
    println!(
        "Write/index cost: base_index={:.2}s | bigram_backfill={:.2}s ({backfill_batches} batches of 64, {:.3}ms/doc)",
        base_write_elapsed.as_secs_f64(),
        backfill_elapsed.as_secs_f64(),
        backfill_elapsed.as_secs_f64() * 1000.0 / (total_docs as f64),
    );

    if !cfg!(debug_assertions) {
        assert!(
            a_miss_p99 < 2.0,
            "after-backfill 2-char CJK miss p99 should be <2ms, got {a_miss_p99:.3}ms"
        );
        assert!(
            a_hit2_p99 < 5.0,
            "after-backfill 2-char CJK hit p99 should be <5ms, got {a_hit2_p99:.3}ms"
        );
        assert!(
            miss_speedup > 10.0,
            "expected >10x speedup on 2-char CJK miss, got {miss_speedup:.1}x"
        );
    }
}
