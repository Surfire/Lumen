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


def _extract_row(tool_id: str, doc: dict[str, Any] | None) -> dict[str, Any]:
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
) -> tuple[dict[str, dict[str, Any]], dict[str, Any] | None, bool]:
    """Load tool result JSONs and optional environment.json from results_dir."""
    results_dir = results_dir.resolve()
    if not results_dir.is_dir():
        raise FileNotFoundError(f"Results directory does not exist: {results_dir}")

    ignored_names = {"environment.json", "queries.json", "corpus_manifest.json"}
    loaded: dict[str, dict[str, Any]] = {}
    is_synthetic = False
    env_doc: dict[str, Any] | None = None

    env_path = results_dir / "environment.json"
    if not env_path.is_file() and (results_dir.parent / "environment.json").is_file():
        env_path = results_dir.parent / "environment.json"
    if env_path.is_file():
        env_doc = json.loads(env_path.read_text(encoding="utf-8"))

    for json_file in sorted(results_dir.glob("*.json")):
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

    ordered_ids: list[str] = []
    for tid in CANONICAL_TOOL_ORDER:
        if tid in loaded or include_missing_tbd:
            ordered_ids.append(tid)
    for tid in sorted(loaded.keys()):
        if tid not in ordered_ids:
            ordered_ids.append(tid)

    ordered_docs: dict[str, dict[str, Any] | None] = {tid: loaded.get(tid) for tid in ordered_ids}
    return ordered_docs, env_doc, is_synthetic


def build_comparison_summary(
    results_dir: Path,
    include_missing_tbd: bool = True,
) -> dict[str, Any]:
    """Build normalized comparison rows, speedup notes, and environment summary."""
    ordered_docs, env_doc, is_synthetic = load_results_directory(
        results_dir, include_missing_tbd=include_missing_tbd
    )
    rows = [_extract_row(tid, doc) for tid, doc in ordered_docs.items()]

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
        ver_suffix = f" `{r['version']}`" if r.get("version") else ""
        pkg = _fmt_mb(r["dmg_mb"]) if r["dmg_mb"] is not None else _fmt_mb(r["app_size_mb"])
        fp_txt = _fmt_mib(r["app_footprint_mib"])
        proc_cnt = int(r.get("app_process_count") or 0)
        if r["app_footprint_mib"] is not None and proc_cnt > 1:
            fp_txt = f"{fp_txt} ({proc_cnt}p)"
        lines.append(
            f"| **{r['label']}**{ver_suffix} | {pkg} | {_fmt_ms(r['wake_p95_ms'])} | "
            f"{_fmt_ms(r['search_p95_ms'])} | {_fmt_pct(r['hit_rate'])} | {r['pinyin_status']} | "
            f"{_fmt_s(r['tts_p95_s'])} | {fp_txt} | "
            f"{_fmt_cpu(r['idle_cpu_pct'])} | {r['icloud_verdict']} |"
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
) -> dict[str, Any]:
    """Generate comparison.md, bench-shootout-dark.svg, and bench-shootout-light.svg."""
    out_dir = out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    summary = build_comparison_summary(results_dir, include_missing_tbd=include_missing_tbd)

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
