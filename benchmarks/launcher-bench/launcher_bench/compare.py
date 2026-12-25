"""Compare launcher-bench JSON results into Markdown and dark/light Surfire SVGs."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from .profiles import CANONICAL_TOOL_ORDER, TOOL_PROFILES
from .svg_render import render_shootout_svg


def _fmt_ms(val: float | None) -> str:
    return f"{val:.1f} ms" if val is not None else "TBD"


def _fmt_s(val: float | None) -> str:
    return f"{val:.2f} s" if val is not None else "TBD"


def _fmt_mib(val: float | None) -> str:
    return f"{val:.1f} MiB" if val is not None else "TBD"


def _fmt_mb(val: float | None) -> str:
    return f"{val:.1f} MB" if val is not None else "TBD"


def _fmt_pct(val: float | None) -> str:
    return f"{val * 100:.1f}%" if val is not None else "TBD"


def _fmt_cpu(val: float | None) -> str:
    return f"{val:.2f}%" if val is not None else "TBD"


def _major_os_version(ver: str | None) -> str | None:
    if not ver:
        return None
    return str(ver).strip().split(".")[0] or None


def _doc_machine_field(doc: dict[str, Any], env_doc: dict[str, Any] | None, field: str) -> str | None:
    machine = doc.get("machine")
    if isinstance(machine, dict) and machine.get(field):
        return str(machine[field])
    if env_doc and isinstance(env_doc.get("platform"), dict) and env_doc["platform"].get(field):
        return str(env_doc["platform"][field])
    return None


def validate_merged_integrity(
    docs_with_env: list[tuple[str, dict[str, Any], dict[str, Any] | None]],
    expected_platform: str,
    allow_os_minor_drift: bool = False,
) -> dict[str, Any]:
    """Validate strict same-machine / same-corpus / same-tier parity across merged JSONs."""
    measured = [(tid, doc, env) for tid, doc, env in docs_with_env if doc and doc.get("status") != "dry_run"]
    if len(measured) <= 1:
        return {"os_minor_drift": False, "os_versions": []}

    ref_tid, ref_doc, ref_env = measured[0]
    ref_corpus = ref_doc.get("corpus") or {}
    ref_platform = str(ref_doc.get("platform") or expected_platform).lower()
    ref_paths_sha = ref_corpus.get("corpus_paths_sha256")
    ref_queries_sha = ref_corpus.get("queries_sha256")
    ref_tier = ref_doc.get("run_tier")
    ref_cpu = _doc_machine_field(ref_doc, ref_env, "cpu_brand")
    ref_os = _doc_machine_field(ref_doc, ref_env, "os_version")

    os_versions: list[str] = [ref_os] if ref_os else []
    os_minor_drift = False

    for tid, doc, env in measured[1:]:
        plat = str(doc.get("platform") or expected_platform).lower()
        if plat != ref_platform or plat != expected_platform.lower():
            raise ValueError(f"Baseline merge platform mismatch: {ref_tid}={ref_platform!r} vs {tid}={plat!r}")

        corpus = doc.get("corpus") or {}
        paths_sha = corpus.get("corpus_paths_sha256")
        if not ref_paths_sha or not paths_sha or paths_sha != ref_paths_sha:
            raise ValueError(
                f"Baseline merge corpus_paths_sha256 mismatch: {ref_tid}={ref_paths_sha!r} vs {tid}={paths_sha!r}"
            )

        queries_sha = corpus.get("queries_sha256")
        if ref_queries_sha or queries_sha:
            if not ref_queries_sha or not queries_sha or queries_sha != ref_queries_sha:
                raise ValueError(
                    f"Baseline merge queries_sha256 mismatch: {ref_tid}={ref_queries_sha!r} vs {tid}={queries_sha!r}"
                )

        tier = doc.get("run_tier")
        if ref_tier or tier:
            if tier != ref_tier:
                raise ValueError(f"Baseline merge run_tier mismatch: {ref_tid}={ref_tier!r} vs {tid}={tier!r}")

        cpu = _doc_machine_field(doc, env, "cpu_brand")
        if not ref_cpu or not cpu or cpu != ref_cpu:
            raise ValueError(f"Baseline merge CPU hardware mismatch: {ref_tid}={ref_cpu!r} vs {tid}={cpu!r}")

        os_ver = _doc_machine_field(doc, env, "os_version")
        if os_ver:
            if os_ver not in os_versions:
                os_versions.append(os_ver)
            if ref_os and os_ver != ref_os:
                if allow_os_minor_drift and _major_os_version(os_ver) == _major_os_version(ref_os):
                    os_minor_drift = True
                else:
                    raise ValueError(
                        f"Baseline merge OS version mismatch: {ref_tid}={ref_os!r} vs {tid}={os_ver!r} "
                        "(pass --allow-os-minor-drift only for same-CPU minor OS updates)"
                    )

    return {"os_minor_drift": os_minor_drift, "os_versions": sorted(os_versions)}


def _extract_row(tool_id: str, doc: dict[str, Any] | None, source_tag: str | None = None) -> dict[str, Any]:
    profile = TOOL_PROFILES.get(tool_id)
    default_name = profile.display_name if profile else tool_id
    default_short = profile.short_label if profile else tool_id

    if doc is None or doc.get("status") == "dry_run":
        return {
            "tool": tool_id,
            "label": default_name,
            "short_label": default_short,
            "status": "TBD",
            "version": None,
            "build": None,
            "measured_at": None,
            "source_tag": source_tag,
            "dmg_mb": None,
            "app_size_mb": None,
            "wake_p50_ms": None,
            "wake_p95_ms": None,
            "search_p50_ms": None,
            "search_p95_ms": None,
            "search_p99_ms": None,
            "hit_rate": None,
            "pinyin_status": "TBD",
            "tts_p50_s": None,
            "tts_p95_s": None,
            "tts_timeout_pct": None,
            "app_footprint_mib": None,
            "app_process_count": 0,
            "app_main_rss_mib": None,
            "app_helper_rss_mib": None,
            "app_helper_process_count": 0,
            "shared_mds_mib": None,
            "idle_cpu_pct": None,
            "icloud_status": "TBD",
            "icloud_verdict": "TBD",
            "corpus_entries": None,
        }

    latency = doc.get("latency") or {}
    overall = latency.get("overall_excluding_capability_checks") or {}
    wake_stats = overall.get("wake_latency_ms") or {}
    search_stats = overall.get("search_to_screen_ms") or {}
    cats = latency.get("categories") or {}
    pinyin_cat = cats.get("pinyin_initials") or {}
    if pinyin_cat.get("status") == "capability_gap":
        pinyin_status = "Capability Gap"
    elif pinyin_cat:
        pinyin_p95 = (pinyin_cat.get("search_to_screen_ms") or {}).get("p95_ms")
        pinyin_hr = pinyin_cat.get("top5_hit_rate")
        if pinyin_p95 is not None:
            pinyin_status = f"{pinyin_p95:.1f} ms ({(pinyin_hr or 0) * 100:.0f}%)"
        else:
            pinyin_status = "TBD"
    else:
        pinyin_status = "TBD"

    tts = doc.get("time_to_searchable") or {}
    mem = doc.get("memory_and_size") or {}
    idle = doc.get("idle_cpu") or {}
    icloud = doc.get("icloud_zero_pull") or {}
    meta = doc.get("tool_metadata") or {}

    return {
        "tool": tool_id,
        "label": doc.get("display_name") or default_name,
        "short_label": doc.get("short_label") or default_short,
        "status": doc.get("status", "measured"),
        "version": meta.get("version"),
        "build": meta.get("build"),
        "measured_at": doc.get("measured_at"),
        "source_tag": source_tag,
        "dmg_mb": mem.get("dmg_size_mb"),
        "app_size_mb": mem.get("app_size_mb"),
        "wake_p50_ms": wake_stats.get("p50_ms"),
        "wake_p95_ms": wake_stats.get("p95_ms"),
        "search_p50_ms": search_stats.get("p50_ms"),
        "search_p95_ms": search_stats.get("p95_ms"),
        "search_p99_ms": search_stats.get("p99_ms"),
        "hit_rate": overall.get("top5_hit_rate"),
        "pinyin_status": pinyin_status,
        "tts_p50_s": tts.get("p50_s"),
        "tts_p95_s": tts.get("p95_s"),
        "tts_timeout_pct": tts.get("timeout_pct"),
        "app_footprint_mib": mem.get("app_footprint_mib"),
        "app_process_count": mem.get("app_process_count") or 0,
        "app_main_rss_mib": mem.get("app_main_rss_mib"),
        "app_helper_rss_mib": mem.get("app_helper_rss_mib"),
        "app_helper_process_count": mem.get("app_helper_process_count") or 0,
        "shared_mds_mib": mem.get("shared_spotlight_mds_mib"),
        "idle_cpu_pct": idle.get("mean_cpu_pct"),
        "icloud_status": icloud.get("status") or "TBD",
        "icloud_verdict": icloud.get("verdict") or "TBD",
        "corpus_entries": (doc.get("corpus") or {}).get("entries"),
    }


def load_results_directory(
    results_dir: Path,
    include_missing_tbd: bool = True,
    baseline_dir: Path | None = None,
    allow_os_minor_drift: bool = False,
) -> tuple[dict[str, dict[str, Any] | None], dict[str, Any] | None, bool, dict[str, Any]]:
    """Load tool result JSONs (optionally merging fresh results over a same-machine baseline_dir)."""
    results_dir = results_dir.resolve()
    if not results_dir.is_dir():
        raise FileNotFoundError(f"Results directory does not exist: {results_dir}")

    ignored_names = {"environment.json", "queries.json", "corpus_manifest.json"}
    loaded: dict[str, dict[str, Any]] = {}
    env_by_tool: dict[str, dict[str, Any] | None] = {}
    source_by_tool: dict[str, str] = {}
    is_synthetic = False

    def _read_env(d: Path) -> dict[str, Any] | None:
        env_path = d / "environment.json"
        if not env_path.is_file() and (d.parent / "environment.json").is_file():
            env_path = d.parent / "environment.json"
        if env_path.is_file():
            return json.loads(env_path.read_text(encoding="utf-8"))
        return None

    def _load_one_dir(d: Path, tag: str) -> dict[str, Any] | None:
        nonlocal is_synthetic
        d_env = _read_env(d)
        for json_file in sorted(d.glob("*.json")):
            if json_file.name in ignored_names or json_file.name.startswith("dry_run_"):
                continue
            doc = json.loads(json_file.read_text(encoding="utf-8"))
            if str(doc.get("platform") or "").lower() == "windows":
                raise ValueError(
                    f"Refusing to mix Windows result {json_file.name!r} into macOS comparison; "
                    "use benchmarks/launcher-bench/win/launcher_bench_win.py compare instead."
                )
            tool_id = str(doc.get("tool") or json_file.stem)
            if doc.get("synthetic_fixture"):
                is_synthetic = True
            loaded[tool_id] = doc
            env_by_tool[tool_id] = d_env
            source_by_tool[tool_id] = tag
        return d_env

    baseline_env: dict[str, Any] | None = None
    if baseline_dir is not None:
        baseline_resolved = baseline_dir.resolve()
        if not baseline_resolved.is_dir():
            raise FileNotFoundError(f"Baseline directory does not exist: {baseline_resolved}")
        baseline_env = _load_one_dir(baseline_resolved, "baseline")

    env_doc = _load_one_dir(results_dir, "fresh") or baseline_env

    merge_meta: dict[str, Any] = {
        "baseline_merged": baseline_dir is not None,
        "os_minor_drift": False,
        "os_versions": [],
        "source_by_tool": source_by_tool,
    }
    if baseline_dir is not None:
        check = validate_merged_integrity(
            [(tid, loaded[tid], env_by_tool.get(tid)) for tid in sorted(loaded.keys())],
            expected_platform="macos",
            allow_os_minor_drift=allow_os_minor_drift,
        )
        merge_meta["os_minor_drift"] = check["os_minor_drift"]
        merge_meta["os_versions"] = check["os_versions"]

    ordered_ids: list[str] = []
    for tid in CANONICAL_TOOL_ORDER:
        if tid in loaded or include_missing_tbd:
            ordered_ids.append(tid)
    for tid in sorted(loaded.keys()):
        if tid not in ordered_ids:
            ordered_ids.append(tid)

    ordered_docs: dict[str, dict[str, Any] | None] = {tid: loaded.get(tid) for tid in ordered_ids}
    return ordered_docs, env_doc, is_synthetic, merge_meta


def build_comparison_summary(
    results_dir: Path,
    include_missing_tbd: bool = True,
    baseline_dir: Path | None = None,
    allow_os_minor_drift: bool = False,
) -> dict[str, Any]:
    """Build normalized comparison rows, speedup notes, and environment summary."""
    ordered_docs, env_doc, is_synthetic, merge_meta = load_results_directory(
        results_dir,
        include_missing_tbd=include_missing_tbd,
        baseline_dir=baseline_dir,
        allow_os_minor_drift=allow_os_minor_drift,
    )
    source_by_tool = merge_meta.get("source_by_tool") or {}
    rows = [_extract_row(tid, doc, source_tag=source_by_tool.get(tid)) for tid, doc in ordered_docs.items()]

    lumen_row = next((r for r in rows if r["tool"] == "lumen"), None)
    lumen_p95 = lumen_row.get("search_p95_ms") if lumen_row else None
    lumen_hit = lumen_row.get("hit_rate") if lumen_row else None

    for row in rows:
        comp_p95 = row.get("search_p95_ms")
        comp_hit = row.get("hit_rate")
        if row["tool"] == "lumen":
            row["speedup_vs_lumen"] = "Baseline (1.00x)" if lumen_p95 is not None else "TBD"
        elif (
            lumen_p95 is not None
            and lumen_p95 > 0
            and comp_p95 is not None
            and (lumen_hit or 0.0) >= 0.90
            and (comp_hit or 0.0) >= 0.90
        ):
            row["speedup_vs_lumen"] = f"{comp_p95 / lumen_p95:.2f}x slower"
        elif comp_p95 is not None and (comp_hit or 0.0) < 0.90:
            row["speedup_vs_lumen"] = "N/A (recall <90%)"
        else:
            row["speedup_vs_lumen"] = "TBD"

    corpus_counts = [r["corpus_entries"] for r in rows if r.get("corpus_entries")]
    if corpus_counts:
        n_entries = corpus_counts[0]
        corpus_label = f"{n_entries:,} APFS Files"
    else:
        corpus_label = "500,000 APFS Files (pending run)"

    machine_summary = None
    if env_doc and env_doc.get("platform"):
        plat = env_doc["platform"]
        cpu = plat.get("cpu_brand") or plat.get("arch") or "macOS"
        os_ver = plat.get("os_version") or ""
        mem_gib = plat.get("physical_memory_gib")
        mem_txt = f"{mem_gib:.0f} GiB" if mem_gib else ""
        machine_summary = " · ".join(part for part in (cpu, f"macOS {os_ver}".strip(), mem_txt) if part)

    return {
        "synthetic_fixture": is_synthetic,
        "corpus_label": corpus_label,
        "machine_summary": machine_summary,
        "rows": rows,
        "environment": env_doc,
        "merge_meta": merge_meta,
    }


def render_comparison_markdown(summary: dict[str, Any]) -> str:
    """Render fairness-audited Markdown comparison table from summary."""
    rows: list[dict[str, Any]] = summary["rows"]
    is_synthetic = bool(summary.get("synthetic_fixture", False))

    lines: list[str] = ["# macOS Launcher Black-Box Shootout Comparison", ""]
    if is_synthetic:
        lines.extend(
            [
                "> **WARNING — SYNTHETIC FIXTURE ONLY**: At least one input JSON has `synthetic_fixture: true`. "
                "Do NOT publish or cite these numbers as real benchmark measurements.",
                "",
            ]
        )

    if summary.get("machine_summary"):
        lines.append(f"- **Machine / OS**: {summary['machine_summary']}")
    lines.append(f"- **Corpus**: {summary['corpus_label']}")
    lines.append("- **Methodology**: Black-Box ScreenCaptureKit + `CGEvent` + Vision OCR (`docs/BENCHMARK.md` same-layer GUI rules)")
    lines.append("")

    lines.extend(
        [
            "## 1. Core Black-Box Results",
            "",
            "| Launcher | Package / App | GUI Wake `p95` | Search Hit `p95` (Top-5) | Top-5 Recall | Pinyin Initials (`capability_check`) | New-File Searchable `p95` | App Footprint | 60s Idle CPU | iCloud Zero-Pull |",
            "| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |",
        ]
    )

    for r in rows:
        ver_parts = []
        if r.get("version"):
            ver_parts.append(str(r["version"]))
        if r.get("build"):
            ver_parts.append(f"build {r['build']}")
        ver_suffix = f" `{' '.join(ver_parts)}`" if ver_parts else ""
        date_suffix = f" ({str(r['measured_at'])[:10]})" if r.get("measured_at") else ""
        pkg = _fmt_mb(r["dmg_mb"]) if r["dmg_mb"] is not None else _fmt_mb(r["app_size_mb"])
        fp_txt = _fmt_mib(r["app_footprint_mib"])
        proc_cnt = int(r.get("app_process_count") or 0)
        if r["app_footprint_mib"] is not None and proc_cnt > 1:
            fp_txt = f"{fp_txt} ({proc_cnt}p)"
        lines.append(
            f"| **{r['label']}**{ver_suffix}{date_suffix} | {pkg} | {_fmt_ms(r['wake_p95_ms'])} | "
            f"{_fmt_ms(r['search_p95_ms'])} | {_fmt_pct(r['hit_rate'])} | {r['pinyin_status']} | "
            f"{_fmt_s(r['tts_p95_s'])} | {fp_txt} | "
            f"{_fmt_cpu(r['idle_cpu_pct'])} | {r['icloud_verdict']} |"
        )

    merge_meta = summary.get("merge_meta") or {}
    if merge_meta.get("baseline_merged"):
        lines.append("")
        drift_note = ""
        if merge_meta.get("os_minor_drift"):
            vers = ", ".join(merge_meta.get("os_versions") or [])
            drift_note = f" Minor OS version drift allowed on identical CPU ({vers})."
        lines.append(
            f"> **Same-Machine Baseline Merge**: Fresh results override matching tools from `--baseline-dir` "
            f"after validating platform, corpus SHA-256, queries SHA-256, run tier, and CPU match.{drift_note}"
        )

    mds_rows = [r for r in rows if r.get("shared_mds_mib") is not None]
    lines.extend(
        [
            "",
            "## 2. Shared macOS Spotlight Infrastructure (`mds` / `mds_stores`) & Multi-Process Accounting",
            "",
            "Spotlight, Raycast, Alfred, and Ueli 9 (MIT, Electron) rely on macOS's shared `mds` / `mds_stores` daemon; "
            "its physical memory is reported separately below rather than attributed to any single third-party app. "
            "Multi-process Electron launchers (such as Ueli 9's main + Renderer/GPU/Plugin Helper processes) are summed transparently "
            "with kernel-deduplicated `footprint --noCategories` (`Summary Footprint:`) and marked with `(Np)`.",
            "",
            "| Process Group | Measured Footprint | Notes |",
            "| :--- | :---: | :--- |",
        ]
    )
    if mds_rows:
        peak_mds = max(float(r["shared_mds_mib"]) for r in mds_rows)
        lines.append(
            f"| **`mds` + `mds_stores` (Shared System)** | **{_fmt_mib(peak_mds)}** | "
            "Required by Spotlight, Raycast File Search, Alfred, and Ueli 9; not used by Lumen |"
        )
    else:
        lines.append("| **`mds` + `mds_stores` (Shared System)** | TBD | Pending local macOS run |")

    lines.extend(
        [
            "",
            "## 3. Scope & Fairness Boundaries",
            "",
            "- **Same-layer timing only**: Every number above measures end-to-end GUI pixel latency from recorded frames; internal CLI/daemon timings are excluded.",
            "- **Raycast dual entry**: Both `Raycast (Root Search)` and `Raycast (Search Files)` are reported separately.",
            "- **Open-source Electron accounting**: `Ueli 9 (Electron)` sums its main process plus all Electron Helper (Renderer/GPU/Plugin) and descendant processes transparently.",
            "- **Pinyin capability gap**: Tools with 0% recall on `pinyin_initials` are marked `Capability Gap` and excluded from aggregate latency and speedup ratios.",
            "- **Out of scope**: Third-party SaaS extension stores (Raycast Store / Alfred Workflows), system settings deep actions, and cloud clipboard sync.",
            "- **No cross-OS chart mixing**: Compare Windows launchers (`lumen-win`, `flow-launcher`, `powertoys-run`, `everything`) separately via `benchmarks/launcher-bench/win/`.",
            "",
        ]
    )
    return "\n".join(lines)


def compare_results(
    results_dir: Path,
    out_dir: Path,
    include_missing_tbd: bool = True,
    baseline_dir: Path | None = None,
    allow_os_minor_drift: bool = False,
) -> dict[str, Any]:
    """Generate comparison.md, bench-shootout-dark.svg, and bench-shootout-light.svg."""
    out_dir = out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    summary = build_comparison_summary(
        results_dir,
        include_missing_tbd=include_missing_tbd,
        baseline_dir=baseline_dir,
        allow_os_minor_drift=allow_os_minor_drift,
    )

    md_path = out_dir / "comparison.md"
    dark_svg_path = out_dir / "bench-shootout-dark.svg"
    light_svg_path = out_dir / "bench-shootout-light.svg"

    md_path.write_text(render_comparison_markdown(summary), encoding="utf-8")
    dark_svg_path.write_text(render_shootout_svg(summary, theme="dark"), encoding="utf-8")
    light_svg_path.write_text(render_shootout_svg(summary, theme="light"), encoding="utf-8")

    return {
        "synthetic_fixture": summary["synthetic_fixture"],
        "tools_count": len(summary["rows"]),
        "comparison_md": str(md_path),
        "dark_svg": str(dark_svg_path),
        "light_svg": str(light_svg_path),
    }
