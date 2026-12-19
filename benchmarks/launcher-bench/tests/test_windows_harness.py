"""Tests for Windows black-box launcher-bench harness (parity, RAM attribution, OCR, SVG, C# 5.0)."""

from __future__ import annotations

import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

BENCH_ROOT = Path(__file__).resolve().parent.parent
WIN_ROOT = BENCH_ROOT / "win"
for entry in (str(BENCH_ROOT), str(WIN_ROOT)):
    if entry not in sys.path:
        sys.path.insert(0, entry)

from launcher_bench.corpus import prepare_corpus  # noqa: E402
from launcher_bench.evidence import verify_sha256sums  # noqa: E402
from launcher_bench.sync_bar import stamp_sync_bar_rgb  # noqa: E402
from win_bench.analyzer import analyze_win_observations, analyze_win_recording  # noqa: E402
from win_bench.compare import compare_win_results  # noqa: E402
from win_bench.metrics import classify_and_sum_windows_processes  # noqa: E402
from win_bench.profiles import get_win_tool_profile  # noqa: E402

WIN_CLI = WIN_ROOT / "launcher_bench_win.py"
CS_HELPER = WIN_ROOT / "helper" / "LauncherBenchWinHelper.cs"
PS_DRIVER = WIN_ROOT / "helper" / "win-driver.ps1"
MIB = 1024 * 1024


def _write_synthetic_win_ppm(
    path: Path,
    width: int,
    height: int,
    t_ms: int,
    roi_color: tuple[int, int, int],
) -> None:
    buf = bytearray([18, 18, 22] * (width * height))
    x0, x1 = int(0.20 * width), int(0.80 * width)
    y0, y1 = int(0.14 * height), int(0.72 * height)
    r, g, b = roi_color
    row_patch = bytes([r, g, b]) * (x1 - x0)
    for y in range(y0, y1):
        start = (y * width + x0) * 3
        buf[start : start + len(row_patch)] = row_patch
    stamp_sync_bar_rgb(buf, width, height, t_ms=t_ms, scale=1)
    header = f"P6\n{width} {height}\n255\n".encode("ascii")
    path.write_bytes(header + bytes(buf))


def _make_win_synthetic_result(
    tool_id: str,
    display_name: str,
    short_label: str,
    wake_p95: float,
    search_p95: float,
    main_mib: float,
    helper_mib: float,
    proc_count: int,
    idle_cpu: float,
    installer_mb: float,
    pinyin_hit: bool,
    shared_search_mib: float | None = 185.0,
    reference_only: bool = False,
    unrelated_pt: list[str] | None = None,
) -> dict:
    return {
        "schema_version": 1,
        "platform": "windows",
        "status": "measured",
        "synthetic_fixture": True,
        "tool": tool_id,
        "display_name": display_name,
        "short_label": short_label,
        "reference_only": reference_only,
        "corpus": {"entries": 500000, "seed": 42},
        "latency": {
            "overall_excluding_capability_checks": {
                "samples": 90,
                "hits": 90,
                "misses": 0,
                "top5_hit_rate": 1.0,
                "wake_latency_ms": {"p50_ms": wake_p95 * 0.7, "p95_ms": wake_p95},
                "search_to_screen_ms": {"p50_ms": search_p95 * 0.75, "p95_ms": search_p95},
            },
            "categories": {
                "pinyin_initials": {
                    "samples": 30,
                    "hits": 30 if pinyin_hit else 0,
                    "top5_hit_rate": 1.0 if pinyin_hit else 0.0,
                    "capability_check": True,
                    "status": "ok" if pinyin_hit else "capability_gap",
                    "search_to_screen_ms": {"p95_ms": search_p95 * 1.05 if pinyin_hit else None},
                }
            },
        },
        "memory_and_size": {
            "main_working_set_mib": main_mib,
            "helper_working_set_mib": helper_mib,
            "total_private_working_set_mib": round(main_mib + helper_mib, 2),
            "process_count": proc_count,
            "helper_process_count": max(0, proc_count - 1),
            "shared_windows_search_mib": shared_search_mib,
            "unrelated_powertoys_modules": unrelated_pt or [],
            "installer_size_mb": installer_mb,
        },
        "idle_cpu": {"mean_cpu_pct": idle_cpu},
    }


class WindowsHarnessTests(unittest.TestCase):
    def test_windows_prepare_matches_macos_corpus_and_queries_deterministically(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            mac_corpus = root / "mac"
            win_corpus = root / "win"

            mac_res = prepare_corpus(mac_corpus, entries=800, seed=42)
            win_cli = subprocess.run(
                [sys.executable, str(WIN_CLI), "prepare", "--entries", "800", "--corpus", str(win_corpus), "--seed", "42"],
                capture_output=True,
                text=True,
                check=True,
                timeout=30,
            )
            win_res = json.loads(win_cli.stdout)
            self.assertEqual(win_res["corpus_paths_sha256"], mac_res["corpus_paths_sha256"])

            mac_q = json.loads((mac_corpus / "queries.json").read_text(encoding="utf-8"))
            win_q = json.loads((win_corpus / "queries.json").read_text(encoding="utf-8"))
            self.assertEqual(len(win_q["queries"]), 40)
            self.assertEqual(len(win_q["schedule"]), 120)
            self.assertEqual(win_q["queries"], mac_q["queries"])
            self.assertEqual(win_q["schedule"], mac_q["schedule"])

            pinyin = [q for q in win_q["queries"] if q["category"] == "pinyin_initials"]
            self.assertEqual(len(pinyin), 10)
            self.assertTrue(all(q["capability_check"] is True for q in pinyin))

    def test_windows_private_working_set_attribution_all_four_targets(self) -> None:
        snapshot = [
            # Lumen Windows + WebView2 children + detached Lumen user-data-dir helper
            {
                "pid": 100,
                "ppid": 4,
                "name": "lumen-win.exe",
                "executable_path": r"C:\Users\Alice\AppData\Local\Programs\Lumen\lumen-win.exe",
                "command_line": "lumen-win.exe",
                "session_id": 1,
                "private_working_set_bytes": 42 * MIB,
                "working_set_bytes": 60 * MIB,
                "cpu_pct": 0.1,
            },
            {
                "pid": 101,
                "ppid": 100,
                "name": "msedgewebview2.exe",
                "executable_path": r"C:\Program Files (x86)\Microsoft\EdgeWebView\msedgewebview2.exe",
                "command_line": r'--user-data-dir="C:\Users\Alice\AppData\Local\Lumen\WebView2"',
                "session_id": 1,
                "private_working_set_bytes": 38 * MIB,
                "working_set_bytes": 55 * MIB,
                "cpu_pct": 0.2,
            },
            {
                "pid": 102,
                "ppid": 999,
                "name": "msedgewebview2.exe",
                "executable_path": r"C:\Program Files (x86)\Microsoft\EdgeWebView\msedgewebview2.exe",
                "command_line": r'--user-data-dir="C:\Users\Alice\AppData\Local\Lumen\WebView2" --type=renderer',
                "session_id": 1,
                "private_working_set_bytes": 24 * MIB,
                "working_set_bytes": 40 * MIB,
                "cpu_pct": 0.0,
            },
            # Unrelated Edge WebView2 (must NOT be attributed to lumen-win)
            {
                "pid": 199,
                "ppid": 500,
                "name": "msedgewebview2.exe",
                "executable_path": r"C:\Program Files (x86)\Microsoft\EdgeWebView\msedgewebview2.exe",
                "command_line": r'--user-data-dir="C:\Users\Alice\AppData\Local\Teams\WebView2"',
                "session_id": 1,
                "private_working_set_bytes": 300 * MIB,
                "working_set_bytes": 350 * MIB,
                "cpu_pct": 5.0,
            },
            # Flow Launcher + bundled helper inside FlowLauncher install dir
            {
                "pid": 200,
                "ppid": 4,
                "name": "Flow.Launcher.exe",
                "executable_path": r"C:\Users\Alice\AppData\Local\FlowLauncher\app-1.19.0\Flow.Launcher.exe",
                "command_line": "Flow.Launcher.exe",
                "session_id": 1,
                "private_working_set_bytes": 140 * MIB,
                "working_set_bytes": 190 * MIB,
                "cpu_pct": 0.3,
            },
            {
                "pid": 201,
                "ppid": 200,
                "name": "Everything.exe",
                "executable_path": r"C:\Users\Alice\AppData\Local\FlowLauncher\Plugins\Everything\Everything.exe",
                "command_line": "Everything.exe -instance Flow",
                "session_id": 1,
                "private_working_set_bytes": 65 * MIB,
                "working_set_bytes": 80 * MIB,
                "cpu_pct": 0.1,
            },
            # PowerToys host runner + PowerLauncher + unrelated FancyZones module
            {
                "pid": 300,
                "ppid": 4,
                "name": "PowerToys.exe",
                "executable_path": r"C:\Program Files\PowerToys\PowerToys.exe",
                "command_line": "PowerToys.exe",
                "session_id": 1,
                "private_working_set_bytes": 45 * MIB,
                "working_set_bytes": 70 * MIB,
                "cpu_pct": 0.1,
            },
            {
                "pid": 301,
                "ppid": 300,
                "name": "PowerToys.PowerLauncher.exe",
                "executable_path": r"C:\Program Files\PowerToys\PowerToys.PowerLauncher.exe",
                "command_line": "PowerToys.PowerLauncher.exe",
                "session_id": 1,
                "private_working_set_bytes": 160 * MIB,
                "working_set_bytes": 210 * MIB,
                "cpu_pct": 0.4,
            },
            {
                "pid": 302,
                "ppid": 300,
                "name": "PowerToys.FancyZones.exe",
                "executable_path": r"C:\Program Files\PowerToys\PowerToys.FancyZones.exe",
                "command_line": "PowerToys.FancyZones.exe",
                "session_id": 1,
                "private_working_set_bytes": 55 * MIB,
                "working_set_bytes": 75 * MIB,
                "cpu_pct": 0.2,
            },
            # Standalone Everything GUI + Session-0 service
            {
                "pid": 400,
                "ppid": 4,
                "name": "Everything.exe",
                "executable_path": r"C:\Program Files\Everything\Everything.exe",
                "command_line": "Everything.exe -startup",
                "session_id": 1,
                "private_working_set_bytes": 52 * MIB,
                "working_set_bytes": 62 * MIB,
                "cpu_pct": 0.05,
            },
            {
                "pid": 401,
                "ppid": 600,
                "name": "Everything.exe",
                "executable_path": r"C:\Program Files\Everything\Everything.exe",
                "command_line": r'"C:\Program Files\Everything\Everything.exe" -svc',
                "session_id": 0,
                "private_working_set_bytes": 8 * MIB,
                "working_set_bytes": 12 * MIB,
                "cpu_pct": 0.02,
            },
            # Shared OS SearchIndexer
            {
                "pid": 900,
                "ppid": 600,
                "name": "SearchIndexer.exe",
                "executable_path": r"C:\Windows\System32\SearchIndexer.exe",
                "command_line": "SearchIndexer.exe",
                "session_id": 0,
                "private_working_set_bytes": 180 * MIB,
                "working_set_bytes": 240 * MIB,
                "cpu_pct": 0.8,
            },
        ]

        lumen_mem = classify_and_sum_windows_processes(get_win_tool_profile("lumen-win"), snapshot)
        self.assertEqual(lumen_mem["process_count"], 3)
        self.assertEqual(lumen_mem["main_working_set_mib"], 42.0)
        self.assertEqual(lumen_mem["helper_working_set_mib"], 62.0)
        self.assertEqual(lumen_mem["total_private_working_set_mib"], 104.0)
        self.assertEqual(lumen_mem["shared_windows_search_mib"], 180.0)
        self.assertAlmostEqual(lumen_mem["total_cpu_pct"], 0.3, places=3)

        flow_mem = classify_and_sum_windows_processes(get_win_tool_profile("flow-launcher"), snapshot)
        self.assertEqual(flow_mem["process_count"], 2)
        self.assertEqual(flow_mem["main_working_set_mib"], 140.0)
        self.assertEqual(flow_mem["helper_working_set_mib"], 65.0)
        self.assertEqual(flow_mem["total_private_working_set_mib"], 205.0)
        self.assertEqual(flow_mem["shared_windows_search_mib"], 180.0)
        # Standalone Everything is still visible as external backend when not Flow's child.
        self.assertEqual(flow_mem["shared_external_everything_mib"], 60.0)

        pt_mem = classify_and_sum_windows_processes(get_win_tool_profile("powertoys-run"), snapshot)
        self.assertEqual(pt_mem["process_count"], 2)
        self.assertEqual(pt_mem["main_working_set_mib"], 160.0)
        self.assertEqual(pt_mem["helper_working_set_mib"], 45.0)
        self.assertEqual(pt_mem["total_private_working_set_mib"], 205.0)
        self.assertEqual(pt_mem["unrelated_powertoys_modules"], ["PowerToys.FancyZones.exe"])

        ev_mem = classify_and_sum_windows_processes(get_win_tool_profile("everything"), snapshot)
        self.assertEqual(ev_mem["process_count"], 2)
        self.assertEqual(ev_mem["main_working_set_mib"], 52.0)
        self.assertEqual(ev_mem["helper_working_set_mib"], 8.0)
        self.assertEqual(ev_mem["total_private_working_set_mib"], 60.0)
        self.assertIsNone(ev_mem["shared_external_everything_mib"])

    def test_windows_frame_analysis_and_pinyin_capability_gap(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            frames_dir = root / "frames"
            frames_dir.mkdir()
            w, h = 640, 360

            frame_specs = [
                (0, 90, (18, 18, 22)),
                (1, 130, (60, 60, 72)),
                (2, 205, (60, 60, 72)),
                (3, 252, (90, 145, 90)),
                (4, 690, (18, 18, 22)),
                (5, 740, (60, 60, 72)),
                (6, 805, (60, 60, 72)),
                (7, 890, (180, 90, 90)),
            ]
            meta_frames = []
            for idx, t_ms, color in frame_specs:
                fname = f"frame_{idx:04d}.ppm"
                _write_synthetic_win_ppm(frames_dir / fname, w, h, t_ms=t_ms, roi_color=color)
                entry: dict = {"filename": fname, "pts_ms": float(t_ms)}
                if idx == 3:
                    entry["ocr_lines"] = [
                        {"text": "bench-0400001-alpha.pdf", "bbox": [0.1, 0.05, 0.5, 0.05]},
                        {"text": "bench-0400001-alpha.pdf", "bbox": [0.1, 0.30, 0.5, 0.05]},
                    ]
                elif idx == 7:
                    entry["ocr_lines"] = [
                        {"text": "cwbg 5001", "bbox": [0.1, 0.05, 0.5, 0.05]},
                        {"text": "No results", "bbox": [0.1, 0.30, 0.3, 0.05]},
                    ]
                meta_frames.append(entry)
            (frames_dir / "frames_meta.json").write_text(json.dumps({"frames": meta_frames}), encoding="utf-8")

            events_doc = {
                "fps": 60,
                "prefix": "",
                "events": [
                    {
                        "trial_index": 1,
                        "round": 1,
                        "query_id": "exact_01",
                        "category": "exact_ascii",
                        "query": "bench-0400001-alpha.pdf",
                        "expected_filename": "bench-0400001-alpha.pdf",
                        "capability_check": False,
                        "t0_hotkey_ms": 100,
                        "t2_last_key_ms": 200,
                        "t_dismiss_ms": 500,
                        "t1_wake_ms": 130,
                        "post_t2_observations": [
                            {
                                "t_ms": 252,
                                "source": "winrt_ocr",
                                "ocr_lines": [
                                    {"text": "bench-0400001-alpha.pdf", "bbox": [0.1, 0.05, 0.5, 0.05]},
                                    {"text": "bench-0400001-alpha.pdf", "bbox": [0.1, 0.30, 0.5, 0.05]},
                                ],
                            }
                        ],
                    },
                    {
                        "trial_index": 2,
                        "round": 1,
                        "query_id": "pinyin_01",
                        "category": "pinyin_initials",
                        "query": "cwbg 5001",
                        "expected_filename": "财务报告-5001.txt",
                        "capability_check": True,
                        "t0_hotkey_ms": 700,
                        "t2_last_key_ms": 800,
                        "t_dismiss_ms": 1100,
                        "t1_wake_ms": 740,
                        "post_t2_observations": [
                            {
                                "t_ms": 890,
                                "source": "winrt_ocr",
                                "ocr_lines": [
                                    {"text": "cwbg 5001", "bbox": [0.1, 0.05, 0.5, 0.05]},
                                    {"text": "No results", "bbox": [0.1, 0.30, 0.3, 0.05]},
                                ],
                            }
                        ],
                    },
                ],
            }
            events_path = root / "events.json"
            events_path.write_text(json.dumps(events_doc), encoding="utf-8")

            report = analyze_win_recording(events_path=events_path, tool_id="flow-launcher", frames_dir=frames_dir)
            self.assertEqual(report["sync_bar_decoded_frames"], 8)
            overall = report["overall_excluding_capability_checks"]
            self.assertEqual(overall["samples"], 1)
            self.assertEqual(overall["hits"], 1)
            self.assertEqual(overall["wake_latency_ms"]["p95_ms"], 30.0)
            self.assertEqual(overall["search_to_screen_ms"]["p95_ms"], 52.0)
            self.assertEqual(report["categories"]["pinyin_initials"]["status"], "capability_gap")
            self.assertIsNone(report["categories"]["pinyin_initials"]["search_to_screen_ms"]["p95_ms"])

            obs_only = analyze_win_observations(events_doc=events_doc, tool_id="flow-launcher")
            self.assertEqual(obs_only["overall_excluding_capability_checks"]["search_to_screen_ms"]["p95_ms"], 52.0)
            self.assertEqual(obs_only["categories"]["pinyin_initials"]["status"], "capability_gap")

    def test_windows_compare_svg_mixed_os_rejection_and_macos_reference(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            win_res_dir = root / "win_results"
            mac_res_dir = root / "mac_results"
            out_dir = root / "report"
            win_res_dir.mkdir()
            mac_res_dir.mkdir()

            win_fixtures = {
                "lumen-win.json": _make_win_synthetic_result(
                    "lumen-win", "Lumen Windows", "Lumen Win", 41.2, 49.5, 44.0, 68.5, 4, 0.05, 18.4, True
                ),
                "flow-launcher.json": _make_win_synthetic_result(
                    "flow-launcher", "Flow Launcher (MIT)", "Flow Launcher", 62.0, 148.0, 142.0, 64.0, 2, 0.25, 42.1, False
                ),
                "powertoys-run.json": _make_win_synthetic_result(
                    "powertoys-run",
                    "PowerToys Run (MIT)",
                    "PowerToys Run",
                    88.4,
                    212.5,
                    165.0,
                    48.0,
                    2,
                    0.42,
                    215.0,
                    False,
                    unrelated_pt=["PowerToys.FancyZones.exe"],
                ),
                "everything.json": _make_win_synthetic_result(
                    "everything",
                    "Everything (NTFS Ref)",
                    "Everything (Ref)",
                    32.0,
                    28.4,
                    51.0,
                    8.5,
                    2,
                    0.02,
                    2.1,
                    False,
                    reference_only=True,
                ),
            }
            for fname, payload in win_fixtures.items():
                (win_res_dir / fname).write_text(json.dumps(payload, indent=2), encoding="utf-8")

            (mac_res_dir / "lumen.json").write_text(
                json.dumps(
                    {
                        "schema_version": 1,
                        "platform": "macos",
                        "status": "measured",
                        "synthetic_fixture": True,
                        "tool": "lumen",
                        "display_name": "Lumen",
                        "short_label": "Lumen",
                        "corpus": {"entries": 500000},
                        "latency": {
                            "overall_excluding_capability_checks": {
                                "top5_hit_rate": 1.0,
                                "wake_latency_ms": {"p95_ms": 38.0},
                                "search_to_screen_ms": {"p95_ms": 45.0},
                            },
                            "categories": {},
                        },
                        "memory_and_size": {"app_footprint_mib": 72.0},
                        "idle_cpu": {"mean_cpu_pct": 0.02},
                    }
                ),
                encoding="utf-8",
            )

            out = compare_win_results(win_res_dir, out_dir, macos_results_dir=mac_res_dir)
            self.assertTrue(out["synthetic_fixture"])
            self.assertTrue(out["macos_reference_included"])
            self.assertEqual(out["tools_count"], 4)

            md_text = Path(out["comparison_md"]).read_text(encoding="utf-8")
            self.assertIn("SYNTHETIC FIXTURE ONLY", md_text)
            self.assertIn("Everything (NTFS Ref)", md_text)
            self.assertIn("Capability Gap", md_text)
            self.assertIn("PowerToys.FancyZones.exe", md_text)
            self.assertIn("Separate macOS Reference", md_text)

            dark_svg = Path(out["dark_svg"]).read_text(encoding="utf-8")
            light_svg = Path(out["light_svg"]).read_text(encoding="utf-8")
            for color in ("#0D1117", "#30363D", "#38BDF8", "#22C55E"):
                self.assertIn(color, dark_svg)
            for color in ("#FFFFFF", "#D0D7DE", "#0284C7", "#16A34A"):
                self.assertIn(color, light_svg)
            # macOS rows must NEVER be mixed into Windows SVGs
            self.assertNotIn("Spotlight", dark_svg)
            self.assertNotIn("Ueli 9", dark_svg)
            self.assertIn("Everything (NTFS Ref)", dark_svg)
            self.assertIn("CAP. GAP", dark_svg)

            for svg_path_str in (out["dark_svg"], out["light_svg"]):
                tree = ET.parse(svg_path_str)
                svg_root = tree.getroot()
                width = float(svg_root.attrib["width"])
                height = float(svg_root.attrib["height"])
                for elem in svg_root.iter():
                    if elem.tag.endswith("text"):
                        tx = float(elem.attrib["x"])
                        ty = float(elem.attrib["y"])
                        self.assertGreaterEqual(tx, 0.0)
                        self.assertLessEqual(tx, width)
                        self.assertGreater(ty, 0.0)
                        self.assertLess(ty, height)

                if shutil.which("rsvg-convert"):
                    png_path = Path(svg_path_str).with_suffix(".png")
                    subprocess.run(
                        ["rsvg-convert", "-z", "2", svg_path_str, "-o", str(png_path)],
                        check=True,
                        timeout=15,
                    )
                    raw = png_path.read_bytes()
                    self.assertTrue(raw.startswith(b"\x89PNG"))
                    self.assertGreater(len(raw), 10000)

            # Reject mixing macOS JSON into Windows results directory
            (win_res_dir / "ueli.json").write_text(
                json.dumps({"platform": "macos", "tool": "ueli", "status": "measured"}),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "macOS result"):
                compare_win_results(win_res_dir, out_dir)

    def test_windows_cli_dry_run_preflight_and_compare(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            corpus = root / "corpus"
            run_out = root / "out"
            report_out = root / "report"

            subprocess.run(
                [sys.executable, str(WIN_CLI), "prepare", "--entries", "200", "--corpus", str(corpus), "--seed", "42"],
                check=True,
                capture_output=True,
                text=True,
                timeout=30,
            )
            pre = subprocess.run(
                [sys.executable, str(WIN_CLI), "preflight", "--corpus", str(corpus)],
                check=True,
                capture_output=True,
                text=True,
                timeout=30,
            )
            pre_json = json.loads(pre.stdout)
            self.assertEqual(pre_json["platform"], "windows")
            self.assertEqual(
                set(pre_json["launchers"].keys()),
                {"lumen-win", "flow-launcher", "powertoys-run", "everything"},
            )

            dry = subprocess.run(
                [
                    sys.executable,
                    str(WIN_CLI),
                    "run",
                    "--launcher",
                    "lumen-win",
                    "--corpus",
                    str(corpus),
                    "--out-dir",
                    str(run_out),
                    "--dry-run",
                ],
                check=True,
                capture_output=True,
                text=True,
                timeout=30,
            )
            dry_json = json.loads(dry.stdout)
            self.assertEqual(dry_json["status"], "dry_run")
            self.assertEqual(dry_json["platform"], "windows")
            self.assertIsNone(dry_json["metrics"])
            ok, errs = verify_sha256sums(run_out, run_out / "SHA256SUMS.txt")
            self.assertTrue(ok, errs)

            cmp_res = subprocess.run(
                [
                    sys.executable,
                    str(WIN_CLI),
                    "compare",
                    "--results-dir",
                    str(run_out / "results"),
                    "--out-dir",
                    str(report_out),
                ],
                check=True,
                capture_output=True,
                text=True,
                timeout=30,
            )
            cmp_json = json.loads(cmp_res.stdout)
            self.assertFalse(cmp_json["synthetic_fixture"])
            self.assertEqual(cmp_json["tools_count"], 4)
            self.assertIn("TBD", Path(cmp_json["comparison_md"]).read_text(encoding="utf-8"))

    def test_cs_helper_stays_csharp5_compatible(self) -> None:
        text = CS_HELPER.read_text(encoding="utf-8")
        # Strip line comments before checking syntax patterns forbidden in C# 5.0 (PowerShell 5.1 Add-Type).
        code_lines = [line for line in text.splitlines() if not line.lstrip().startswith("//")]
        code = "\n".join(code_lines)
        self.assertNotIn("$\"", code)
        self.assertNotIn("?.", code)
        self.assertNotRegex(code, r"\bout\s+var\b")
        self.assertNotRegex(code, r"\bnameof\s*\(")
        self.assertNotRegex(code, r"\busing\s+static\b")
        self.assertNotIn("System.Web.Extensions", code)
        self.assertIn("public static class TrialDriver", code)
        self.assertIn("KEYEVENTF_UNICODE", code)
        self.assertIn("SetProcessDpiAwarenessContext", code)
        self.assertIn("SaveContrastNormalizedOcrPng", code)
        self.assertIn("IUiaSnapshotProvider", code)

        # win-driver.ps1 must stay pure 7-bit ASCII (PS 5.1 GBK-safe), blind OCR, and C# 5.0 compatible.
        ps_raw = PS_DRIVER.read_bytes()
        ps_text = ps_raw.decode("ascii")
        self.assertNotIn("Test-OcrLinesContainStem", ps_text)
        self.assertNotIn("-ExpectedFilename", ps_text)
        self.assertIn("SaveContrastNormalizedOcrPng", ps_text)
        self.assertIn("ForegroundUiaProvider", ps_text)
        self.assertIn("OutputAssembly", ps_text)
        self.assertIn("Merge-VisualRowLines", ps_text)
        cs_match = re.search(r'\$uiaSource = @"\n(.*?)\n"@', ps_text, flags=re.DOTALL)
        self.assertIsNotNone(cs_match)
        embedded_code = "\n".join(
            line for line in cs_match.group(1).splitlines() if not line.lstrip().startswith("//")
        )
        self.assertNotIn("$\"", embedded_code)
        self.assertNotIn("?.", embedded_code)
        self.assertNotRegex(embedded_code, r"\bout\s+var\b")
        self.assertNotRegex(embedded_code, r"\bnameof\s*\(")
        self.assertNotRegex(embedded_code, r"\busing\s+static\b")

    def test_cjk_spaced_ocr_and_input_chrome_echo_stripping(self) -> None:
        from launcher_bench.stats import match_expected_in_top5

        # Input bar echo with trailing UI chrome must be stripped and never count as a hit.
        echo_only = [
            {"text": "Q bench-0400081-alpha.pdf Ctrl+Y Ctrl+K", "bbox": [0.05, 0.04, 0.85, 0.03]},
        ]
        hit_echo, _ = match_expected_in_top5(
            echo_only,
            expected_filename="bench-0400081-alpha.pdf",
            query="bench-0400081-alpha.pdf",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertFalse(hit_echo)

        # Spaced dark-mode zh-Hans-CN OCR output ("财 务 报 告 · 5019 ． t") matches exact stem.
        pinyin_lines = [
            {"text": "Q cwbg 501 Ctrl+Y", "bbox": [0.05, 0.04, 0.85, 0.03]},
            {"text": "财 务 报 告 · 5019 ． t", "bbox": [0.08, 0.14, 0.40, 0.03]},
            {"text": r"C:\Users\chenm\LauncherBenchCorpus\shard-056", "bbox": [0.08, 0.18, 0.50, 0.02]},
        ]
        hit_cjk, top_lines = match_expected_in_top5(
            pinyin_lines,
            expected_filename="财务报告-5019.txt",
            query="cwbg 5019",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertTrue(hit_cjk)
        self.assertEqual(top_lines[0], "财 务 报 告 · 5019 ． t")

        # ASCII hyphen spacing introduced by WinRT OCR ("KernelTraceDump- 1104.txt") matches cleanly.
        ascii_spaced = [
            {"text": "KernelTraceDump- 1104.txt", "bbox": [0.08, 0.14, 0.45, 0.03]},
        ]
        hit_ascii, _ = match_expected_in_top5(
            ascii_spaced,
            expected_filename="KernelTraceDump-1104.txt",
            query="KernelTraceDump 1104",
            top_k=10,
            strip_input_echo=False,
        )
        self.assertTrue(hit_ascii)

        # Flow Launcher / PowerToys web-search / URL fallback rows must NEVER count as file hits.
        web_fallback = [
            {"text": "bench-0400081-alpha.pdf", "bbox": [0.10, 0.30, 0.45, 0.04]},
            {"text": "搜索 Google", "bbox": [0.10, 0.34, 0.30, 0.03]},
            {"text": "bench-0400081-alpha.pdf", "bbox": [0.10, 0.42, 0.45, 0.04]},
            {"text": "打开链接:bench-0400081-alpha.pdf", "bbox": [0.10, 0.46, 0.55, 0.03]},
        ]
        hit_web, _ = match_expected_in_top5(
            web_fallback,
            expected_filename="bench-0400081-alpha.pdf",
            query="bench-0400081-alpha.pdf",
            top_k=10,
            strip_input_echo=False,
        )
        self.assertFalse(hit_web)

        # PowerToys Run URI plugin ("https://<query>/") fallback must NEVER count as a file hit.
        uri_fallback = [
            {"text": "https://bench-0401244-alpha.log/ https://bench-0401244-alpha.log/", "bbox": [0.10, 0.30, 0.70, 0.04]},
            {"text": "h ps ： / / 系 统 性 能 压 测 记 录 · 3090 /", "bbox": [0.10, 0.36, 0.70, 0.04]},
        ]
        hit_uri, _ = match_expected_in_top5(
            uri_fallback,
            expected_filename="bench-0401244-alpha.log",
            query="bench-0401244-alpha.log",
            top_k=10,
            strip_input_echo=False,
        )
        self.assertFalse(hit_uri)
        hit_uri_cjk, _ = match_expected_in_top5(
            uri_fallback,
            expected_filename="系统性能压测记录-3090.txt",
            query="系统性能压测记录-3090",
            top_k=10,
            strip_input_echo=False,
        )
        self.assertFalse(hit_uri_cjk)

    def test_ocr_contrast_normalization_dark_light_and_scale_clamp(self) -> None:
        from win_bench.ocr_preprocess import (
            compute_clamped_scale,
            detect_dark_polarity_rgb,
            normalize_rgb_for_ocr,
        )

        # 1. Dark-mode CJK crop: 75% card, 20% selected pill, 2.5% white text, 2.5% cyan accent.
        card = bytes((28, 32, 40))
        pill = bytes((42, 56, 74))
        white_txt = bytes((230, 235, 240))
        cyan_txt = bytes((56, 189, 248))
        dim_sub = bytes((150, 150, 150))
        # Use 1000 pixels (40x25): 750 card, 200 pill, 25 white, 24 cyan, 1 dim subtitle (tests dim gray too).
        dark_rgb = card * 750 + pill * 200 + white_txt * 25 + cyan_txt * 24 + dim_sub * 1
        is_dark, median_lum = detect_dark_polarity_rgb(dark_rgb, 40, 25)
        self.assertTrue(is_dark)
        self.assertLess(median_lum, 128)

        dark_norm, dark_meta = normalize_rgb_for_ocr(dark_rgb, 40, 25)
        self.assertTrue(dark_meta["is_dark"])
        out_card = dark_norm[0]
        out_pill = dark_norm[750 * 3]
        out_white = dark_norm[950 * 3]
        out_cyan = dark_norm[975 * 3]
        out_dim = dark_norm[999 * 3]
        self.assertEqual(out_card, 255)
        self.assertGreaterEqual(out_pill, 230)
        self.assertLessEqual(out_white, 15)
        self.assertLessEqual(out_cyan, 55)
        self.assertGreaterEqual(out_pill - out_cyan, 180)
        self.assertGreaterEqual(out_card - out_cyan, 200)
        self.assertGreater(out_dim, 60)
        self.assertLess(out_dim, 150)

        # Sparse dark-mode text with 1.5% bright top chrome must keep low_cut on text luminance, not mid-tone bg.
        bright_chrome = bytes((240, 240, 240))
        sparse_text = bytes((225, 228, 232))
        sparse_bg = bytes((32, 36, 42))
        sparse_rgb = bright_chrome * 15 + sparse_text * 5 + sparse_bg * 980
        sparse_norm, sparse_meta = normalize_rgb_for_ocr(sparse_rgb, 40, 25)
        self.assertTrue(sparse_meta["is_dark"])
        self.assertLessEqual(sparse_meta["low_cut"], 30)
        self.assertEqual(sparse_norm[20 * 3], 255)
        self.assertLessEqual(sparse_norm[15 * 3], 25)

        # 2. Light-mode crop: 75% bg, 20% selected pill, 2.5% charcoal, 2.5% blue accent.
        l_bg = bytes((245, 246, 248))
        l_pill = bytes((228, 233, 240))
        l_charcoal = bytes((32, 36, 42))
        l_blue = bytes((2, 132, 199))
        light_rgb = l_bg * 750 + l_pill * 200 + l_charcoal * 25 + l_blue * 25
        is_dark_l, median_lum_l = detect_dark_polarity_rgb(light_rgb, 40, 25)
        self.assertFalse(is_dark_l)
        self.assertGreaterEqual(median_lum_l, 128)

        light_norm, light_meta = normalize_rgb_for_ocr(light_rgb, 40, 25)
        self.assertFalse(light_meta["is_dark"])
        self.assertEqual(light_norm[0], 255)
        self.assertGreaterEqual(light_norm[750 * 3], 245)
        self.assertLessEqual(light_norm[950 * 3], 15)
        self.assertLessEqual(light_norm[975 * 3], 55)

        # 3. WinRT OcrEngine.MaxImageDimension clamping.
        clamped_w, clamped_h, eff_scale = compute_clamped_scale(1228, 1252, 3, 2600)
        self.assertLessEqual(clamped_w, 2600)
        self.assertLessEqual(clamped_h, 2600)
        self.assertLess(eff_scale, 3.0)
        up_w, up_h, up_scale = compute_clamped_scale(640, 400, 3, 2600)
        self.assertEqual((up_w, up_h, up_scale), (1920, 1200, 3.0))

    def test_input_bar_echo_stripping_badge_truncated_ext_and_pinyin(self) -> None:
        from launcher_bench.stats import match_expected_in_top5

        # Stray leading badge (+4 at y=0.002) must NOT shield CJK input bar at y=0.051.
        badge_plus_echo_only = [
            {"text": "+4", "bbox": [0.94, 0.002, 0.02, 0.02]},
            {"text": "系 统 性 能 压 测 记 录 一 3090 Ctrl+Y Ctrl+K", "bbox": [0.14, 0.051, 0.70, 0.018]},
            {"text": "系 统 眩 记 录 ． 3 0 “", "bbox": [0.15, 0.100, 0.30, 0.016]},
        ]
        hit_shielded, _ = match_expected_in_top5(
            badge_plus_echo_only,
            expected_filename="系统性能压测记录-3090.txt",
            query="系统性能压测记录-3090",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertFalse(hit_shielded)

        badge_plus_real_hit = badge_plus_echo_only[:2] + [
            {"text": "系 统 性 能 压 测 记 录 · 3090 ． txt", "bbox": [0.15, 0.100, 0.35, 0.016]},
        ]
        hit_after_badge, top_after_badge = match_expected_in_top5(
            badge_plus_real_hit,
            expected_filename="系统性能压测记录-3090.txt",
            query="系统性能压测记录-3090",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertTrue(hit_after_badge)
        self.assertIn("系 统 性 能 压 测 记 录 · 3090 ． txt", top_after_badge)
        self.assertFalse(any("Ctrl+Y" in line for line in top_after_badge))

        # Exact ASCII Top-1 at y=0.100 without a stray +4 badge must NOT be stripped after y=0.05 input bar removal.
        exact_no_badge = [
            {"text": "bench-0400081-alpha.pdf", "bbox": [0.105, 0.050, 0.35, 0.019]},
            {"text": "bench-0400081-alpha.pdf", "bbox": [0.153, 0.100, 0.35, 0.016]},
        ]
        hit_exact_y10, top_exact_y10 = match_expected_in_top5(
            exact_no_badge,
            expected_filename="bench-0400081-alpha.pdf",
            query="bench-0400081-alpha.pdf",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertTrue(hit_exact_y10)
        self.assertEqual(top_exact_y10, ["bench-0400081-alpha.pdf"])

        # Truncated extension input-bar echo ("bench-0400891 -alpha.tl") must be stripped.
        trunc_echo_only = [
            {"text": "bench-0400891 -alpha.tl bench 一 0400891 -alpha 到", "bbox": [0.146, 0.058, 0.248, 0.019]},
            {"text": "OL0089N", "bbox": [0.053, 0.193, 0.083, 0.053]},
        ]
        hit_trunc, _ = match_expected_in_top5(
            trunc_echo_only,
            expected_filename="bench-0400891-alpha.txt",
            query="bench-0400891-alpha.txt",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertFalse(hit_trunc)

        trunc_with_real_row = trunc_echo_only[:1] + [
            {"text": "bench-0400891-alpha.txt", "bbox": [0.146, 0.140, 0.30, 0.019]},
        ]
        hit_trunc_real, _ = match_expected_in_top5(
            trunc_with_real_row,
            expected_filename="bench-0400891-alpha.txt",
            query="bench-0400891-alpha.txt",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertTrue(hit_trunc_real)

        # Pinyin result row at y=0.100 still matches cleanly when query is "cwbg 5019".
        pinyin_with_badge = [
            {"text": "+4", "bbox": [0.94, 0.002, 0.02, 0.02]},
            {"text": "Q cwbg 5019 Ctrl+Y Ctrl+K", "bbox": [0.105, 0.050, 0.74, 0.019]},
            {"text": "财 务 报 告 · 5019 ． t", "bbox": [0.153, 0.100, 0.20, 0.016]},
        ]
        hit_py, _ = match_expected_in_top5(
            pinyin_with_badge,
            expected_filename="财务报告-5019.txt",
            query="cwbg 5019",
            top_k=10,
            strip_input_echo=True,
        )
        self.assertTrue(hit_py)

    def test_uia_fallback_observation_preserves_honest_timestamp_and_source(self) -> None:
        events_doc = {
            "prefix": "",
            "events": [
                {
                    "trial_index": 1,
                    "round": 1,
                    "query_id": "cjk_01",
                    "category": "cjk_fullname",
                    "query": "财务报告-5019",
                    "expected_filename": "财务报告-5019.txt",
                    "capability_check": False,
                    "t0_hotkey_ms": 100.0,
                    "t1_wake_ms": 140.0,
                    "t2_last_key_ms": 200.0,
                    "t_dismiss_ms": 500.0,
                    "post_t2_observations": [
                        {
                            "t_ms": 200.0,
                            "source": "winrt_ocr",
                            "ocr_lines": [
                                {"text": "Q 财务报告-5019", "bbox": [0.10, 0.05, 0.40, 0.02]},
                                {"text": "贝 才 务 扌 告", "bbox": [0.15, 0.10, 0.30, 0.02]},
                            ],
                        },
                        {
                            "t_ms": 228.0,
                            "source": "uia",
                            "uia_lines": [
                                {"text": "财务报告-5019.txt", "bbox": [0.15, 0.10, 0.35, 0.02]},
                            ],
                        },
                    ],
                }
            ],
        }
        report = analyze_win_observations(events_doc=events_doc, tool_id="lumen-win")
        trial = report["trials"][0]
        self.assertTrue(trial["hit"])
        self.assertEqual(trial["search_ms"], 28.0)
        self.assertEqual(trial["match_source"], "uia")

    def test_win_svg_panel4_falls_back_to_install_size_mb(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            res_dir = root / "results"
            out_dir = root / "report"
            res_dir.mkdir()

            specs = [
                ("lumen-win", "Lumen Windows", "Lumen Win", 54.0, 67.0, 61.1, 14.2, 7, 0.0, 18.1, True, False),
                ("flow-launcher", "Flow Launcher (MIT)", "Flow Launcher", 54.5, 142.9, 148.6, 0.0, 1, 0.0, 362.45, False, False),
                ("powertoys-run", "PowerToys Run (MIT)", "PowerToys Run", 55.0, 0.0, 106.0, 10.3, 2, 0.16, 1061.83, False, False),
                ("everything", "Everything (NTFS Ref)", "Everything (Ref)", 63.4, 38.6, 329.0, 3.0, 2, 0.16, 3.3, False, True),
            ]
            for tid, dname, slabel, wp95, sp95, mmib, hmib, pcnt, cpu, install_mb, pinyin, ref_only in specs:
                doc = _make_win_synthetic_result(
                    tid, dname, slabel, wp95, sp95, mmib, hmib, pcnt, cpu, 0.0, pinyin, reference_only=ref_only
                )
                doc["memory_and_size"]["installer_size_mb"] = None
                doc["memory_and_size"]["install_size_mb"] = install_mb
                (res_dir / f"{tid}.json").write_text(json.dumps(doc, indent=2), encoding="utf-8")

            out = compare_win_results(res_dir, out_dir)
            for svg_key in ("dark_svg", "light_svg"):
                svg_text = Path(out[svg_key]).read_text(encoding="utf-8")
                self.assertNotIn("TBD MB", svg_text)
                self.assertIn("installer/dir MB", svg_text)
                for expected in ("18.1 MB", "362.4 MB", "1061.8 MB", "3.3 MB"):
                    self.assertIn(expected, svg_text)

            # When both installer_size_mb and install_size_mb are missing, Panel 4 still shows TBD MB.
            lumen_path = res_dir / "lumen-win.json"
            lumen_doc = json.loads(lumen_path.read_text(encoding="utf-8"))
            lumen_doc["memory_and_size"]["install_size_mb"] = None
            lumen_path.write_text(json.dumps(lumen_doc, indent=2), encoding="utf-8")
            out_missing = compare_win_results(res_dir, out_dir)
            dark_missing = Path(out_missing["dark_svg"]).read_text(encoding="utf-8")
            self.assertIn("TBD MB", dark_missing)


if __name__ == "__main__":
    unittest.main()
