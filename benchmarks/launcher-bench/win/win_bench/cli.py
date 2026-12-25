"""CLI entrypoint for Windows black-box launcher-bench."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Sequence

from launcher_bench import DEFAULT_QUERIES_PER_CATEGORY, DEFAULT_ROUNDS, DEFAULT_SEED
from launcher_bench.corpus import prepare_corpus
from launcher_bench.side_by_side import export_side_by_side
from launcher_bench.tiers import RUN_TIERS

from . import DEFAULT_WIN_CORPUS, __version__
from .compare import compare_win_results
from .profiles import CANONICAL_WIN_TOOL_ORDER
from .runner import run_win_benchmark, run_win_preflight


def _parse_roi_arg(raw: str | None) -> tuple[tuple[float, float, float, float] | None, bool]:
    if not raw:
        return None, False
    if raw.strip().lower() == "auto":
        return None, True
    parts = [float(p.strip()) for p in raw.split(",") if p.strip()]
    if len(parts) != 4:
        raise argparse.ArgumentTypeError("--roi must be 'auto' or 4 comma-separated floats: x,y,w,h")
    return (parts[0], parts[1], parts[2], parts[3]), False


def _parse_roi(raw: str | None) -> tuple[float, float, float, float] | None:
    roi, _is_auto = _parse_roi_arg(raw)
    return roi


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="launcher-bench-win",
        description="Reproducible black-box Windows launcher benchmark harness (MIT).",
    )
    parser.add_argument("--version", action="version", version=f"%(prog)s {__version__}")
    sub = parser.add_subparsers(dest="command", required=True)

    # prepare (reuses shared macOS corpus generator for identical seed-42 paths & queries)
    p_prep = sub.add_parser("prepare", help="Generate deterministic NTFS corpus and identical 40 blind queries")
    p_prep.add_argument("--entries", type=int, default=500000, help="Total files to generate (default: 500000)")
    p_prep.add_argument("--corpus", type=Path, default=Path(DEFAULT_WIN_CORPUS), help=f"Corpus dir (default: {DEFAULT_WIN_CORPUS})")
    p_prep.add_argument("--seed", type=int, default=DEFAULT_SEED, help=f"PRNG seed (default: {DEFAULT_SEED})")
    p_prep.add_argument(
        "--queries-per-category",
        type=int,
        default=DEFAULT_QUERIES_PER_CATEGORY,
        help=f"Blind queries per category (default: {DEFAULT_QUERIES_PER_CATEGORY})",
    )
    p_prep.add_argument("--rounds", type=int, default=DEFAULT_ROUNDS, help=f"Shuffled trial rounds (default: {DEFAULT_ROUNDS})")
    p_prep.add_argument("--force", action="store_true", help="Clean and regenerate existing corpus directory")
    p_prep.add_argument(
        "--reuse-if-valid",
        action="store_true",
        help="Reuse existing corpus when manifest, queries checksum, and parameters match (preserves indexes)",
    )

    # preflight
    p_pre = sub.add_parser("preflight", help="Inspect installed launchers, OS/CPU/RAM/DPI, OCR/UIA, and running state")
    p_pre.add_argument("--launcher", choices=CANONICAL_WIN_TOOL_ORDER, default=None, help="Optional single launcher to check")
    p_pre.add_argument("--corpus", type=Path, default=None, help="Optional prepared corpus directory to verify")
    p_pre.add_argument("--exe-path", type=Path, default=None, help="Explicit executable path override")

    # run
    p_run = sub.add_parser("run", help="Run black-box Win32 SendInput + BitBlt benchmark for one Windows launcher")
    p_run.add_argument("--launcher", choices=CANONICAL_WIN_TOOL_ORDER, required=True, help="Windows launcher profile")
    p_run.add_argument("--corpus", type=Path, required=True, help="Prepared NTFS corpus directory")
    p_run.add_argument("--out-dir", type=Path, required=True, help="Output directory for raw/, results/, environment.json")
    p_run.add_argument(
        "--mode",
        choices=RUN_TIERS,
        default="full",
        help="Run tier: smoke (5 trials, fail-fast), quick (20 trials), or full (120 trials, default)",
    )
    p_run.add_argument("--dry-run", action="store_true", help="Validate config/preflight and write SHA256SUMS only")
    p_run.add_argument("--fps", type=int, choices=(30, 60, 120), default=60, help="BitBlt polling target FPS (default: 60)")
    p_run.add_argument("--hotkey", type=str, default=None, help="Override launcher hotkey (e.g. alt+space, ctrl+shift+f)")
    p_run.add_argument("--prefix", type=str, default=None, help="Override query prefix")
    p_run.add_argument("--dismiss-mode", choices=("auto", "escape", "hotkey"), default="auto", help="Window dismiss action")
    p_run.add_argument("--exe-path", type=Path, default=None, help="Explicit executable path override")
    p_run.add_argument("--installer", type=Path, default=None, help="Optional .exe/.msi installer path to record package size")
    p_run.add_argument("--idle-seconds", type=float, default=None, help="Steady-state idle CPU sampling window (tier default: 0/15/60)")
    p_run.add_argument("--cooldown-seconds", type=float, default=None, help="Settle seconds before Private WS snapshot")
    p_run.add_argument("--ocr-mode", choices=("ocr", "uia", "both", "none"), default="both", help="Top-5 verification backend")
    p_run.add_argument("--roi", type=str, default=None, help="Normalized ROI override: x,y,w,h or 'auto'")
    p_run.add_argument("--settle-ms", type=int, default=450, help="Hotkey wake settle/poll window ms (default: 450)")
    p_run.add_argument("--capture-ms", type=int, default=900, help="Post-keystroke capture window ms (default: 900)")
    p_run.add_argument("--cooldown-ms", type=int, default=400, help="Cooldown ms between trials (default: 400)")

    # compare
    p_cmp = sub.add_parser("compare", help="Build Windows Markdown report and dark/light Surfire SVGs")
    p_cmp.add_argument("--results-dir", type=Path, required=True, help="Directory containing Windows <launcher>.json files")
    p_cmp.add_argument("--out-dir", type=Path, required=True, help="Output directory for comparison-win.md and SVGs")
    p_cmp.add_argument(
        "--baseline-dir",
        type=Path,
        default=None,
        help="Optional archived same-machine baseline results directory (fresh results override matching tools)",
    )
    p_cmp.add_argument(
        "--allow-os-minor-drift",
        action="store_true",
        help="Allow minor OS version drift when merging same-CPU baseline results (adds explicit footnote)",
    )
    p_cmp.add_argument("--only-present", action="store_true", help="Omit unrun launchers instead of marking them TBD")
    p_cmp.add_argument(
        "--macos-results-dir",
        type=Path,
        default=None,
        help="Optional macOS results dir for a separate read-only reference table (never mixed into Windows SVGs)",
    )

    # export-side-by-side
    p_sbs = sub.add_parser(
        "export-side-by-side",
        help="Export T0-aligned side-by-side MP4 (and optional GIF) comparing 2-4 Windows launchers",
    )
    p_sbs.add_argument("--run-dir", type=Path, default=None, help="Shootout run directory containing raw/ and results/")
    p_sbs.add_argument(
        "--raw-spec",
        action="append",
        default=[],
        help="Explicit tool=video:events spec (repeatable, overrides --run-dir)",
    )
    p_sbs.add_argument("--tools", type=str, default=None, help="Comma-separated launcher IDs")
    q_group = p_sbs.add_mutually_exclusive_group(required=True)
    q_group.add_argument("--query-id", type=str, default=None, help="Specific query_id to export")
    q_group.add_argument("--auto-select", action="store_true", help="Auto-pick up to 3 representative contrast queries")
    p_sbs.add_argument("--out", type=Path, required=True, help="Output MP4 path")
    p_sbs.add_argument("--gif", type=Path, default=None, help="Optional output GIF path")
    p_sbs.add_argument("--pre-ms", type=int, default=200, help="Pre-T0 lead window ms (default: 200)")
    p_sbs.add_argument("--post-ms", type=int, default=2500, help="Post-T0 tail window ms (default: 2500)")
    p_sbs.add_argument("--fps", type=int, default=60, help="Output video FPS (default: 60)")

    return parser


def main(argv: Sequence[str] | None = None) -> int:
    parser = build_parser()
    ns = parser.parse_args(argv)

    if ns.command == "prepare":
        out = prepare_corpus(
            corpus_dir=ns.corpus,
            entries=ns.entries,
            seed=ns.seed,
            queries_per_category=ns.queries_per_category,
            rounds=ns.rounds,
            force=ns.force,
            reuse_if_valid=ns.reuse_if_valid,
        )
    elif ns.command == "preflight":
        out = run_win_preflight(
            launcher_id=ns.launcher,
            corpus_dir=ns.corpus,
            exe_path_override=ns.exe_path,
            dry_run=True,
        )
    elif ns.command == "run":
        roi_norm, roi_auto = _parse_roi_arg(ns.roi)
        out = run_win_benchmark(
            launcher_id=ns.launcher,
            corpus_dir=ns.corpus,
            out_dir=ns.out_dir,
            dry_run=ns.dry_run,
            fps=ns.fps,
            hotkey_override=ns.hotkey,
            prefix_override=ns.prefix,
            dismiss_mode=ns.dismiss_mode,
            exe_path_override=ns.exe_path,
            installer_path=ns.installer,
            idle_seconds=ns.idle_seconds,
            cooldown_seconds=ns.cooldown_seconds,
            ocr_mode=ns.ocr_mode,
            roi_norm=roi_norm,
            roi_auto=roi_auto,
            settle_ms=ns.settle_ms,
            capture_ms=ns.capture_ms,
            cooldown_ms=ns.cooldown_ms,
            run_tier=ns.mode,
        )
        if not ns.dry_run and ns.mode == "smoke":
            diag = out.get("smoke_diagnostics") or {}
            if not diag.get("ok", True):
                print(json.dumps(out, ensure_ascii=False, indent=2))
                return 1
    elif ns.command == "compare":
        out = compare_win_results(
            results_dir=ns.results_dir,
            out_dir=ns.out_dir,
            include_missing_tbd=not ns.only_present,
            macos_results_dir=ns.macos_results_dir,
            baseline_dir=ns.baseline_dir,
            allow_os_minor_drift=ns.allow_os_minor_drift,
        )
    elif ns.command == "export-side-by-side":
        tools_list = [t.strip() for t in ns.tools.split(",") if t.strip()] if ns.tools else None
        out = export_side_by_side(
            out_mp4=ns.out,
            run_dir=ns.run_dir,
            raw_specs=ns.raw_spec,
            tools=tools_list,
            query_id=ns.query_id,
            auto_select=ns.auto_select,
            out_gif=ns.gif,
            pre_ms=ns.pre_ms,
            post_ms=ns.post_ms,
            fps=ns.fps,
            platform_prefix="win",
        )
    else:
        parser.error(f"Unknown command: {ns.command}")
        return 2

    print(json.dumps(out, ensure_ascii=False, indent=2))
    return 0
