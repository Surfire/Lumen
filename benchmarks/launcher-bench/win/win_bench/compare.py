"""Compare Windows launcher-bench JSON results into Markdown and dark/light Surfire SVGs."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

from launcher_bench.compare import (
    build_comparison_summary as build_macos_comparison_summary,
    validate_merged_integrity,
)

from .profiles import CANONICAL_WIN_TOOL_ORDER, WIN_TOOL_PROFILES
from .svg_render import render_win_shootout_svg


def _fmt_ms(val: float | None) -> str:
    return f"{val:.1f} ms" if val is not None else "TBD"


def _fmt_mib(val: float | None) -> str:
    return f"{val:.1f} MiB" if val is not None else "TBD"


def _fmt_mb(val: float | None) -> str:
    return f"{val:.1f} MB" if val is not None else "TBD"


def _fmt_pct(val: float | None) -> str:
    return f"{val * 100:.1f}%" if val is not None else "TBD"


def _fmt_cpu(val: float | None) -> str:
    return f"{val:.2f}%" if val is not None else "TBD"


def _extract_win_row(tool_id: str, doc: dict[str, Any] | None) -> dict[str, Any]:
    profile = WIN_TOOL_PROFILES.get(tool_id)
    default_name = profile.display_name if profile else tool_id
    default_short = profile.short_label if profile else tool_id
    default_ref = profile.reference_only if profile else False

    if doc is None or doc.get("status") == "dry_run":
        return {
            "tool": tool_id,
            "label": default_name,
            "short_label": default_short,
            "reference_only": default_ref,
            "status": "TBD",
            "version": None,
            "build": None,
            "measured_at": None,
            "installer_mb": None,
            "install_mb": None,
            "wake_p95_ms": None,
            "search_p50_ms": None,
            "search_p95_ms": None,
            "search_p99_ms": None,
            "hit_rate": None,
            "pinyin_status": "TBD",
            "main_ws_mib": None,
            "helper_ws_mib": None,
            "total_private_ws_mib": None,
            "process_count": 0,
            "helper_process_count": 0,
            "shared_windows_search_mib": None,
            "shared_external_everything_mib": None,
            "unrelated_powertoys_modules": [],
            "idle_cpu_pct": None,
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

    mem = doc.get("memory_and_size") or {}
    idle = doc.get("idle_cpu") or {}
    meta = doc.get("tool_metadata") or {}
    return {
        "tool": tool_id,
        "label": doc.get("display_name") or default_name,
        "short_label": doc.get("short_label") or default_short,
        "reference_only": bool(doc.get("reference_only", default_ref)),
        "status": doc.get("status", "measured"),
        "version": meta.get("version"),
        "build": meta.get("build"),
        "measured_at": doc.get("measured_at"),
        "installer_mb": mem.get("installer_size_mb"),
        "install_mb": mem.get("install_size_mb"),
        "wake_p95_ms": wake_stats.get("p95_ms"),
        "search_p50_ms": search_stats.get("p50_ms"),
        "search_p95_ms": search_stats.get("p95_ms"),
        "search_p99_ms": search_stats.get("p99_ms"),
        "hit_rate": overall.get("top5_hit_rate"),
        "pinyin_status": pinyin_status,
        "main_ws_mib": mem.get("main_working_set_mib"),
        "helper_ws_mib": mem.get("helper_working_set_mib"),
        "total_private_ws_mib": mem.get("total_private_working_set_mib"),
        "process_count": int(mem.get("process_count") or 0),
        "helper_process_count": int(mem.get("helper_process_count") or 0),
        "shared_windows_search_mib": mem.get("shared_windows_search_mib"),
        "shared_external_everything_mib": mem.get("shared_external_everything_mib"),
        "unrelated_powertoys_modules": list(mem.get("unrelated_powertoys_modules") or []),
        "idle_cpu_pct": idle.get("mean_cpu_pct"),
        "corpus_entries": (doc.get("corpus") or {}).get("entries"),
    }


def load_win_results_directory(
    results_dir: Path,
    include_missing_tbd: bool = True,
    baseline_dir: Path | None = None,
    allow_os_minor_drift: bool = False,
) -> tuple[dict[str, dict[str, Any] | None], dict[str, Any] | None, bool, dict[str, Any]]:
    """Load Windows result JSONs (optionally merging fresh over baseline_dir) and reject macOS."""
    results_dir = results_dir.resolve()
    if not results_dir.is_dir():
        raise FileNotFoundError(f"Windows results directory does not exist: {results_dir}")

    ignored_names = {"environment.json", "queries.json", "corpus_manifest.json"}
    loaded: dict[str, dict[str, Any]] = {}
    env_by_tool: dict[str, dict[str, Any] | None] = {}
    is_synthetic = False

    def _read_env(d: Path) -> dict[str, Any] | None:
        env_path = d / "environment.json"
        if not env_path.is_file() and (d.parent / "environment.json").is_file():
            env_path = d.parent / "environment.json"
        if env_path.is_file():
            return json.loads(env_path.read_text(encoding="utf-8"))
        return None

    def _load_one_dir(d: Path) -> dict[str, Any] | None:
        nonlocal is_synthetic
        d_env = _read_env(d)
        for json_file in sorted(d.glob("*.json")):
            if json_file.name in ignored_names or json_file.name.startswith("dry_run_"):
                continue
            doc = json.loads(json_file.read_text(encoding="utf-8"))
            plat = str(doc.get("platform") or "").lower()
            tool_id = str(doc.get("tool") or json_file.stem)
            if plat == "macos" or tool_id in {"lumen", "spotlight", "raycast-root", "raycast-files", "alfred", "ueli"}:
                raise ValueError(
                    f"Refusing to mix macOS result {json_file.name!r} into Windows comparison chart; "
                    "pass --macos-results-dir instead to render a separate read-only reference table."
                )
            if doc.get("synthetic_fixture"):
                is_synthetic = True
            loaded[tool_id] = doc
            env_by_tool[tool_id] = d_env
        return d_env

    baseline_env: dict[str, Any] | None = None
    if baseline_dir is not None:
        baseline_resolved = baseline_dir.resolve()
        if not baseline_resolved.is_dir():
            raise FileNotFoundError(f"Windows baseline directory does not exist: {baseline_resolved}")
        baseline_env = _load_one_dir(baseline_resolved)

    env_doc = _load_one_dir(results_dir) or baseline_env

    merge_meta: dict[str, Any] = {
        "baseline_merged": baseline_dir is not None,
        "os_minor_drift": False,
        "os_versions": [],
    }
    if baseline_dir is not None:
        check = validate_merged_integrity(
            [(tid, loaded[tid], env_by_tool.get(tid)) for tid in sorted(loaded.keys())],
            expected_platform="windows",
            allow_os_minor_drift=allow_os_minor_drift,
        )
        merge_meta["os_minor_drift"] = check["os_minor_drift"]
        merge_meta["os_versions"] = check["os_versions"]

    ordered_ids: list[str] = []
    for tid in CANONICAL_WIN_TOOL_ORDER:
        if tid in loaded or include_missing_tbd:
            ordered_ids.append(tid)
    for tid in sorted(loaded.keys()):
        if tid not in ordered_ids:
            ordered_ids.append(tid)

    ordered_docs: dict[str, dict[str, Any] | None] = {tid: loaded.get(tid) for tid in ordered_ids}
    return ordered_docs, env_doc, is_synthetic, merge_meta


def build_win_comparison_summary(
    results_dir: Path,
    include_missing_tbd: bool = True,
    macos_results_dir: Path | None = None,
    baseline_dir: Path | None = None,
    allow_os_minor_drift: bool = False,
) -> dict[str, Any]:
    """Build normalized Windows comparison rows plus optional separate macOS reference table."""
    ordered_docs, env_doc, is_synthetic, merge_meta = load_win_results_directory(
        results_dir,
        include_missing_tbd=include_missing_tbd,
        baseline_dir=baseline_dir,
        allow_os_minor_drift=allow_os_minor_drift,
    )
    rows = [_extract_win_row(tid, doc) for tid, doc in ordered_docs.items()]

    lumen_row = next((r for r in rows if r["tool"] == "lumen-win"), None)
    lumen_p95 = lumen_row.get("search_p95_ms") if lumen_row else None
    lumen_hit = lumen_row.get("hit_rate") if lumen_row else None

    for row in rows:
        comp_p95 = row.get("search_p95_ms")
        comp_hit = row.get("hit_rate")
        if row["tool"] == "lumen-win":
            row["speedup_vs_lumen"] = "Baseline (1.00x)" if lumen_p95 is not None else "TBD"
        elif row.get("reference_only"):
            row["speedup_vs_lumen"] = "Ref only (no launcher)"
        elif (
            lumen_p95 is not None
            and lumen_p95 > 0
            and comp_p95 is not None
            and (lumen_hit or 0.0) >= 0.90
            and (comp_hit or 0.0) >= 0.90
        ):
            row["speedup_vs_lumen"] = f"{comp_p95 / lumen_p95:.2f}x"
        elif comp_p95 is not None and (comp_hit or 0.0) < 0.90:
            row["speedup_vs_lumen"] = "N/A (recall <90%)"
        else:
            row["speedup_vs_lumen"] = "TBD"

    corpus_counts = [r["corpus_entries"] for r in rows if r.get("corpus_entries")]
    if corpus_counts:
        corpus_label = f"{corpus_counts[0]:,} NTFS Files"
    else:
        corpus_label = "500,000 NTFS Files (pending run)"

    machine_summary = None
    if env_doc and env_doc.get("platform"):
        plat = env_doc["platform"]
        cpu = plat.get("cpu_brand") or plat.get("arch") or "Windows"
        os_ver = plat.get("os_version") or ""
        mem_gib = plat.get("physical_memory_gib")
        dpi = plat.get("dpi_scale_percent")
        mem_txt = f"{mem_gib:.0f} GiB" if mem_gib else ""
        dpi_txt = f"{dpi}% DPI" if dpi else ""
        machine_summary = " · ".join(
            part for part in (cpu, f"Windows {os_ver}".strip(), mem_txt, dpi_txt) if part
        )

    macos_ref: dict[str, Any] | None = None
    if macos_results_dir is not None:
        macos_ref = build_macos_comparison_summary(macos_results_dir, include_missing_tbd=True)

    return {
        "platform": "windows",
        "synthetic_fixture": is_synthetic,
        "corpus_label": corpus_label,
        "machine_summary": machine_summary,
        "rows": rows,
        "environment": env_doc,
        "macos_reference": macos_ref,
        "merge_meta": merge_meta,
    }


def render_win_comparison_markdown(summary: dict[str, Any]) -> str:
    """Render fairness-audited Windows-only Markdown report (with optional separate macOS reference)."""
    rows: list[dict[str, Any]] = summary["rows"]
    is_synthetic = bool(summary.get("synthetic_fixture", False))

    lines: list[str] = ["# Windows Launcher Black-Box Shootout Comparison", ""]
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
    lines.append("- **Methodology**: Black-Box Win32 `SendInput` + GDI `BitBlt` + 34-bit Optical Sync Bar + WinRT OCR/UIA")
    lines.append("")

    lines.extend(
        [
            "## 1. Core Windows Black-Box Results",
            "",
            "| Launcher (Windows) | Installer / Dir | GUI Wake `p95` | Search Hit `p95` (Top-5) | Top-5 Recall | Pinyin Initials (`capability_check`) | Main RAM | Helper RAM | Total Private WS | Idle CPU |",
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
        pkg = _fmt_mb(r["installer_mb"]) if r["installer_mb"] is not None else _fmt_mb(r["install_mb"])
        total_txt = _fmt_mib(r["total_private_ws_mib"])
        if r["total_private_ws_mib"] is not None and r["process_count"] > 1:
            total_txt = f"**{total_txt}** ({r['process_count']}p)"
        lines.append(
            f"| **{r['label']}**{ver_suffix}{date_suffix} | {pkg} | {_fmt_ms(r['wake_p95_ms'])} | {_fmt_ms(r['search_p95_ms'])} | "
            f"{_fmt_pct(r['hit_rate'])} | {r['pinyin_status']} | {_fmt_mib(r['main_ws_mib'])} | "
            f"{_fmt_mib(r['helper_ws_mib'])} | {total_txt} | {_fmt_cpu(r['idle_cpu_pct'])} |"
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

    lines.extend(
        [
            "",
            "## 2. Helper & Shared System Process Breakdown",
            "",
            "Every Windows launcher's required helper processes are accounted transparently inside **Total Private WS** above "
            "(Lumen WebView2 children, PowerToys host runner `PowerToys.exe`, Flow Launcher install-dir helpers, Everything Service). "
            "Shared OS/external services are reported separately below:",
            "",
            "| Process Group | Measured Private WS | Notes |",
            "| :--- | :---: | :--- |",
        ]
    )
    search_idx_vals = [r["shared_windows_search_mib"] for r in rows if r.get("shared_windows_search_mib") is not None]
    if search_idx_vals:
        lines.append(
            f"| **`SearchIndexer.exe` (Windows Search)** | **{_fmt_mib(max(search_idx_vals))}** | "
            "Shared OS service; separate from individual launcher Private Working Set |"
        )
    else:
        lines.append("| **`SearchIndexer.exe` (Windows Search)** | TBD | Pending local Windows run |")

    ext_ev_vals = [r["shared_external_everything_mib"] for r in rows if r.get("shared_external_everything_mib") is not None]
    if ext_ev_vals:
        lines.append(
            f"| **External `Everything.exe` (Shared Backend)** | **{_fmt_mib(max(ext_ev_vals))}** | "
            "Observed during non-Everything launcher run; reported separately |"
        )

    warn_modules = sorted({m for r in rows for m in r.get("unrelated_powertoys_modules", [])})
    if warn_modules:
        lines.append("")
        lines.append(
            "> **Note — Excluded PowerToys Modules**: "
            + ", ".join(f"`{m}`" for m in warn_modules)
            + " were running during PowerToys Run measurement and excluded from its Private Working Set sum."
        )

    lines.extend(
        [
            "",
            "## 3. Scope & Fairness Boundaries",
            "",
            "- **Everything reference boundary**: `Everything (NTFS Ref)` is a closed-source Win32 NTFS MFT pure filename search reference ONLY — it has no launcher workflow, Quick Switch, AI, or file preview. It is never compared as an apples-to-apples launcher speedup multiplier.",
            "- **Same-layer timing only**: Every latency above is black-box GUI pixel timing (`T0->T1` wake, `T2->T3` query-to-Top5) across unmodified binaries.",
            "- **Pinyin capability gap**: Tools with 0% recall on `pinyin_initials` are marked `Capability Gap` and excluded from aggregate latency and speedup ratios.",
            "- **Cross-OS isolation**: Windows results are never plotted in the same SVG chart as macOS runs.",
            "",
        ]
    )

    macos_ref = summary.get("macos_reference")
    if macos_ref:
        lines.extend(
            [
                "## 4. Separate macOS Reference (Same Seed-42 Corpus, Different OS & Hardware)",
                "",
                "> Informational cross-reference ONLY — do not mix macOS and Windows latencies in one chart.",
                "",
                "| Launcher (macOS) | Wake `p95` | Search Hit `p95` | Top-5 Recall | Pinyin Initials | Footprint | Idle CPU |",
                "| :--- | :---: | :---: | :---: | :---: | :---: | :---: |",
            ]
        )
        for mr in macos_ref.get("rows", []):
            lines.append(
                f"| **{mr['label']}** | {_fmt_ms(mr['wake_p95_ms'])} | {_fmt_ms(mr['search_p95_ms'])} | "
                f"{_fmt_pct(mr['hit_rate'])} | {mr['pinyin_status']} | {_fmt_mib(mr['app_footprint_mib'])} | "
                f"{_fmt_cpu(mr['idle_cpu_pct'])} |"
            )
        lines.append("")

    return "\n".join(lines)


def compare_win_results(
    results_dir: Path,
    out_dir: Path,
    include_missing_tbd: bool = True,
    macos_results_dir: Path | None = None,
    baseline_dir: Path | None = None,
    allow_os_minor_drift: bool = False,
) -> dict[str, Any]:
    """Generate comparison-win.md, bench-win-shootout-dark.svg, and bench-win-shootout-light.svg."""
    out_dir = out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    summary = build_win_comparison_summary(
        results_dir=results_dir,
        include_missing_tbd=include_missing_tbd,
        macos_results_dir=macos_results_dir,
        baseline_dir=baseline_dir,
        allow_os_minor_drift=allow_os_minor_drift,
    )

    md_path = out_dir / "comparison-win.md"
    dark_svg_path = out_dir / "bench-win-shootout-dark.svg"
    light_svg_path = out_dir / "bench-win-shootout-light.svg"

    md_path.write_text(render_win_comparison_markdown(summary), encoding="utf-8")
    dark_svg_path.write_text(render_win_shootout_svg(summary, theme="dark"), encoding="utf-8")
    light_svg_path.write_text(render_win_shootout_svg(summary, theme="light"), encoding="utf-8")

    return {
        "platform": "windows",
        "synthetic_fixture": summary["synthetic_fixture"],
        "tools_count": len(summary["rows"]),
        "comparison_md": str(md_path),
        "dark_svg": str(dark_svg_path),
        "light_svg": str(light_svg_path),
        "macos_reference_included": macos_results_dir is not None,
    }
