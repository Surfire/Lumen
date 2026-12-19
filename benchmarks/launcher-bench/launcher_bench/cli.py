"""CLI entrypoint for launcher-bench."""

from __future__ import annotations

import argparse
import json
from pathlib import Path
from typing import Sequence

from . import DEFAULT_QUERIES_PER_CATEGORY, DEFAULT_ROUNDS, DEFAULT_SEED, __version__
from .analyzer import analyze_recording
from .compare import compare_results
from .corpus import prepare_corpus
from .profiles import CANONICAL_TOOL_ORDER
from .runner import run_benchmark, run_preflight


def _parse_roi(raw: str | None) -> tuple[float, float, float, float] | None:
    if not raw:
        return None
    parts = [float(p.strip()) for p in raw.split(",") if p.strip()]
    if len(parts) != 4:
        raise argparse.ArgumentTypeError("--roi must be 4 comma-separated floats: x,y,w,h")
    return (parts[0], parts[1], parts[2], parts[3])


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="launcher-bench",
        description="Reproducible black-box macOS launcher benchmark harness (MIT).",
    )
    parser.add_argument("--version", action="version", version=f"%(prog)s {__version__}")
    sub = parser.add_subparsers(dest="command", required=True)

    # prepare
    p_prep = sub.add_parser("prepare", help="Generate deterministic APFS corpus and blind queries.json")
    p_prep.add_argument("--entries", type=int, required=True, help="Total files to generate (e.g. 10000, 500000, 1000000)")
    p_prep.add_argument("--corpus", type=Path, required=True, help="Isolated corpus directory")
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
    p_pre = sub.add_parser("preflight", help="Check installed app, running processes, Spotlight status, and permissions")
    p_pre.add_argument("--tool", choices=CANONICAL_TOOL_ORDER, required=True, help="Launcher profile to inspect")
    p_pre.add_argument("--corpus", type=Path, required=True, help="Prepared corpus directory")
    p_pre.add_argument("--app-path", type=Path, default=None, help="Explicit .app bundle path override")

    # run
    p_run = sub.add_parser("run", help="Run black-box ScreenCaptureKit + CGEvent benchmark for one launcher")
    p_run.add_argument("--tool", choices=CANONICAL_TOOL_ORDER, required=True, help="Launcher profile to benchmark")
    p_run.add_argument("--corpus", type=Path, required=True, help="Prepared corpus directory")
    p_run.add_argument("--out-dir", type=Path, required=True, help="Output directory for raw/, results/, environment.json")
    p_run.add_argument("--dry-run", action="store_true", help="Run preflight and environment capture only (no GUI injection)")
    p_run.add_argument("--fps", type=int, choices=(60, 120), default=60, help="ScreenCaptureKit FPS (60 or 120)")
    p_run.add_argument("--hotkey", type=str, default=None, help="Override launcher hotkey (e.g. option+space, command+space)")
    p_run.add_argument("--prefix", type=str, default=None, help="Override query prefix (e.g. \"'\")")
    p_run.add_argument("--roi", type=str, default=None, help="Normalized ROI override: x,y,w,h")
    p_run.add_argument("--app-path", type=Path, default=None, help="Explicit .app bundle path override")
    p_run.add_argument("--dmg", type=Path, default=None, help="Optional official .dmg path to record installer size")
    p_run.add_argument("--icloud-dir", type=Path, default=None, help="Optional iCloud Drive test dir containing SF_DATALESS placeholders")
    p_run.add_argument("--tts-count", type=int, default=20, help="Time-to-Searchable new file count (default: 20)")
    p_run.add_argument("--tts-spacing", type=float, default=2.0, help="Seconds between new file creations (default: 2.0)")
    p_run.add_argument("--idle-seconds", type=float, default=60.0, help="Steady-state idle CPU sampling window (default: 60)")
    p_run.add_argument("--cooldown-seconds", type=float, default=10.0, help="Idle settle seconds before footprint measurement")
    p_run.add_argument("--keep-probes", action="store_true", help="Keep Time-to-Searchable probe files after run")

    # analyze
    p_ana = sub.add_parser("analyze", help="Parse T0->T1 and T2->T3 latencies from recorded video or frame dir")
    src_group = p_ana.add_mutually_exclusive_group(required=True)
    src_group.add_argument("--video", type=Path, help="Recorded .mp4 video path")
    src_group.add_argument("--frames-dir", type=Path, help="Directory of ordered .ppm/.png frames")
    p_ana.add_argument("--events", type=Path, required=True, help="Recorded trial events JSON path")
    p_ana.add_argument("--tool", choices=CANONICAL_TOOL_ORDER, required=True, help="Tool ID")
    p_ana.add_argument("--out", type=Path, required=True, help="Output analysis JSON path")
    p_ana.add_argument("--roi", type=str, default=None, help="Normalized ROI override: x,y,w,h")

    # compare
    p_cmp = sub.add_parser("compare", help="Build Markdown comparison and dark/light Surfire SVGs from results/")
    p_cmp.add_argument("--results-dir", type=Path, required=True, help="Directory containing <tool>.json result files")
    p_cmp.add_argument("--out-dir", type=Path, required=True, help="Output directory for comparison.md and SVGs")
    p_cmp.add_argument(
        "--only-present",
        action="store_true",
        help="Omit missing tools instead of marking them TBD",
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
        out = run_preflight(
            tool_id=ns.tool,
            corpus_dir=ns.corpus,
            app_path_override=ns.app_path,
            dry_run=True,
        )
    elif ns.command == "run":
        out = run_benchmark(
            tool_id=ns.tool,
            corpus_dir=ns.corpus,
            out_dir=ns.out_dir,
            dry_run=ns.dry_run,
            fps=ns.fps,
            hotkey_override=ns.hotkey,
            prefix_override=ns.prefix,
            roi_norm=_parse_roi(ns.roi),
            app_path_override=ns.app_path,
            dmg_path=ns.dmg,
            icloud_dir=ns.icloud_dir,
            tts_count=ns.tts_count,
            tts_spacing_s=ns.tts_spacing,
            idle_seconds=ns.idle_seconds,
            cooldown_before_footprint_s=ns.cooldown_seconds,
            keep_probes=ns.keep_probes,
        )
    elif ns.command == "analyze":
        out = analyze_recording(
            events_path=ns.events,
            tool_id=ns.tool,
            video_path=ns.video,
            frames_dir=ns.frames_dir,
            roi_norm=_parse_roi(ns.roi),
        )
        ns.out.parent.mkdir(parents=True, exist_ok=True)
        ns.out.write_text(json.dumps(out, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    elif ns.command == "compare":
        out = compare_results(
            results_dir=ns.results_dir,
            out_dir=ns.out_dir,
            include_missing_tbd=not ns.only_present,
        )
    else:
        parser.error(f"Unknown command: {ns.command}")
        return 2

    print(json.dumps(out, ensure_ascii=False, indent=2))
    return 0
