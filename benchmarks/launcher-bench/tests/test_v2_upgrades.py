"""Deterministic zero-sleep unit tests for launcher-bench v2 upgrades."""

from __future__ import annotations

import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

BENCH_ROOT = Path(__file__).resolve().parent.parent
WIN_ROOT = BENCH_ROOT / "win"
for entry in (str(BENCH_ROOT), str(WIN_ROOT)):
    if entry not in sys.path:
        sys.path.insert(0, entry)

from launcher_bench.analyzer import analyze_frame_stream  # noqa: E402
from launcher_bench.cli import _parse_roi_arg, build_parser as build_mac_parser, main as mac_main  # noqa: E402
from launcher_bench.compare import compare_results  # noqa: E402
from launcher_bench.corpus import prepare_corpus  # noqa: E402
from launcher_bench.side_by_side import (  # noqa: E402
    auto_select_queries,
    build_gif_ffmpeg_command,
    build_side_by_side_ffmpeg_command,
    compute_alignment_window,
    export_side_by_side,
    parse_raw_spec,
    resolve_tool_sources,
)
from launcher_bench.sync_bar import stamp_sync_bar_rgb  # noqa: E402
from launcher_bench.tiers import (  # noqa: E402
    evaluate_smoke_diagnostics,
    resolve_tier_runtime_options,
    select_schedule_for_tier,
)
from win_bench.analyzer import analyze_win_observations  # noqa: E402
from win_bench.cli import build_parser as build_win_parser  # noqa: E402
from win_bench.compare import compare_win_results  # noqa: E402

MAC_CLI = BENCH_ROOT / "launcher-bench"
WIN_CLI = WIN_ROOT / "launcher_bench_win.py"
SWIFT_HELPER = BENCH_ROOT / "swift" / "LauncherBenchHelper.swift"
CS_HELPER = WIN_ROOT / "helper" / "LauncherBenchWinHelper.cs"


def _make_full_schedule() -> list[dict]:
    cats = (
        ("exact_ascii", "exact", False),
        ("multiword_camelcase", "camel", False),
        ("cjk_fullname", "cjk", False),
        ("pinyin_initials", "pinyin", True),
    )
    items: list[dict] = []
    idx = 0
    for r in (1, 2, 3):
        for cat, prefix, cap in cats:
            for i in range(1, 11):
                idx += 1
                items.append(
                    {
                        "trial_index": idx,
                        "round": r,
                        "query_id": f"{prefix}_{i:02d}",
                        "category": cat,
                        "query": f"q-{prefix}-{i:02d}",
                        "expected_filename": f"q-{prefix}-{i:02d}.txt",
                        "expected_relpath": f"shard-000/q-{prefix}-{i:02d}.txt",
                        "capability_check": cap,
                    }
                )
    return items


def _make_merge_doc(
    platform: str,
    tool: str,
    display_name: str,
    short_label: str,
    version: str,
    build: str,
    measured_at: str,
    corpus_sha: str = "aaa111",
    queries_sha: str = "bbb222",
    run_tier: str = "full",
    cpu_brand: str = "Apple M4 Max",
    os_version: str = "15.2",
    search_p95: float = 50.0,
) -> dict:
    return {
        "schema_version": 1,
        "platform": platform,
        "status": "measured",
        "run_tier": run_tier,
        "measured_at": measured_at,
        "synthetic_fixture": True,
        "tool": tool,
        "display_name": display_name,
        "short_label": short_label,
        "tool_metadata": {"version": version, "build": build},
        "machine": {"cpu_brand": cpu_brand, "os_version": os_version},
        "corpus": {
            "entries": 500000,
            "seed": 42,
            "corpus_paths_sha256": corpus_sha,
            "queries_sha256": queries_sha,
        },
        "latency": {
            "overall_excluding_capability_checks": {
                "samples": 90,
                "hits": 90,
                "misses": 0,
                "top5_hit_rate": 1.0,
                "wake_latency_ms": {"p50_ms": 30.0, "p95_ms": 40.0},
                "search_to_screen_ms": {"p50_ms": search_p95 * 0.8, "p95_ms": search_p95},
            },
            "categories": {},
        },
        "time_to_searchable": {"samples": 20, "p50_s": 0.5, "p95_s": 1.0, "timeout_pct": 0.0},
        "memory_and_size": {"app_footprint_mib": 70.0, "total_private_working_set_mib": 70.0, "process_count": 1},
        "idle_cpu": {"mean_cpu_pct": 0.05},
        "icloud_zero_pull": {"status": "PASS", "verdict": "PASS"},
    }


class RunTierAndSmokeTests(unittest.TestCase):
    def test_schedule_selection_smoke_quick_full(self) -> None:
        sched = _make_full_schedule()
        self.assertEqual(len(select_schedule_for_tier(sched, "full")), 120)

        quick = select_schedule_for_tier(sched, "quick")
        self.assertEqual(len(quick), 20)
        self.assertEqual([t["trial_index"] for t in quick], list(range(1, 21)))
        counts_q: dict[str, int] = {}
        for t in quick:
            counts_q[t["category"]] = counts_q.get(t["category"], 0) + 1
        self.assertEqual(
            counts_q,
            {"exact_ascii": 5, "multiword_camelcase": 5, "cjk_fullname": 5, "pinyin_initials": 5},
        )

        smoke = select_schedule_for_tier(sched, "smoke")
        self.assertEqual(len(smoke), 5)
        self.assertEqual(
            [t["query_id"] for t in smoke],
            ["exact_01", "exact_02", "camel_01", "cjk_01", "pinyin_01"],
        )

    def test_runtime_defaults_force_zero_on_smoke(self) -> None:
        # Smoke ALWAYS forces 0/0/0 even if caller passes non-zero overrides.
        self.assertEqual(resolve_tier_runtime_options("smoke", tts_count=20, idle_seconds=60.0, cooldown_seconds=10.0), (0, 0.0, 0.0))
        self.assertEqual(resolve_tier_runtime_options("quick"), (5, 15.0, 5.0))
        self.assertEqual(resolve_tier_runtime_options("full"), (20, 60.0, 10.0))

    def test_smoke_diagnostics_all_codes(self) -> None:
        good = {
            "sync_bar_decoded_frames": 120,
            "roi_norm": [0.2, 0.14, 0.6, 0.56],
            "overall_excluding_capability_checks": {"top5_hit_rate": 1.0},
            "trials": [{"wake_ms": 30.0, "state_desync": False} for _ in range(5)],
        }
        diag_ok = evaluate_smoke_diagnostics(good)
        self.assertTrue(diag_ok["ok"])
        self.assertEqual(diag_ok["codes"], [])

        bad = {
            "sync_bar_decoded_frames": 0,
            "roi_norm": [0.2, 0.14, 0.05, 0.56],
            "roi_clipped": True,
            "overall_excluding_capability_checks": {"top5_hit_rate": 0.5},
            "trials": [
                {"wake_ms": 30.0, "state_desync": False},
                {"wake_ms": None, "state_desync": True},
            ],
        }
        diag_bad = evaluate_smoke_diagnostics(bad)
        self.assertFalse(diag_bad["ok"])
        self.assertEqual(
            set(diag_bad["codes"]),
            {"sync_bar_unreadable", "hotkey_not_triggering", "roi_clipped", "state_desync", "low_hit_rate"},
        )

    def test_cli_smoke_nonzero_exit_on_diagnostic_failure(self) -> None:
        fake_out = {
            "status": "measured",
            "run_tier": "smoke",
            "smoke_diagnostics": {"ok": False, "codes": ["sync_bar_unreadable"]},
        }
        with mock.patch("launcher_bench.cli.run_benchmark", return_value=fake_out), mock.patch(
            "sys.stdout", new_callable=io.StringIO
        ) as buf:
            rc = mac_main(["run", "--tool", "lumen", "--corpus", "/tmp/c", "--out-dir", "/tmp/o", "--mode", "smoke"])
        self.assertEqual(rc, 1)
        self.assertIn("sync_bar_unreadable", buf.getvalue())

    def test_cli_dry_run_modes_macos_and_windows(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            corpus = root / "corpus"
            prepare_corpus(corpus, entries=200, seed=42)

            mac_out = root / "mac_out"
            mac_res = subprocess.run(
                [str(MAC_CLI), "run", "--tool", "lumen", "--corpus", str(corpus), "--out-dir", str(mac_out), "--mode", "smoke", "--roi", "auto", "--dry-run"],
                capture_output=True,
                text=True,
                check=True,
                timeout=30,
            )
            mac_doc = json.loads(mac_res.stdout)
            self.assertEqual(mac_doc["run_tier"], "smoke")
            self.assertEqual(mac_doc["scheduled_trials"], 5)
            self.assertEqual(mac_doc["tts_count"], 0)
            self.assertEqual(mac_doc["idle_seconds"], 0.0)
            self.assertEqual(mac_doc["roi_mode"], "auto")

            win_out = root / "win_out"
            win_res = subprocess.run(
                [sys.executable, str(WIN_CLI), "run", "--launcher", "lumen-win", "--corpus", str(corpus), "--out-dir", str(win_out), "--mode", "quick", "--roi", "auto", "--dry-run"],
                capture_output=True,
                text=True,
                check=True,
                timeout=30,
            )
            win_doc = json.loads(win_res.stdout)
            self.assertEqual(win_doc["run_tier"], "quick")
            self.assertEqual(win_doc["scheduled_trials"], 20)
            self.assertEqual(win_doc["idle_seconds"], 15.0)
            self.assertEqual(win_doc["roi_mode"], "auto")


class ClosedLoopAndAutoRoiTests(unittest.TestCase):
    def test_parse_roi_arg_auto_and_manual(self) -> None:
        self.assertEqual(_parse_roi_arg("auto"), (None, True))
        self.assertEqual(_parse_roi_arg("AUTO"), (None, True))
        self.assertEqual(_parse_roi_arg("0.1,0.2,0.5,0.4"), ((0.1, 0.2, 0.5, 0.4), False))
        self.assertEqual(_parse_roi_arg(None), (None, False))

        mac_ns = build_mac_parser().parse_args(
            ["analyze", "--frames-dir", "/tmp/f", "--events", "/tmp/e", "--tool", "lumen", "--out", "/tmp/o", "--roi", "auto"]
        )
        self.assertEqual(mac_ns.roi, "auto")
        win_ns = build_win_parser().parse_args(
            ["run", "--launcher", "lumen-win", "--corpus", "/tmp/c", "--out-dir", "/tmp/o", "--roi", "auto"]
        )
        self.assertEqual(win_ns.roi, "auto")

    def test_analyzer_prefers_detected_roi_and_propagates_desync_and_sync_offset(self) -> None:
        w, h = 320, 120
        buf = bytearray([20, 20, 20] * (w * h))
        stamp_sync_bar_rgb(buf, w, h, t_ms=500, scale=1)
        events_doc = {
            "fps": 60,
            "prefix": "",
            "detected_roi_norm": [0.15, 0.12, 0.70, 0.50],
            "roi_clipped": False,
            "events": [
                {
                    "trial_index": 1,
                    "round": 1,
                    "query_id": "exact_01",
                    "category": "exact_ascii",
                    "query": "a.txt",
                    "expected_filename": "a.txt",
                    "capability_check": False,
                    "t0_hotkey_ms": 510,
                    "t2_last_key_ms": 600,
                    "t_dismiss_ms": 800,
                    "state_desync": True,
                }
            ],
        }
        report = analyze_frame_stream(
            [(0, 100.0, w, h, bytes(buf))],
            events_doc=events_doc,
            tool_id="lumen",
            ocr_fn=lambda _a, _r: [],
            roi_auto=True,
        )
        self.assertEqual(report["roi_norm"], [0.15, 0.12, 0.70, 0.50])
        self.assertEqual(report["detected_roi_norm"], [0.15, 0.12, 0.70, 0.50])
        self.assertEqual(report["state_desync_count"], 1)
        self.assertTrue(report["trials"][0]["state_desync"])
        self.assertEqual(report["sync_offset_ms"], 400.0)
        self.assertFalse(report["roi_clipped"])

        # Verify first decoded sync_offset_ms is preserved when tail PTS drifts.
        buf_tail = bytearray([20, 20, 20] * (w * h))
        stamp_sync_bar_rgb(buf_tail, w, h, t_ms=520, scale=1)
        report_drift = analyze_frame_stream(
            [(0, 100.0, w, h, bytes(buf)), (1, 12000.0, w, h, bytes(buf_tail))],
            events_doc=events_doc,
            tool_id="lumen",
            ocr_fn=lambda _a, _r: [],
            roi_auto=True,
        )
        self.assertEqual(report_drift["sync_offset_ms"], 400.0)

        win_report = analyze_win_observations(events_doc, tool_id="lumen-win", roi_auto=True)
        self.assertEqual(win_report["roi_norm"], [0.15, 0.12, 0.70, 0.50])
        self.assertEqual(win_report["state_desync_count"], 1)

    def test_swift_and_cs_helpers_contain_closed_loop_guards(self) -> None:
        swift_text = SWIFT_HELPER.read_text(encoding="utf-8")
        for token in (
            "import Carbon",
            "TISCopyCurrentKeyboardInputSource",
            "TISCopyCurrentASCIICapableKeyboardInputSource",
            "TISSelectInputSource",
            "CGWindowListCopyWindowInfo",
            "ensureWindowClosedBeforeTrial",
            "state_desync",
            "detected_roi_norm",
            "roi_clipped",
            "CGEventSource(stateID: .privateState)",
            "up.flags = []",
            "down.flags = []",
        ):
            self.assertIn(token, swift_text)
        self.assertNotIn("CGEventSource(stateID: .hidSystemState)", swift_text)

        cs_text = CS_HELPER.read_text(encoding="utf-8")
        for token in (
            "public static class WindowInspector",
            "IsWindowVisible",
            "GetWindowRect",
            "EnsureWindowClosed",
            "StateDesync",
            "DetectedRoiNorm",
        ):
            self.assertIn(token, cs_text)


class CorpusReuseAndBaselineMergeTests(unittest.TestCase):
    def test_corpus_reuse_if_valid_and_queries_checksum_detection(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            corpus = Path(tmp) / "corpus"
            first = prepare_corpus(corpus, entries=200, seed=42, reuse_if_valid=True)
            self.assertEqual(first["status"], "created")
            self.assertTrue(first["queries_sha256"])

            manifest_path = corpus / "corpus_manifest.json"
            queries_path = corpus / "queries.json"
            mtime_before = manifest_path.stat().st_mtime_ns

            reused = prepare_corpus(corpus, entries=200, seed=42, reuse_if_valid=True)
            self.assertEqual(reused["status"], "reused")
            self.assertEqual(reused["queries_sha256"], first["queries_sha256"])
            self.assertEqual(manifest_path.stat().st_mtime_ns, mtime_before)

            # Mutate queries.json to simulate drift; reuse_if_valid must fail loudly.
            q_doc = json.loads(queries_path.read_text(encoding="utf-8"))
            q_doc["queries"][0]["query"] = "tampered"
            queries_path.write_text(json.dumps(q_doc), encoding="utf-8")
            with self.assertRaises(ValueError):
                prepare_corpus(corpus, entries=200, seed=42, reuse_if_valid=True)

    def test_macos_baseline_merge_override_validation_and_stamps(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            base_dir = root / "baseline"
            fresh_dir = root / "fresh"
            out_dir = root / "report"
            base_dir.mkdir()
            fresh_dir.mkdir()

            (base_dir / "spotlight.json").write_text(
                json.dumps(_make_merge_doc("macos", "spotlight", "macOS Spotlight", "Spotlight", "26.0", "1", "2026-12-01T00:00:00Z", search_p95=180.0)),
                encoding="utf-8",
            )
            (base_dir / "lumen.json").write_text(
                json.dumps(_make_merge_doc("macos", "lumen", "Lumen", "Lumen", "0.14.0", "88", "2026-12-01T00:00:00Z", search_p95=60.0)),
                encoding="utf-8",
            )
            (fresh_dir / "lumen.json").write_text(
                json.dumps(_make_merge_doc("macos", "lumen", "Lumen", "Lumen", "0.15.0-rc.3", "93", "2026-12-25T00:00:00Z", search_p95=38.0)),
                encoding="utf-8",
            )

            out = compare_results(fresh_dir, out_dir, baseline_dir=base_dir)
            md = Path(out["comparison_md"]).read_text(encoding="utf-8")
            dark_svg = Path(out["dark_svg"]).read_text(encoding="utf-8")
            self.assertIn("0.15.0-rc.3 build 93", md)
            self.assertIn("2026-12-25", md)
            self.assertIn("38.0 ms", md)
            self.assertIn("Same-Machine Baseline Merge", md)
            self.assertIn("0.15.0-rc.3 (b93)", dark_svg)
            self.assertNotIn("0.14.0", md)

            # Corpus mismatch rejected
            (fresh_dir / "lumen.json").write_text(
                json.dumps(_make_merge_doc("macos", "lumen", "Lumen", "Lumen", "0.15.0-rc.3", "93", "2026-12-25T00:00:00Z", corpus_sha="DIFF")),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "corpus_paths_sha256"):
                compare_results(fresh_dir, out_dir, baseline_dir=base_dir)

            # CPU mismatch rejected
            (fresh_dir / "lumen.json").write_text(
                json.dumps(_make_merge_doc("macos", "lumen", "Lumen", "Lumen", "0.15.0-rc.3", "93", "2026-12-25T00:00:00Z", cpu_brand="Apple M2")),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "CPU"):
                compare_results(fresh_dir, out_dir, baseline_dir=base_dir)

            # Run tier mismatch rejected
            (fresh_dir / "lumen.json").write_text(
                json.dumps(_make_merge_doc("macos", "lumen", "Lumen", "Lumen", "0.15.0-rc.3", "93", "2026-12-25T00:00:00Z", run_tier="quick")),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "run_tier"):
                compare_results(fresh_dir, out_dir, baseline_dir=base_dir)

            # Minor OS drift rejected by default, allowed with flag + footnote
            (fresh_dir / "lumen.json").write_text(
                json.dumps(_make_merge_doc("macos", "lumen", "Lumen", "Lumen", "0.15.0-rc.3", "93", "2026-12-25T00:00:00Z", os_version="15.4")),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "OS version mismatch"):
                compare_results(fresh_dir, out_dir, baseline_dir=base_dir, allow_os_minor_drift=False)

            out_drift = compare_results(fresh_dir, out_dir, baseline_dir=base_dir, allow_os_minor_drift=True)
            self.assertIn("Minor OS version drift", Path(out_drift["comparison_md"]).read_text(encoding="utf-8"))
            self.assertIn("OS minor drift", Path(out_drift["dark_svg"]).read_text(encoding="utf-8"))

            # Major OS drift still rejected even with allow_os_minor_drift=True
            (fresh_dir / "lumen.json").write_text(
                json.dumps(_make_merge_doc("macos", "lumen", "Lumen", "Lumen", "0.15.0-rc.3", "93", "2026-12-25T00:00:00Z", os_version="16.0")),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "OS version mismatch"):
                compare_results(fresh_dir, out_dir, baseline_dir=base_dir, allow_os_minor_drift=True)

    def test_windows_baseline_merge_and_stamps(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            base_dir = root / "win_base"
            fresh_dir = root / "win_fresh"
            out_dir = root / "win_report"
            base_dir.mkdir()
            fresh_dir.mkdir()

            (base_dir / "flow-launcher.json").write_text(
                json.dumps(_make_merge_doc("windows", "flow-launcher", "Flow Launcher (MIT)", "Flow Launcher", "1.19.0", "1", "2026-12-01T00:00:00Z", cpu_brand="AMD Ryzen 9", os_version="11.0")),
                encoding="utf-8",
            )
            (fresh_dir / "lumen-win.json").write_text(
                json.dumps(_make_merge_doc("windows", "lumen-win", "Lumen Windows", "Lumen Win", "0.15.0-rc.3", "93", "2026-12-25T00:00:00Z", cpu_brand="AMD Ryzen 9", os_version="11.0")),
                encoding="utf-8",
            )
            out = compare_win_results(fresh_dir, out_dir, baseline_dir=base_dir)
            md = Path(out["comparison_md"]).read_text(encoding="utf-8")
            self.assertIn("0.15.0-rc.3 build 93", md)
            self.assertIn("Same-Machine Baseline Merge", md)


class SideBySideExporterTests(unittest.TestCase):
    def test_parse_raw_spec_posix_and_windows(self) -> None:
        tid, vid, ev = parse_raw_spec("lumen=/tmp/a.mp4:/tmp/a_events.json")
        self.assertEqual((tid, str(vid), str(ev)), ("lumen", "/tmp/a.mp4", "/tmp/a_events.json"))

        tid_w, vid_w, ev_w = parse_raw_spec(r"lumen-win=C:\run\lumen.mp4:D:\run\lumen_events.json")
        self.assertEqual(tid_w, "lumen-win")
        self.assertEqual(str(vid_w), r"C:\run\lumen.mp4")
        self.assertEqual(str(ev_w), r"D:\run\lumen_events.json")

        with self.assertRaises(ValueError):
            parse_raw_spec("bad-spec-without-equals")

    def test_alignment_math_auto_select_and_filtergraph(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            raw_dir = root / "raw"
            res_dir = root / "results"
            raw_dir.mkdir()
            res_dir.mkdir()

            tool_ids = ("lumen", "spotlight", "raycast-root", "alfred")
            for tid in tool_ids:
                (raw_dir / f"macos_{tid}.mp4").write_bytes(b"fake")
                ev = {
                    "fps": 60,
                    "sync_offset_ms": 100.0 if tid == "lumen" else 50.0,
                    "detected_roi_norm": [0.22, 0.15, 0.56, 0.52],
                    "events": [
                        {
                            "trial_index": 1,
                            "round": 1,
                            "query_id": "exact_01",
                            "category": "exact_ascii",
                            "t0_hotkey_ms": 120.0 if tid == "lumen" else 500.0,
                            "t2_last_key_ms": 220.0 if tid == "lumen" else 600.0,
                            "t_dismiss_ms": 1000.0,
                            "capability_check": False,
                        },
                        {
                            "trial_index": 2,
                            "round": 1,
                            "query_id": "pinyin_01",
                            "category": "pinyin_initials",
                            "t0_hotkey_ms": 1200.0,
                            "t2_last_key_ms": 1300.0,
                            "t_dismiss_ms": 2000.0,
                            "capability_check": True,
                        },
                    ],
                }
                (raw_dir / f"macos_{tid}_events.json").write_text(json.dumps(ev), encoding="utf-8")
                res = {
                    "tool": tid,
                    "short_label": tid.title(),
                    "tool_metadata": {"version": "1.0"},
                    "latency": {
                        "trials": [
                            {
                                "query_id": "exact_01",
                                "round": 1,
                                "hit": True,
                                "search_ms": 42.0 if tid == "lumen" else 180.0,
                                "t3_hit_ms": 262.0 if tid == "lumen" else 780.0,
                                "capability_check": False,
                            },
                            {
                                "query_id": "pinyin_01",
                                "round": 1,
                                "hit": tid == "lumen",
                                "search_ms": 55.0 if tid == "lumen" else None,
                                "t3_hit_ms": 1355.0 if tid == "lumen" else None,
                                "capability_check": True,
                            },
                        ]
                    },
                }
                (res_dir / f"{tid}.json").write_text(json.dumps(res), encoding="utf-8")

            sources = resolve_tool_sources(run_dir=root, tools=tool_ids)
            self.assertEqual(len(sources), 4)

            picked = auto_select_queries(sources, max_queries=2)
            self.assertEqual(picked, ["pinyin_01", "exact_01"])

            # Verify sync_offset_ms + leading pad math on lumen exact_01:
            # t0_video_ms = 120 - 100 = 20ms; pre_ms = 200ms -> seek_s = 0.0, leading_pad_ms = 180ms.
            pane_lumen = compute_alignment_window(sources[0], "exact_01", pre_ms=200, post_ms=2500)
            self.assertEqual(pane_lumen.seek_s, 0.0)
            self.assertEqual(pane_lumen.leading_pad_ms, 180.0)
            self.assertEqual(pane_lumen.status_text, "Hit @ 42 ms")
            self.assertEqual(pane_lumen.roi_norm, (0.22, 0.15, 0.56, 0.52))

            # Spotlight exact_01: t0_video_ms = 500 - 50 = 450ms; pre_ms = 200ms -> seek_s = 0.25s.
            pane_spot = compute_alignment_window(sources[1], "exact_01", pre_ms=200, post_ms=2500)
            self.assertEqual(pane_spot.seek_s, 0.25)
            self.assertEqual(pane_spot.leading_pad_ms, 0.0)

            pane_gap = compute_alignment_window(sources[1], "pinyin_01", pre_ms=200, post_ms=2500)
            self.assertEqual(pane_gap.status_text, "Capability Gap")

            # Verify 2-pane drawtext command, 3-pane hstack, 4-pane 2x2 grid, and drawbox fallback
            cmd2 = build_side_by_side_ffmpeg_command([pane_lumen, pane_spot], root / "out2.mp4", use_drawtext=True)
            fc2 = cmd2[cmd2.index("-filter_complex") + 1]
            self.assertIn("hstack=inputs=2", fc2)
            self.assertIn("drawtext=", fc2)
            self.assertIn("Hit @ 42 ms", fc2)
            self.assertIn("tpad=start_duration=0.1800", fc2)

            cmd4 = build_side_by_side_ffmpeg_command(
                [compute_alignment_window(s, "exact_01") for s in sources],
                root / "out4.mp4",
                use_drawtext=False,
            )
            fc4 = cmd4[cmd4.index("-filter_complex") + 1]
            self.assertIn("vstack=inputs=2", fc4)
            self.assertNotIn("drawtext=", fc4)

            gif_cmd = build_gif_ffmpeg_command(root / "out2.mp4", root / "out2.gif")
            self.assertIn("palettegen", " ".join(gif_cmd))
            self.assertIn("paletteuse", " ".join(gif_cmd))

    def test_export_errors_without_ffmpeg_or_inputs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with mock.patch("launcher_bench.side_by_side.shutil.which", return_value=None):
                with self.assertRaisesRegex(RuntimeError, "ffmpeg"):
                    export_side_by_side(out_mp4=root / "o.mp4", run_dir=root, query_id="exact_01")
            with self.assertRaises(FileNotFoundError):
                resolve_tool_sources(run_dir=root / "missing")

    @unittest.skipUnless(shutil.which("ffmpeg") is not None, "ffmpeg not installed")
    def test_export_side_by_side_real_synthetic_ffmpeg_smoke(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            raw = root / "raw"
            raw.mkdir()
            for tid, color in (("lumen", "#113355"), ("spotlight", "#331133")):
                vid = raw / f"macos_{tid}.mp4"
                subprocess.run(
                    [
                        "ffmpeg", "-y", "-hide_banner", "-v", "error",
                        "-f", "lavfi", "-i", f"color=c={color}:s=320x240:d=1.0:r=30",
                        "-c:v", "libx264", "-pix_fmt", "yuv420p", str(vid),
                    ],
                    check=True,
                    timeout=20,
                )
                ev = {
                    "fps": 30,
                    "sync_offset_ms": 0.0,
                    "events": [
                        {
                            "trial_index": 1,
                            "round": 1,
                            "query_id": "exact_01",
                            "category": "exact_ascii",
                            "t0_hotkey_ms": 200.0,
                            "t2_last_key_ms": 300.0,
                            "t_dismiss_ms": 900.0,
                            "capability_check": False,
                        }
                    ],
                }
                (raw / f"macos_{tid}_events.json").write_text(json.dumps(ev), encoding="utf-8")

            out_mp4 = root / "sbs.mp4"
            out_gif = root / "sbs.gif"
            res = export_side_by_side(
                out_mp4=out_mp4,
                run_dir=root,
                tools=("lumen", "spotlight"),
                query_id="exact_01",
                out_gif=out_gif,
                pre_ms=100,
                post_ms=400,
                fps=30,
                width=640,
                height=360,
            )
            self.assertEqual(res["status"], "ok")
            self.assertTrue(out_mp4.is_file())
            self.assertGreater(out_mp4.stat().st_size, 1000)
            self.assertTrue(out_gif.is_file())
            self.assertGreater(out_gif.stat().st_size, 500)


if __name__ == "__main__":
    unittest.main()
