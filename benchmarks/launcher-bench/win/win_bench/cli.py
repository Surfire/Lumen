"""CLI entrypoint for Windows black-box launcher-bench."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Sequence

from launcher_bench import DEFAULT_QUERIES_PER_CATEGORY, DEFAULT_ROUNDS, DEFAULT_SEED
from launcher_bench.corpus import prepare_corpus

from . import DEFAULT_WIN_CORPUS, __version__
from .compare import compare_win_results
from .profiles import CANONICAL_WIN_TOOL_ORDER
from .runner import run_win_benchmark, run_win_preflight


def _parse_roi(raw: str | None) -> tuple[float, float, float, float] | None:
    if not raw:
        return None
    parts = [float(p.strip()) for p in raw.split(",") if p.strip()]
    if len(parts) != 4:
        raise argparse.ArgumentTypeError("--roi must be 4 comma-separated floats: x,y,w,h")
    return (parts[0], parts[1], parts[2], parts[3])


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
    p_run.add_argument("--dry-run", action="store_true", help="Validate config/preflight and write SHA256SUMS only")
    p_run.add_argument("--fps", type=int, choices=(30, 60, 120), default=60, help="BitBlt polling target FPS (default: 60)")
    p_run.add_argument("--hotkey", type=str, default=None, help="Override launcher hotkey (e.g. alt+space, ctrl+shift+f)")
    p_run.add_argument("--prefix", type=str, default=None, help="Override query prefix")
    p_run.add_argument("--dismiss-mode", choices=("auto", "escape", "hotkey"), default="auto", help="Window dismiss action")
    p_run.add_argument("--exe-path", type=Path, default=None, help="Explicit executable path override")
    p_run.add_argument("--installer", type=Path, default=None, help="Optional .exe/.msi installer path to record package size")
    p_run.add_argument("--idle-seconds", type=float, default=60.0, help="Steady-state idle CPU sampling window (default: 60)")
    p_run.add_argument("--cooldown-seconds", type=float, default=10.0, help="Settle seconds before Private WS snapshot")
    p_run.add_argument("--ocr-mode", choices=("ocr", "uia", "both", "none"), default="both", help="Top-5 verification backend")
    p_run.add_argument("--roi", type=str, default=None, help="Normalized ROI override: x,y,w,h")
    p_run.add_argument("--settle-ms", type=int, default=450, help="Hotkey wake settle/poll window ms (default: 450)")
    p_run.add_argument("--capture-ms", type=int, default=900, help="Post-keystroke capture window ms (default: 900)")
    p_run.add_argument("--cooldown-ms", type=int, default=400, help="Cooldown ms between trials (default: 400)")

    # compare
    p_cmp = sub.add_parser("compare", help="Build Windows Markdown report and dark/light Surfire SVGs")
    p_cmp.add_argument("--results-dir", type=Path, required=True, help="Directory containing Windows <launcher>.json files")
    p_cmp.add_argument("--out-dir", type=Path, required=True, help="Output directory for comparison-win.md and SVGs")
    p_cmp.add_argument("--only-present", action="store_true", help="Omit unrun launchers instead of marking them TBD")
    p_cmp.add_argument(
        "--macos-results-dir",
        type=Path,
        default=None,
        help="Optional macOS results dir for a separate read-only reference table (never mixed into Windows SVGs)",
    )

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
        )
    elif ns.command == "preflight":
        out = run_win_preflight(
            launcher_id=ns.launcher,
            corpus_dir=ns.corpus,
            exe_path_override=ns.exe_path,
            dry_run=True,
        )
    elif ns.command == "run":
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
            roi_norm=_parse_roi(ns.roi),
            settle_ms=ns.settle_ms,
            capture_ms=ns.capture_ms,
            cooldown_ms=ns.cooldown_ms,
        )
    elif ns.command == "compare":
        out = compare_win_results(
            results_dir=ns.results_dir,
            out_dir=ns.out_dir,
            include_missing_tbd=not ns.only_present,
            macos_results_dir=ns.macos_results_dir,
        )
    else:
        parser.error(f"Unknown command: {ns.command}")
        return 2

    print(json.dumps(out, ensure_ascii=False, indent=2))
    return 0
