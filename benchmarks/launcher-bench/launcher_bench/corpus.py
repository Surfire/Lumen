"""Deterministic synthetic APFS corpus and blind query manifest generator."""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import random
import shutil
import time
from typing import Any

from . import DEFAULT_QUERIES_PER_CATEGORY, DEFAULT_ROUNDS, DEFAULT_SEED, SCHEMA_VERSION, SHARD_COUNT


EXACT_EXTENSIONS = (".pdf", ".txt", ".md", ".csv", ".log")

CAMELCASE_STEMS = (
    "Q4SummaryReport",
    "BillingAuditLedger",
    "CloudSyncPolicy",
    "KernelTraceDump",
    "SearchIndexSchema",
    "ReleaseSignoffMatrix",
    "PrivacyBoundarySpec",
    "LatencyHistogramLog",
    "DeltaPatchQueue",
    "DiskCacheManifest",
    "VectorQuantizerTest",
    "MemoryTierProfile",
)

CAMELCASE_EXTENSIONS = (".md", ".docx", ".pdf", ".txt")

CJK_FULL_STEMS = (
    "年度财务合规报告",
    "临床随访数据汇总",
    "跨境隐私评估清单",
    "系统性能压测记录",
    "核心检索架构说明",
    "供应链对账明细表",
    "研发迭代复盘纪要",
    "终端安全审计规范",
    "存储引擎容量规划",
    "多端体验验收标准",
    "客户留存分析报告",
    "知识产权合规手册",
)

PINYIN_LEXICON: tuple[tuple[str, str], ...] = (
    ("财务报告", "cwbg"),
    ("年度审计", "ndsj"),
    ("性能压测", "xnyc"),
    ("合规审查", "hgsc"),
    ("临床试验", "lcsy"),
    ("数据归档", "sjgd"),
    ("检索架构", "jsjg"),
    ("风控规则", "fkgz"),
    ("研发纪要", "yfjy"),
    ("存储预算", "ccys"),
    ("系统日志", "xtrz"),
    ("项目排期", "xmpq"),
)

BACKGROUND_ASCII_PREFIXES = (
    "note",
    "draft",
    "archive",
    "dataset",
    "packet",
    "record",
    "sample",
    "snapshot",
)

BACKGROUND_CJK_PREFIXES = (
    "备忘录",
    "归档件",
    "样本表",
    "日志档",
)

MANIFEST_FILENAME = "corpus_manifest.json"
QUERIES_FILENAME = "queries.json"


def _touch_batch(paths: list[Path]) -> None:
    """Create empty APFS files via direct open/close without reading or statting."""
    flags = os.O_CREAT | os.O_WRONLY | os.O_TRUNC
    for path in paths:
        fd = os.open(path, flags, 0o644)
        os.close(fd)


def _is_spotlight_likely_blocked(corpus_dir: Path) -> bool:
    """Return True if path resides in /tmp or contains .metadata_never_index."""
    resolved = str(corpus_dir.resolve())
    if resolved == "/tmp" or resolved.startswith("/tmp/") or resolved.startswith("/private/tmp/"):
        return True
    if (corpus_dir / ".metadata_never_index").exists():
        return True
    return False


def _build_blind_specs(
    entries: int,
    seed: int,
    queries_per_category: int,
) -> tuple[list[dict[str, Any]], list[str]]:
    """Deterministically build target query specifications and all relative paths."""
    rng = random.Random(seed)
    target_total = 4 * queries_per_category
    if entries < target_total:
        raise ValueError(
            f"--entries ({entries}) must be at least {target_total} "
            f"to place {queries_per_category} unique targets across 4 categories"
        )

    relpaths: list[str] = []
    queries: list[dict[str, Any]] = []

    def pick_shard(index: int) -> str:
        return f"shard-{(index * 37 + rng.randrange(SHARD_COUNT)) % SHARD_COUNT:03d}"

    # 1. Exact ASCII ID (disjoint 7-digit IDs starting at 0400000+)
    for i in range(queries_per_category):
        uid = 400000 + i * 137 + rng.randint(0, 99)
        ext = EXACT_EXTENSIONS[i % len(EXACT_EXTENSIONS)]
        filename = f"bench-{uid:07d}-alpha{ext}"
        relpath = f"{pick_shard(i)}/{filename}"
        relpaths.append(relpath)
        queries.append(
            {
                "id": f"exact_{i + 1:02d}",
                "category": "exact_ascii",
                "query": filename,
                "expected_filename": filename,
                "expected_relpath": relpath,
                "capability_check": False,
            }
        )

    # 2. Multi-word / CamelCase (disjoint 4-digit IDs starting at 1000+)
    for i in range(queries_per_category):
        uid = 1000 + i * 29 + rng.randint(0, 19)
        stem = CAMELCASE_STEMS[i % len(CAMELCASE_STEMS)]
        ext = CAMELCASE_EXTENSIONS[i % len(CAMELCASE_EXTENSIONS)]
        filename = f"{stem}-{uid:04d}{ext}"
        relpath = f"{pick_shard(queries_per_category + i)}/{filename}"
        relpaths.append(relpath)
        queries.append(
            {
                "id": f"camel_{i + 1:02d}",
                "category": "multiword_camelcase",
                "query": f"{stem} {uid:04d}",
                "expected_filename": filename,
                "expected_relpath": relpath,
                "capability_check": False,
            }
        )

    # 3. CJK full name (disjoint 4-digit IDs starting at 3000+)
    for i in range(queries_per_category):
        uid = 3000 + i * 29 + rng.randint(0, 19)
        stem = CJK_FULL_STEMS[i % len(CJK_FULL_STEMS)]
        filename = f"{stem}-{uid:04d}.txt"
        relpath = f"{pick_shard(2 * queries_per_category + i)}/{filename}"
        relpaths.append(relpath)
        queries.append(
            {
                "id": f"cjk_{i + 1:02d}",
                "category": "cjk_fullname",
                "query": f"{stem}-{uid:04d}",
                "expected_filename": filename,
                "expected_relpath": relpath,
                "capability_check": False,
            }
        )

    # 4. Pinyin initials (disjoint 4-digit IDs starting at 5000+; capability_check=True)
    for i in range(queries_per_category):
        uid = 5000 + i * 29 + rng.randint(0, 19)
        cjk_stem, initials = PINYIN_LEXICON[i % len(PINYIN_LEXICON)]
        filename = f"{cjk_stem}-{uid:04d}.txt"
        relpath = f"{pick_shard(3 * queries_per_category + i)}/{filename}"
        relpaths.append(relpath)
        queries.append(
            {
                "id": f"pinyin_{i + 1:02d}",
                "category": "pinyin_initials",
                "query": f"{initials} {uid:04d}",
                "expected_filename": filename,
                "expected_relpath": relpath,
                "capability_check": True,
            }
        )

    # Remaining entries: realistic mixed ASCII + CJK background noise that cannot
    # collide with the disjoint target prefixes/ranges above.
    bg_count = entries - target_total
    for i in range(bg_count):
        shard = f"shard-{i % SHARD_COUNT:03d}"
        if i % 5 == 0:
            prefix = BACKGROUND_CJK_PREFIXES[(i // 5) % len(BACKGROUND_CJK_PREFIXES)]
            name = f"{prefix}-{i:08d}.txt"
        else:
            prefix = BACKGROUND_ASCII_PREFIXES[i % len(BACKGROUND_ASCII_PREFIXES)]
            ext = EXACT_EXTENSIONS[(i + rng.randrange(len(EXACT_EXTENSIONS))) % len(EXACT_EXTENSIONS)]
            name = f"bg-{prefix}-{i:08d}{ext}"
        relpaths.append(f"{shard}/{name}")

    return queries, relpaths


def _build_schedule(queries: list[dict[str, Any]], seed: int, rounds: int) -> list[dict[str, Any]]:
    """Create interleaved randomized trial schedule across rounds."""
    rng = random.Random(seed + 1009)
    schedule: list[dict[str, Any]] = []
    trial_index = 0
    for r in range(1, rounds + 1):
        round_items = list(queries)
        rng.shuffle(round_items)
        for q in round_items:
            trial_index += 1
            schedule.append(
                {
                    "trial_index": trial_index,
                    "round": r,
                    "query_id": q["id"],
                    "category": q["category"],
                    "query": q["query"],
                    "expected_filename": q["expected_filename"],
                    "expected_relpath": q["expected_relpath"],
                    "capability_check": q["capability_check"],
                }
            )
    return schedule


def _clean_existing_corpus(corpus_dir: Path) -> None:
    """Remove previously generated shards and manifests inside corpus_dir."""
    for entry in corpus_dir.iterdir():
        if entry.name.startswith("shard-") and entry.is_dir():
            shutil.rmtree(entry)
    for name in (MANIFEST_FILENAME, QUERIES_FILENAME, "tts-probe"):
        target = corpus_dir / name
        if target.is_dir():
            shutil.rmtree(target)
        elif target.exists():
            target.unlink()


def _compute_queries_sha256(queries: list[dict[str, Any]], schedule: list[dict[str, Any]]) -> str:
    payload = json.dumps(
        {"queries": queries, "schedule": schedule},
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    return hashlib.sha256(payload).hexdigest()


def prepare_corpus(
    corpus_dir: Path,
    entries: int,
    seed: int = DEFAULT_SEED,
    queries_per_category: int = DEFAULT_QUERIES_PER_CATEGORY,
    rounds: int = DEFAULT_ROUNDS,
    force: bool = False,
    reuse_if_valid: bool = False,
) -> dict[str, Any]:
    """Generate a deterministic APFS file tree and blind query manifest."""
    if queries_per_category < 1:
        raise ValueError("--queries-per-category must be >= 1")
    if rounds < 1:
        raise ValueError("--rounds must be >= 1")

    corpus_dir = corpus_dir.resolve()
    manifest_path = corpus_dir / MANIFEST_FILENAME
    queries_path = corpus_dir / QUERIES_FILENAME

    queries, relpaths = _build_blind_specs(entries, seed, queries_per_category)
    sorted_relpaths = sorted(relpaths)
    expected_sha256 = hashlib.sha256("\n".join(sorted_relpaths).encode("utf-8")).hexdigest()
    schedule = _build_schedule(queries, seed=seed, rounds=rounds)
    expected_queries_sha256 = _compute_queries_sha256(queries, schedule)

    if (manifest_path.exists() or queries_path.exists()) and not force:
        if not (manifest_path.exists() and queries_path.exists()):
            raise ValueError(
                f"Incomplete corpus directory at {corpus_dir}; pass --force to regenerate cleanly"
            )
        existing_manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        existing_queries = json.loads(queries_path.read_text(encoding="utf-8"))
        stored_q_sha = existing_manifest.get("queries_sha256")
        actual_q_sha = _compute_queries_sha256(
            existing_queries.get("queries", []),
            existing_queries.get("schedule", []),
        )
        queries_checksum_ok = (stored_q_sha is None or stored_q_sha == expected_queries_sha256) and (
            actual_q_sha == expected_queries_sha256
        )
        matches_params = (
            existing_manifest.get("schema_version") == SCHEMA_VERSION
            and existing_manifest.get("seed") == seed
            and existing_manifest.get("entries") == entries
            and existing_manifest.get("queries_per_category") == queries_per_category
            and existing_manifest.get("corpus_paths_sha256") == expected_sha256
            and existing_queries.get("rounds") == rounds
            and queries_checksum_ok
        )
        targets_ok = all((corpus_dir / q["expected_relpath"]).is_file() for q in existing_queries.get("queries", []))
        if matches_params and targets_ok:
            return {
                "status": "reused",
                "entries": entries,
                "seed": seed,
                "queries_count": len(existing_queries["queries"]),
                "schedule_count": len(existing_queries["schedule"]),
                "corpus_paths_sha256": expected_sha256,
                "queries_sha256": actual_q_sha,
                "spotlight_indexable_hint": not _is_spotlight_likely_blocked(corpus_dir),
                "manifest_path": str(manifest_path),
                "queries_path": str(queries_path),
            }
        raise ValueError(
            f"Existing corpus at {corpus_dir} differs from requested parameters "
            f"(seed={seed}, entries={entries}, rounds={rounds}, reuse_if_valid={reuse_if_valid}); "
            "pass --force to regenerate"
        )

    corpus_dir.mkdir(parents=True, exist_ok=True)
    if force:
        _clean_existing_corpus(corpus_dir)

    t_start = time.perf_counter()
    for shard_idx in range(SHARD_COUNT):
        (corpus_dir / f"shard-{shard_idx:03d}").mkdir(exist_ok=True)

    abs_paths = [corpus_dir / rel for rel in relpaths]
    if entries >= 20_000:
        workers = min(8, os.cpu_count() or 4)
        chunk_size = max(1000, (len(abs_paths) + workers - 1) // workers)
        batches = [abs_paths[i : i + chunk_size] for i in range(0, len(abs_paths), chunk_size)]
        with ThreadPoolExecutor(max_workers=workers) as pool:
            list(pool.map(_touch_batch, batches))
    else:
        _touch_batch(abs_paths)
    generation_ms = round((time.perf_counter() - t_start) * 1000.0, 2)

    spotlight_hint = not _is_spotlight_likely_blocked(corpus_dir)

    manifest_doc = {
        "schema_version": SCHEMA_VERSION,
        "seed": seed,
        "entries": entries,
        "shards": SHARD_COUNT,
        "queries_per_category": queries_per_category,
        "corpus_paths_sha256": expected_sha256,
        "queries_sha256": expected_queries_sha256,
        "generation_ms": generation_ms,
        "spotlight_indexable_hint": spotlight_hint,
        "notes": (
            "Relative paths only; zero private user files. "
            "If spotlight_indexable_hint is false (e.g. /tmp), use a home-subpath corpus "
            "such as ~/LauncherBenchCorpus for real Spotlight/Raycast/Alfred comparisons."
        ),
    }
    queries_doc = {
        "schema_version": SCHEMA_VERSION,
        "seed": seed,
        "entries": entries,
        "rounds": rounds,
        "queries_sha256": expected_queries_sha256,
        "categories": {
            "exact_ascii": {"count": queries_per_category, "capability_check": False},
            "multiword_camelcase": {"count": queries_per_category, "capability_check": False},
            "cjk_fullname": {"count": queries_per_category, "capability_check": False},
            "pinyin_initials": {
                "count": queries_per_category,
                "capability_check": True,
                "policy": "Record zero-recall tools as capability_gap; never include in latency multipliers.",
            },
        },
        "queries": queries,
        "schedule": schedule,
    }

    manifest_path.write_text(json.dumps(manifest_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    queries_path.write_text(json.dumps(queries_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    return {
        "status": "created",
        "entries": entries,
        "seed": seed,
        "generation_ms": generation_ms,
        "queries_count": len(queries),
        "schedule_count": len(schedule),
        "corpus_paths_sha256": expected_sha256,
        "queries_sha256": expected_queries_sha256,
        "spotlight_indexable_hint": spotlight_hint,
        "manifest_path": str(manifest_path),
        "queries_path": str(queries_path),
    }


def load_corpus_metadata(corpus_dir: Path) -> tuple[dict[str, Any], dict[str, Any]]:
    """Load corpus_manifest.json and queries.json from corpus_dir."""
    corpus_dir = corpus_dir.resolve()
    manifest_path = corpus_dir / MANIFEST_FILENAME
    queries_path = corpus_dir / QUERIES_FILENAME
    if not manifest_path.is_file() or not queries_path.is_file():
        raise FileNotFoundError(
            f"Missing {MANIFEST_FILENAME} or {QUERIES_FILENAME} in {corpus_dir}. "
            f"Run `launcher-bench prepare --entries <N> --corpus {corpus_dir}` first."
        )
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    queries = json.loads(queries_path.read_text(encoding="utf-8"))
    return manifest, queries
