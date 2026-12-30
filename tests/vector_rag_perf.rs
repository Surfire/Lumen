//! Regression & performance verification suite for Lumen v0.10.0 Track 1B:
//! - Two-stage quantized vector engine (1-bit sign + scalar i8 + coarse IVF) recall & memory
//! - Monotonic incremental `append_rows` (zero full reload) & `0o600` binary sidecar warm-start
//! - Unified Hybrid BM25 + Dense Vector RRF retrieval & exact UTF-8 NFKC excerpt offset mapping
//! - Overlapping semantic chunking (`INV-47`) & graceful PDF truncation (`INV-42`)
//! - Persistent length-prefixed `--batch` PDF/OCR worker mode (reuse, crash-restart, timeout, Swift)

#[cfg(unix)]
use lumen::rag::perf_support::run_persistent_worker_requests;
use lumen::{
    Hit, MAX_DOCUMENT, Scope, open_read,
    rag::{
        RagRequest,
        perf_support::{
            bench_quantized_two_stage_vs_f16, best_excerpt_with_offsets, chunk_ranges, dot_i8_pair,
            extract_pdf_pages, fuse_hybrid_rrf, pack_vector, vector_limit_for_memory,
            verify_incremental_append_and_sidecar,
        },
        retrieve, retrieve_with_query_vector,
    },
    scan,
};
use rusqlite::{Connection, params};
#[cfg(unix)]
use std::time::Duration;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join(format!(
            "lumen-vec-rag-{tag}-{}-{}",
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

/// Deterministic SplitMix64 PRNG for reproducible synthetic 768d benchmarks.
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

    fn next_signed_f32(&mut self) -> f32 {
        let u = (self.next_u64() >> 40) as f32 / ((1_u32 << 24) as f32);
        u * 2.0 - 1.0
    }

    fn unit_vec(&mut self, dims: usize) -> Vec<f32> {
        let mut v: Vec<f32> = (0..dims).map(|_| self.next_signed_f32()).collect();
        normalize(&mut v);
        v
    }
}

fn normalize(v: &mut [f32]) {
    let norm = v.iter().map(|&x| x * x).sum::<f32>().sqrt();
    if norm > 1e-12 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

fn build_synthetic_pdf(page_texts: &[String]) -> Vec<u8> {
    let mut pdf = b"%PDF-1.4\n".to_vec();
    let num_pages = page_texts.len();
    // Object 1: Catalog, Object 2: Pages
    // For page i (0..num_pages):
    //   page obj id    = 3 + i * 2
    //   content obj id = 4 + i * 2
    let max_id = 2 + num_pages * 2;
    let mut offsets = vec![0usize; max_id + 1];

    let mut kids = String::from("[");
    for i in 0..num_pages {
        if i > 0 {
            kids.push(' ');
        }
        kids.push_str(&format!("{} 0 R", 3 + i * 2));
    }
    kids.push(']');

    let write_obj = |pdf: &mut Vec<u8>, offsets: &mut [usize], id: usize, body: &[u8]| {
        offsets[id] = pdf.len();
        pdf.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
        pdf.extend_from_slice(body);
        pdf.extend_from_slice(b"\nendobj\n");
    };

    write_obj(
        &mut pdf,
        &mut offsets,
        1,
        b"<< /Type /Catalog /Pages 2 0 R >>",
    );
    write_obj(
        &mut pdf,
        &mut offsets,
        2,
        format!(
            "<< /Type /Pages /Kids {kids} /Count {num_pages} /MediaBox [0 0 612 792] /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >> >>"
        )
        .as_bytes(),
    );

    for (i, text) in page_texts.iter().enumerate() {
        let page_id = 3 + i * 2;
        let content_id = 4 + i * 2;
        write_obj(
            &mut pdf,
            &mut offsets,
            page_id,
            format!("<< /Type /Page /Parent 2 0 R /Contents {content_id} 0 R >>").as_bytes(),
        );
        let escaped = text
            .replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)");
        let stream = format!("BT /F1 12 Tf ({escaped}) Tj ET");
        let obj_body = format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        );
        write_obj(&mut pdf, &mut offsets, content_id, obj_body.as_bytes());
    }

    let xref_off = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n", max_id + 1).as_bytes());
    pdf.extend_from_slice(b"0000000000 65535 f \n");
    for off in &offsets[1..] {
        pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_off}\n%%EOF\n",
            max_id + 1
        )
        .as_bytes(),
    );
    pdf
}

#[test]
fn quantized_two_stage_768d_achieves_high_recall_ivf_and_memory_reduction() {
    const DIMS: usize = 768;
    const ROWS: usize = 5000; // >= 4096 triggers coarse IVF partitioning
    const QUERIES: usize = 20;
    const NUM_TOPICS: usize = 40;

    let mut rng = Rng::new(0x1b00_2026_0001);
    let topics: Vec<Vec<f32>> = (0..NUM_TOPICS).map(|_| rng.unit_vec(DIMS)).collect();

    // Realistic clustered 768d corpus: each document sits near a topic centroid + noise.
    let mut vectors: Vec<Vec<f32>> = Vec::with_capacity(ROWS);
    for i in 0..ROWS {
        let topic = &topics[i % NUM_TOPICS];
        let noise = rng.unit_vec(DIMS);
        let mut v: Vec<f32> = topic
            .iter()
            .zip(&noise)
            .map(|(&t, &n)| t * 0.75 + n * 0.66)
            .collect();
        normalize(&mut v);
        vectors.push(v);
    }

    let mut queries = Vec::with_capacity(QUERIES);
    for q_idx in 0..QUERIES {
        let topic = &topics[(q_idx * 3) % NUM_TOPICS];
        let jitter = rng.unit_vec(DIMS);
        let mut query: Vec<f32> = topic
            .iter()
            .zip(&jitter)
            .map(|(&t, &n)| t * 0.85 + n * 0.52)
            .collect();
        normalize(&mut query);
        queries.push(query);
    }

    let res = bench_quantized_two_stage_vs_f16(&vectors, &queries, 128);
    assert!(
        res.ivf_clusters >= 32,
        "expected coarse IVF to activate at {ROWS} rows, got {} clusters",
        res.ivf_clusters
    );
    let mean_recall = (res.total_top10_overlap as f64) / ((res.queries_run * 10) as f64);
    assert!(
        mean_recall >= 0.98,
        "quantized two-stage top-10 recall on clustered 768d corpus was {:.2}%, expected >= 98%",
        mean_recall * 100.0
    );

    // Also verify isotropic + planted-neighbor corpus (worst-case for IVF without binary residual screen).
    let mut iso_vecs: Vec<Vec<f32>> = (0..ROWS).map(|_| rng.unit_vec(DIMS)).collect();
    let iso_query = rng.unit_vec(DIMS);
    for rank in 0..10 {
        let noise = rng.unit_vec(DIMS);
        let alpha = 0.88 - (rank as f32) * 0.02;
        let mut planted: Vec<f32> = iso_query
            .iter()
            .zip(&noise)
            .map(|(&q, &n)| q * alpha + n * (1.0 - alpha * alpha).sqrt())
            .collect();
        normalize(&mut planted);
        iso_vecs[rank * 431 + 17] = planted;
    }
    let iso_res = bench_quantized_two_stage_vs_f16(&iso_vecs, &[iso_query], 128);
    assert_eq!(
        iso_res.total_top10_overlap, 10,
        "binary residual screen + int8 + exact stage-2 must achieve 10/10 recall on planted isotropic neighbors"
    );

    // Verify compact RAM footprint and higher vector limits across 8GB / 16GB / 64GB budgets.
    assert_eq!(res.quantized_row_bytes_768, 768 + 96 + 8);
    assert!(
        res.quantized_payload_bytes * 100 <= res.f16_payload_bytes * 60,
        "quantized payload ({}) must be <= 60% of f16 payload ({})",
        res.quantized_payload_bytes,
        res.f16_payload_bytes
    );

    const GIB: u64 = 1024 * 1024 * 1024;
    let old_8g = ((64 * 1024 * 1024_u64) / (768 * 2)) as i64;
    let old_16g = ((16 * GIB / 48) / (768 * 2)) as i64;
    let old_64g = ((1024 * 1024 * 1024_u64) / (768 * 2)) as i64;
    assert!(vector_limit_for_memory(768, 8 * GIB) > (old_8g * 17) / 10);
    assert!(vector_limit_for_memory(768, 16 * GIB) > (old_16g * 17) / 10);
    assert!(vector_limit_for_memory(768, 64 * GIB) > (old_64g * 17) / 10);

    // Verify SIMD i8 dot product matches scalar exactly.
    let a: Vec<i8> = (0..DIMS).map(|i| ((i * 19) % 255) as i8).collect();
    let b: Vec<i8> = (0..DIMS).map(|i| ((i * 31) % 255) as i8).collect();
    let (simd, scalar) = dot_i8_pair(&a, &b);
    assert_eq!(simd, scalar);
}

#[test]
fn incremental_append_avoids_full_reload_and_sidecar_warm_starts_privately() {
    let dir = TempDirGuard::new("inc-sidecar");
    let db = dir.0.join("index.sqlite");
    const DIMS: usize = 64;
    let mut rng = Rng::new(0x51de_ca40);
    let initial: Vec<Vec<f32>> = (0..64).map(|_| rng.unit_vec(DIMS)).collect();
    let query = rng.unit_vec(DIMS);
    // Append 4 vectors, with the last one identical to `query` so it must win top-1!
    let mut appended: Vec<Vec<f32>> = (0..3).map(|_| rng.unit_vec(DIMS)).collect();
    appended.push(query.clone());

    let stats = verify_incremental_append_and_sidecar(&db, DIMS, &initial, &appended, &query)
        .expect("incremental append + sidecar check");
    assert_eq!(stats.initial_rows, 64);
    assert_eq!(stats.after_append_rows, 68);
    assert_eq!(
        stats.full_loads, 1,
        "inserting 4 new vectors must NOT trigger a full SQLite matrix reload"
    );
    assert_eq!(
        stats.delta_appends, 1,
        "expected exactly 1 monotonic delta append"
    );
    assert_eq!(
        stats.top_row_id_after_append, 68,
        "newly appended matching vector must be immediately searchable"
    );
    assert_eq!(
        stats.warm_sidecar_hits, 1,
        "cold cache must warm-start from private binary sidecar"
    );
    assert_eq!(
        stats.warm_full_loads, 0,
        "warm start from sidecar must perform 0 full SQLite loads"
    );

    let sidecar = stats
        .sidecar_path
        .expect("disk DB must create sidecar path");
    assert!(
        sidecar.is_file(),
        "sidecar file should exist at {sidecar:?}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&sidecar).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "sidecar permissions must be private 0o600");
    }

    // Corrupting the sidecar checksum must cleanly fall back to SQLite without error.
    let mut bytes = fs::read(&sidecar).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(&sidecar, &bytes).unwrap();
    let db2 = dir.0.join("corrupt-fallback.sqlite");
    let stats2 =
        verify_incremental_append_and_sidecar(&db2, DIMS, &initial[..8], &appended[..1], &query)
            .expect("corrupt sidecar fallback check");
    assert_eq!(stats2.after_append_rows, 9);
}

#[test]
fn rag_hybrid_rrf_surfaces_semantic_hits_without_keyword_overlap_and_preserves_exact_lexical_rank()
{
    let dir = TempDirGuard::new("hybrid-rag");
    let project = dir.0.join("project");
    fs::create_dir_all(&project).unwrap();
    let db = dir.0.join("index.sqlite");

    let p_lex = project.join("exact-keyword.md");
    let p_sem = project.join("semantic-only.md");
    let p_both = project.join("both-signals.md");
    let p_cloud = project.join("cloud-placeholder.pdf");

    let body_lex = "Deployment runbook: configure kubernetes ingress timeout and health checks.";
    let body_sem = "架构文档：系统在跨区域节点故障时自动切换流量，保障高可用与零停机恢复。";
    let body_both = "Kubernetes failover guide: automatic regional failover keeps ingress healthy.";

    fs::write(&p_lex, body_lex).unwrap();
    fs::write(&p_sem, body_sem).unwrap();
    fs::write(&p_both, body_both).unwrap();

    scan(
        &db,
        &Scope {
            roots: vec![project.clone()],
            documents: true,
            ..Default::default()
        },
    )
    .unwrap();
    let writer = Connection::open(&db).unwrap();
    // Keep the scan's document IDs, stamps and FTS rows together. Replacing
    // item IDs left document_state keyed to filesystem enumeration order.
    let cloud = p_cloud.to_str().unwrap();
    writer.execute(
        "INSERT INTO item(path,display,kind,availability,name,full,initials,searchable_path,mtime)
         VALUES(?1,'cloud-placeholder.pdf','file','placeholder','cloud-placeholder.pdf','','',?2,300)",
        params![cloud, cloud.to_lowercase()],
    ).unwrap();

    // The query aligns with the semantic-only and dual-signal documents,
    // and is orthogonal to the exact-keyword document.
    let mut qvec = vec![0.0_f32; 16];
    qvec[0] = 1.0;

    let mut v_lex = vec![0.0_f32; 16];
    v_lex[1] = 1.0; // cosine 0.0 (lexical-only hit)

    let mut v_sem = vec![0.0_f32; 16];
    v_sem[0] = 0.96;
    v_sem[2] = (1.0 - 0.96_f32 * 0.96).sqrt(); // cosine 0.96 (no English keyword overlap!)

    let mut v_both = vec![0.0_f32; 16];
    v_both[0] = 0.90;
    v_both[3] = (1.0 - 0.90_f32 * 0.90).sqrt(); // cosine 0.90 (both lexical + semantic)

    let model = "local-hybrid-test@16";
    for (path, vec) in [(&p_lex, &v_lex), (&p_sem, &v_sem), (&p_both, &v_both)] {
        assert_eq!(
            writer
                .execute(
                    "INSERT INTO semantic_chunk(document_id,start_byte,end_byte)
                     SELECT d.id,0,length(CAST(d.body AS BLOB))
                     FROM item i JOIN document d ON i.id=d.id JOIN document_state ds ON ds.id=d.id
                     WHERE i.path=?1",
                    [path.to_str().unwrap()],
                )
                .unwrap(),
            1
        );
        let id = writer.last_insert_rowid();
        writer
            .execute(
                "INSERT INTO semantic_vector(model,chunk_id,vector) VALUES(?1,?2,?3)",
                params![model, id, pack_vector(vec)],
            )
            .unwrap();
    }
    drop(writer);

    let reader = open_read(&db).unwrap();

    // 1. Hybrid RRF with explicit query vector:
    //    - Dual-evidence doc (`both-signals.md`) ranks #1
    //    - Exact keyword hit (`exact-keyword.md`) stays ahead of semantic-only
    //    - Semantic-only Chinese doc (`semantic-only.md`) with ZERO English keyword overlap is recalled!
    //    - Cloud placeholder is counted in `skipped_cloud` and never opened.
    let ctx = retrieve_with_query_vector(
        Some(&reader),
        &RagRequest {
            query: "kubernetes ingress failover".into(),
            scope_dir: Some(project.clone()),
            ..Default::default()
        },
        Some(&qvec),
        Some(model),
    )
    .unwrap();
    assert_eq!(ctx.skipped_cloud, 1);
    let names: Vec<&str> = ctx.citations.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["both-signals.md", "exact-keyword.md", "semantic-only.md"],
        "expected dual-evidence #1, exact lexical #2, semantic-only #3; got {names:?}"
    );
    assert_eq!(ctx.citations[0].matched_by, "hybrid_rrf");
    assert_eq!(ctx.citations[2].matched_by, "semantic_vector");

    // 2. Zero literal keyword overlap query: dense vector still recalls semantic-only doc!
    let ctx_zero_kw = retrieve_with_query_vector(
        Some(&reader),
        &RagRequest {
            query: "zero downtime disaster recovery".into(),
            scope_dir: Some(project.clone()),
            ..Default::default()
        },
        Some(&qvec),
        Some(model),
    )
    .unwrap();
    assert!(!ctx_zero_kw.citations.is_empty());
    assert_eq!(ctx_zero_kw.citations[0].name, "semantic-only.md");
    assert_eq!(ctx_zero_kw.citations[0].matched_by, "semantic_vector");

    // 3. Plain `retrieve()` without explicit query vector uses PRF on local vectors to surface
    //    semantically similar doc (`semantic-only.md`) alongside lexical hits (`both-signals.md`).
    let ctx_prf = retrieve(
        Some(&reader),
        &RagRequest {
            query: "kubernetes failover".into(),
            scope_dir: Some(project.clone()),
            ..Default::default()
        },
    )
    .unwrap();
    let prf_names: Vec<&str> = ctx_prf.citations.iter().map(|c| c.name.as_str()).collect();
    assert!(
        prf_names.contains(&"both-signals.md") && prf_names.contains(&"semantic-only.md"),
        "PRF hybrid retrieve should keep lexical hit and pull semantic neighbor: {prf_names:?}"
    );
    assert_eq!(prf_names[0], "both-signals.md");

    // 4. Verify `semantic::fuse_hybrid_rrf` directly for Wave 2 `Mode::All` contract.
    let mk_hit = |path: &str, by: &str| Hit {
        path: path.into(),
        name: path.into(),
        kind: "file".into(),
        availability: "local".into(),
        matched_by: by.into(),
        snippet: None,
        document_stamp: None,
        pdf_page: None,
        score: Some(0.5),
        mtime: None,
        size_bytes: None,
    };
    let fused = fuse_hybrid_rrf(
        vec![mk_hit("/a.md", "content"), mk_hit("/b.md", "content")],
        vec![
            mk_hit("/c.md", "semantic_candidate"),
            mk_hit("/b.md", "semantic_candidate"),
        ],
        5,
    );
    let fused_paths: Vec<&str> = fused.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(fused_paths, vec!["/b.md", "/a.md", "/c.md"]);
}

#[test]
fn rag_excerpt_offsets_map_exact_utf8_boundaries_on_nfkc_length_changing_cjk_and_fullwidth() {
    // Prefix of 600 fullwidth ASCII chars (1800 bytes UTF-8 -> 600 bytes NFKC, 3x shrink!)
    // plus squared CJK compatibility chars `㍿` (3 bytes -> `株式会社` 12 bytes, 4x expand!)
    // followed by the target clause. Old linear ratio missed the match by >500 bytes!
    let fullwidth_prefix = "Ａ".repeat(600);
    let compat_middle = "㍿ﬁ".repeat(60);
    let target = "TARGET_CLAUSE_违约金计算标准：每周百分之二";
    let tail = "尾随说明文本".repeat(120);
    let body = format!("   {fullwidth_prefix} {compat_middle} {target} {tail}   ");

    let terms = vec!["target_clause".to_string(), "违约金".to_string()];
    let (excerpt, hits, start_byte, end_byte) = best_excerpt_with_offsets(&body, &terms, 180);

    assert!(hits >= 2, "expected both query terms to hit, got {hits}");
    assert!(
        body.is_char_boundary(start_byte),
        "start_byte must be valid UTF-8 boundary"
    );
    assert!(
        body.is_char_boundary(end_byte),
        "end_byte must be valid UTF-8 boundary"
    );
    assert_eq!(
        &body[start_byte..end_byte],
        excerpt,
        "returned byte range must slice `body` exactly to `excerpt`"
    );
    assert!(
        excerpt.contains(target),
        "exact NFKC offset mapping must center excerpt on target clause, got: {excerpt}"
    );
}

#[test]
fn pdf_text_gracefully_truncates_past_max_pages_and_max_body_bytes_preserving_inv42() {
    // 1. 380-page PDF (> MAX_PAGES = 350) must return leading 350 pages instead of Err!
    let pages_380: Vec<String> = (1..=380)
        .map(|i| format!("Page {i} leading content marker"))
        .collect();
    let pdf_380 = build_synthetic_pdf(&pages_380);
    let (body_380, spans_380) =
        extract_pdf_pages(&pdf_380).expect("380-page PDF must truncate gracefully at 350 pages");
    assert_eq!(spans_380.len(), 350);
    assert_eq!(spans_380.first().unwrap().0, 1);
    assert_eq!(spans_380.last().unwrap().0, 350);
    assert!(body_380.len() <= MAX_DOCUMENT as usize);
    let mut prev_page = 0;
    for &(num, start, end) in &spans_380 {
        assert!(num > prev_page && num <= 350);
        assert!(start < end && end <= body_380.len());
        assert!(body_380.is_char_boundary(start) && body_380.is_char_boundary(end));
        prev_page = num;
    }
    assert!(body_380.contains("Page 1 leading content marker"));
    assert!(body_380.contains("Page 350 leading content marker"));
    assert!(!body_380.contains("Page 351 leading content marker"));

    // 2. Large-body PDF exceeding MAX_BODY_BYTES (2 MiB) across pages must keep leading pages!
    let big_page = "A".repeat(300_000);
    let pages_big: Vec<String> = (1..=10)
        .map(|i| format!("BIGPAGE_{i} {big_page}"))
        .collect();
    let pdf_big = build_synthetic_pdf(&pages_big);
    let (body_big, spans_big) = extract_pdf_pages(&pdf_big)
        .expect("PDF exceeding 2 MiB text must keep valid leading pages");
    assert!(
        spans_big.len() >= 6,
        "expected at least 6 leading 300KB pages within 2 MiB cap, got {}",
        spans_big.len()
    );
    assert!(
        body_big.len() <= MAX_DOCUMENT as usize,
        "INV-42: extracted PDF body ({}) must stay <= MAX_DOCUMENT ({})",
        body_big.len(),
        MAX_DOCUMENT
    );
    for &(num, start, end) in &spans_big {
        assert!((1..=350).contains(&num));
        assert!(start < end && end <= body_big.len());
        assert!(body_big.is_char_boundary(start) && body_big.is_char_boundary(end));
    }
    assert!(body_big.contains("BIGPAGE_1"));
}

#[test]
fn overlapping_chunking_satisfies_inv47_respects_headings_and_covers_large_docs() {
    // 1. Single long CJK + ASCII paragraph verifies overlapping windows and INV-47.
    let long_para = (0..120)
        .map(|i| format!("第{i}句：跨段落检索测试句子。"))
        .collect::<String>();
    let ranges = chunk_ranges(&long_para);
    assert!(ranges.len() >= 3);
    assert_eq!(ranges.first().unwrap().start, 0);
    assert_eq!(ranges.last().unwrap().end, long_para.len());
    for pair in ranges.windows(2) {
        assert!(pair[0].start < pair[0].end && pair[0].end <= long_para.len());
        assert!(
            pair[1].start > pair[0].start,
            "INV-47: start_byte must strictly increase"
        );
        assert!(
            pair[1].start < pair[0].end,
            "consecutive chunks in a long paragraph must overlap"
        );
        assert!(long_para.is_char_boundary(pair[0].start));
        assert!(long_para.is_char_boundary(pair[0].end));
        assert!(long_para.is_char_boundary(pair[1].start));
        assert!(long_para.is_char_boundary(pair[1].end));
    }

    // 2. Markdown headings force clean section boundaries.
    let md = "Intro text before heading.\n## Section Two\nBody of section two.\n### Subheading\nDetails here.";
    let md_ranges = chunk_ranges(md);
    let slices: Vec<&str> = md_ranges.iter().map(|r| &md[r.clone()]).collect();
    assert_eq!(
        slices.len(),
        3,
        "expected heading boundaries to split sections: {slices:?}"
    );
    assert!(slices[1].starts_with("## Section Two"));
    assert!(slices[2].starts_with("### Subheading"));

    // 3. Large >100 KB document is capped at MAX_DOCUMENT_CHUNKS (128), covers head-to-tail, and satisfies INV-47.
    let large_doc = (0..320)
        .map(|i| {
            format!(
                "Section {i}: {}\n\n",
                "technical specification detail ".repeat(14)
            )
        })
        .collect::<String>();
    assert!(large_doc.len() > 100_000);
    let large_ranges = chunk_ranges(&large_doc);
    assert_eq!(
        large_ranges.len(),
        128,
        "MAX_DOCUMENT_CHUNKS cap should bound >100KB doc to 128 chunks, got {}",
        large_ranges.len()
    );
    let mut prev_start = None;
    for r in &large_ranges {
        assert!(r.start < r.end && r.end <= large_doc.len());
        assert!(large_doc.is_char_boundary(r.start) && large_doc.is_char_boundary(r.end));
        if let Some(ps) = prev_start {
            assert!(
                r.start > ps,
                "INV-47 strictly increasing start_byte violated"
            );
        }
        prev_start = Some(r.start);
    }
}

#[cfg(unix)]
#[test]
fn persistent_batch_worker_reuses_process_recovers_from_crash_and_enforces_timeout() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDirGuard::new("batch-worker");
    let script = dir.0.join("mock_batch_worker.py");
    let pid_log = dir.0.join("pids.log");
    fs::write(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import os, struct, sys, time

pid_log = {pid_log:?}
with open(pid_log, "a") as f:
    f.write(f"{{os.getpid()}}\n")

sys.stdout.buffer.write(b"LUMNBT01")
sys.stdout.buffer.flush()

crash_flag = {crash_flag:?}
while True:
    hdr = sys.stdin.buffer.read(4)
    if len(hdr) < 4:
        break
    (n,) = struct.unpack(">I", hdr)
    if n == 0:
        break
    data = sys.stdin.buffer.read(n)
    if data == b"CRASH_ONCE" and not os.path.exists(crash_flag):
        with open(crash_flag, "w") as f:
            f.write("1")
        os._exit(1)
    if data == b"HANG":
        time.sleep(5)
    out = b"OK:" + data
    sys.stdout.buffer.write(struct.pack(">BI", 0, len(out)) + out)
    sys.stdout.buffer.flush()
"#,
            pid_log = pid_log.to_str().unwrap(),
            crash_flag = dir.0.join("crashed.flag").to_str().unwrap()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();

    // 1. Multiple requests reuse the SAME persistent worker PID (1 spawn for 3 files),
    //    and CRASH_ONCE triggers 1 automatic restart and succeeds!
    let (results, restarts) = run_persistent_worker_requests(
        &script,
        &["--batch"],
        &[b"file1", b"file2", b"file3", b"CRASH_ONCE", b"file5"],
        Duration::from_secs(3),
    )
    .unwrap();
    assert_eq!(
        restarts, 1,
        "CRASH_ONCE should trigger exactly 1 automatic restart"
    );
    assert_eq!(
        results[0].as_ref().unwrap().as_deref(),
        Some(b"OK:file1".as_slice())
    );
    assert_eq!(
        results[1].as_ref().unwrap().as_deref(),
        Some(b"OK:file2".as_slice())
    );
    assert_eq!(
        results[2].as_ref().unwrap().as_deref(),
        Some(b"OK:file3".as_slice())
    );
    assert_eq!(
        results[3].as_ref().unwrap().as_deref(),
        Some(b"OK:CRASH_ONCE".as_slice())
    );
    assert_eq!(
        results[4].as_ref().unwrap().as_deref(),
        Some(b"OK:file5".as_slice())
    );

    let pids: Vec<String> = fs::read_to_string(&pid_log)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        pids.len(),
        2,
        "5 requests with 1 simulated crash must spawn only 2 worker processes total (got {pids:?})"
    );

    // 2. Timeout kills hung worker promptly and recovers cleanly for next request.
    let (to_results, _) = run_persistent_worker_requests(
        &script,
        &["--batch"],
        &[b"HANG", b"after_timeout"],
        Duration::from_millis(250),
    )
    .unwrap();
    assert!(to_results[0].is_err(), "HANG request must time out");
    assert_eq!(
        to_results[1].as_ref().unwrap().as_deref(),
        Some(b"OK:after_timeout".as_slice()),
        "subsequent request after timeout must succeed on a fresh worker"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn swift_extract_pdf_supports_both_single_shot_and_persistent_batch_modes() {
    use std::process::{Command, Stdio};

    let dir = TempDirGuard::new("swift-pdf-batch");
    let bin = dir.0.join("LumenPdfExtractor");
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let src_path = manifest_dir.join("app/ExtractPdf.swift");
    let src_bytes = fs::read(&src_path).unwrap();
    let version_out = Command::new("/usr/bin/xcrun")
        .args(["swiftc", "--version"])
        .output()
        .unwrap();
    assert!(version_out.status.success());
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    let mut key = 0xcbf2_9ce4_8422_2325_u64;
    for part in [
        arch.as_bytes(),
        version_out.stdout.as_slice(),
        src_bytes.as_slice(),
    ] {
        for &b in part {
            key ^= u64::from(b);
            key = key.wrapping_mul(0x0000_0100_0000_01b3);
        }
        key ^= 0xff;
        key = key.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let cache_dir = manifest_dir.join("target").join("test-swift-helpers");
    let module_cache = manifest_dir
        .join("target")
        .join("SwiftModuleCache")
        .join(arch);
    fs::create_dir_all(&cache_dir).unwrap();
    let cached = cache_dir.join(format!("LumenPdfExtractor-{arch}-{key:016x}"));
    if !cached.exists() {
        let tmp = cache_dir.join(format!(
            "LumenPdfExtractor-{arch}-{key:016x}.{}.tmp",
            std::process::id()
        ));
        let mut cmd = Command::new("/usr/bin/xcrun");
        cmd.args(["swiftc", "-Onone", "-swift-version", "5", "-target"])
            .arg(format!("{}-apple-macosx14.0", std::env::consts::ARCH));
        if module_cache.is_dir() {
            cmd.arg("-module-cache-path").arg(&module_cache);
        }
        let compile = cmd.arg(&src_path).arg("-o").arg(&tmp).output().unwrap();
        assert!(
            compile.status.success(),
            "failed to compile ExtractPdf.swift: {}",
            String::from_utf8_lossy(&compile.stderr)
        );
        if fs::rename(&tmp, &cached).is_err() {
            let _ = fs::remove_file(&tmp);
        }
    }
    if fs::hard_link(&cached, &bin).is_err() {
        fs::copy(&cached, &bin).unwrap();
    }

    let pdf1 = build_synthetic_pdf(&["Alpha Page One".into(), "Alpha Page Two".into()]);
    let pdf2 = build_synthetic_pdf(&["Beta Quarterly Summary".into()]);

    // 1. Single-shot backward-compatible `--pages-v1` mode.
    let mut child = Command::new(&bin)
        .arg("--pages-v1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(&pdf1).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let single_json = String::from_utf8(out.stdout).unwrap();
    assert!(single_json.contains("Alpha Page One") && single_json.contains("Alpha Page Two"));

    // 2. Persistent `--pages-v1 --batch` mode extracts both PDFs in one process.
    let (batch_results, restarts) = run_persistent_worker_requests(
        &bin,
        &["--pages-v1", "--batch"],
        &[&pdf1, &pdf2],
        Duration::from_secs(10),
    )
    .unwrap();
    assert_eq!(restarts, 0);
    let r1 = String::from_utf8(batch_results[0].as_ref().unwrap().clone().unwrap()).unwrap();
    let r2 = String::from_utf8(batch_results[1].as_ref().unwrap().clone().unwrap()).unwrap();
    assert!(r1.contains("Alpha Page One") && r1.contains("Alpha Page Two"));
    assert!(r2.contains("Beta Quarterly Summary"));
}
