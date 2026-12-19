"""Tests for optical sync bar decoding, PPM frame analysis, and Swift helper build."""

from __future__ import annotations

import json
from pathlib import Path
import platform
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from launcher_bench.analyzer import analyze_recording, match_expected_in_top5  # noqa: E402
from launcher_bench.helper import ensure_helper_compiled, run_preflight_helper  # noqa: E402
from launcher_bench.sync_bar import decode_sync_bar_rgb, stamp_sync_bar_rgb  # noqa: E402


def _write_synthetic_ppm(
    path: Path,
    width: int,
    height: int,
    t_ms: int,
    roi_color: tuple[int, int, int],
    scale: int = 1,
) -> None:
    buf = bytearray([20, 20, 24] * (width * height))
    # Fill center launcher ROI region (x: 20%..80%, y: 14%..70%)
    x0, x1 = int(0.20 * width), int(0.80 * width)
    y0, y1 = int(0.14 * height), int(0.70 * height)
    r, g, b = roi_color
    row_patch = bytes([r, g, b]) * (x1 - x0)
    for y in range(y0, y1):
        start = (y * width + x0) * 3
        buf[start : start + len(row_patch)] = row_patch

    stamp_sync_bar_rgb(buf, width, height, t_ms=t_ms, scale=scale)
    header = f"P6\n{width} {height}\n255\n".encode("ascii")
    path.write_bytes(header + bytes(buf))


class AnalyzerTests(unittest.TestCase):
    def test_sync_bar_roundtrip_1x_and_2x_and_corruption(self) -> None:
        w, h = 800, 120
        for scale in (1, 2):
            for ts in (0, 17, 1234, 987654, 16777215):
                buf = bytearray(w * h * 3)
                stamp_sync_bar_rgb(buf, w, h, t_ms=ts, scale=scale)
                self.assertEqual(decode_sync_bar_rgb(bytes(buf), w, h), ts)

        # Flip one checksum bit in scale=1 cell 29 and verify rejection
        buf = bytearray(w * h * 3)
        stamp_sync_bar_rgb(buf, w, h, t_ms=4242, scale=1)
        cy = 8
        cx = 29 * 8 + 4
        for dx in (-1, 0, 1):
            idx = (cy * w + cx + dx) * 3
            buf[idx] = 255 - buf[idx]
            buf[idx + 1] = 255 - buf[idx + 1]
            buf[idx + 2] = 255 - buf[idx + 2]
        self.assertIsNone(decode_sync_bar_rgb(bytes(buf), w, h))

    def test_input_echo_filtered_from_top5(self) -> None:
        # Line 0 at top of ROI echoes typed query exactly; no results yet -> False
        lines_echo_only = [{"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.05, 0.5, 0.05]}]
        hit, _ = match_expected_in_top5(
            lines_echo_only,
            expected_filename="bench-0400001-alpha.pdf",
            query="bench-0400001-alpha.pdf",
            strip_input_echo=True,
        )
        self.assertFalse(hit)

        # Now Top-1 result row renders below the input bar -> True
        lines_with_result = [
            {"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.05, 0.5, 0.05]},
            {"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.28, 0.5, 0.05]},
        ]
        hit2, top5 = match_expected_in_top5(
            lines_with_result,
            expected_filename="bench-0400001-alpha.pdf",
            query="bench-0400001-alpha.pdf",
            strip_input_echo=True,
        )
        self.assertTrue(hit2)
        self.assertEqual(top5, ["bench-0400001-alpha.pdf"])

        # Result ranked #6 (index 5 after echo strip) is NOT a Top-5 hit
        lines_rank6 = [
            {"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.05, 0.5, 0.05]},
            *[{"text": f"other-{i}.txt", "confidence": 0.99, "bbox": [0.1, 0.25 + i * 0.06, 0.3, 0.04]} for i in range(5)],
            {"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.65, 0.5, 0.05]},
        ]
        hit_rank6, _ = match_expected_in_top5(
            lines_rank6,
            expected_filename="bench-0400001-alpha.pdf",
            query="bench-0400001-alpha.pdf",
            strip_input_echo=True,
        )
        self.assertFalse(hit_rank6)

    def test_analyze_synthetic_ppm_frames_and_capability_gap(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            frames_dir = root / "frames"
            frames_dir.mkdir()
            w, h = 640, 360

            # Synthetic frames encoding 3 trials via optical sync bars + distinct ROI colors
            # Color encodes OCR state:
            #   (20, 20, 24)  -> desktop (blank)
            #   (60, 60, 70)  -> launcher open + input echo
            #   (90, 140, 90) -> exact_ascii Top-1 rendered
            #   (95, 140, 190)-> cjk_fullname Top-1 rendered
            #   (180, 90, 90) -> pinyin_initials "No results" (capability gap)
            frame_specs = [
                # Trial 1 (t0=100, t2=200, td=500): wake at 135 (35ms), hit at 255 (55ms)
                (0, 90, (20, 20, 24)),
                (1, 135, (60, 60, 70)),
                (2, 205, (60, 60, 70)),
                (3, 255, (90, 140, 90)),
                # Trial 2 (t0=700, t2=800, td=1100): wake at 745 (45ms), hit at 870 (70ms)
                (4, 690, (20, 20, 24)),
                (5, 745, (60, 60, 70)),
                (6, 805, (60, 60, 70)),
                (7, 870, (95, 140, 190)),
                # Trial 3 (t0=1300, t2=1400, td=1700): wake at 1340 (40ms), pinyin -> 0 hits
                (8, 1290, (20, 20, 24)),
                (9, 1340, (60, 60, 70)),
                (10, 1405, (60, 60, 70)),
                (11, 1480, (180, 90, 90)),
            ]
            for idx, t_ms, color in frame_specs:
                _write_synthetic_ppm(frames_dir / f"frame_{idx:04d}.ppm", w, h, t_ms=t_ms, roi_color=color)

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
                    },
                    {
                        "trial_index": 2,
                        "round": 1,
                        "query_id": "cjk_01",
                        "category": "cjk_fullname",
                        "query": "年度财务合规报告-3001",
                        "expected_filename": "年度财务合规报告-3001.txt",
                        "capability_check": False,
                        "t0_hotkey_ms": 700,
                        "t2_last_key_ms": 800,
                        "t_dismiss_ms": 1100,
                    },
                    {
                        "trial_index": 3,
                        "round": 1,
                        "query_id": "pinyin_01",
                        "category": "pinyin_initials",
                        "query": "cwbg 5001",
                        "expected_filename": "财务报告-5001.txt",
                        "capability_check": True,
                        "t0_hotkey_ms": 1300,
                        "t2_last_key_ms": 1400,
                        "t_dismiss_ms": 1700,
                    },
                ],
            }
            events_path = root / "events.json"
            events_path.write_text(json.dumps(events_doc), encoding="utf-8")

            def fake_ocr(roi_arr, _roi_norm):
                pixel = tuple(int(v) for v in roi_arr[roi_arr.shape[0] // 2, roi_arr.shape[1] // 2])
                if pixel == (90, 140, 90):
                    return [
                        {"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.05, 0.5, 0.05]},
                        {"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.30, 0.5, 0.05]},
                    ]
                if pixel == (95, 140, 190):
                    return [
                        {"text": "年度财务合规报告-3001", "confidence": 0.99, "bbox": [0.1, 0.05, 0.5, 0.05]},
                        {"text": "年度财务合规报告-3001.txt", "confidence": 0.99, "bbox": [0.1, 0.30, 0.5, 0.05]},
                    ]
                if pixel == (180, 90, 90):
                    return [
                        {"text": "cwbg 5001", "confidence": 0.99, "bbox": [0.1, 0.05, 0.5, 0.05]},
                        {"text": "No files found", "confidence": 0.99, "bbox": [0.1, 0.30, 0.4, 0.05]},
                    ]
                return [{"text": "bench-0400001-alpha.pdf", "confidence": 0.99, "bbox": [0.1, 0.05, 0.5, 0.05]}]

            report = analyze_recording(
                events_path=events_path,
                tool_id="spotlight",
                frames_dir=frames_dir,
                ocr_fn=fake_ocr,
            )

            self.assertEqual(report["sync_bar_decoded_frames"], 12)
            overall = report["overall_excluding_capability_checks"]
            self.assertEqual(overall["samples"], 2)
            self.assertEqual(overall["hits"], 2)
            self.assertEqual(overall["top5_hit_rate"], 1.0)
            self.assertEqual(overall["wake_latency_ms"]["p50_ms"], 40.0)
            self.assertEqual(overall["search_to_screen_ms"]["p50_ms"], 62.5)
            self.assertEqual(overall["search_to_screen_ms"]["p95_ms"], 70.0)

            pinyin_cat = report["categories"]["pinyin_initials"]
            self.assertEqual(pinyin_cat["status"], "capability_gap")
            self.assertEqual(pinyin_cat["hits"], 0)
            self.assertIsNone(pinyin_cat["search_to_screen_ms"]["p95_ms"])

    @unittest.skipUnless(platform.system() == "Darwin", "Swift helper builds only on macOS")
    def test_swift_helper_compiles_and_preflight_runs(self) -> None:
        binary = ensure_helper_compiled()
        self.assertTrue(binary.is_file())
        info = run_preflight_helper()
        self.assertIn("screen_recording_granted", info)
        self.assertIn("accessibility_granted", info)
        self.assertGreater(info["display_width"], 0)
        self.assertGreater(info["display_height"], 0)

    def test_spotlight_readiness_apfs_ssv_unknown_state_fallback(self) -> None:
        from types import SimpleNamespace
        from unittest import mock
        from launcher_bench.runner import _check_spotlight_readiness

        calls: list[list[str]] = []

        def fake_run(cmd, **_kwargs):
            calls.append(list(cmd))
            if cmd[0] == "mdutil" and "LauncherBenchCorpus" in cmd[2]:
                return SimpleNamespace(
                    stdout="/System/Volumes/Data/Users/alice/LauncherBenchCorpus:\n\tError: unknown indexing state.\n",
                    stderr="",
                    returncode=0,
                )
            if cmd[0] == "mdutil" and cmd[2] == "/System/Volumes/Data":
                return SimpleNamespace(
                    stdout="/System/Volumes/Data:\n\tIndexing enabled.\n",
                    stderr="",
                    returncode=0,
                )
            if cmd[0] == "mdfind":
                return SimpleNamespace(stdout="/Users/alice/LauncherBenchCorpus/shard-000/probe.txt\n", stderr="", returncode=0)
            return SimpleNamespace(stdout="", stderr="", returncode=1)

        with mock.patch("launcher_bench.runner.platform.system", return_value="Darwin"), mock.patch(
            "launcher_bench.runner.subprocess.run", side_effect=fake_run
        ), mock.patch("launcher_bench.runner.Path.exists", return_value=True):
            info = _check_spotlight_readiness(Path("/Users/alice/LauncherBenchCorpus"), probe_filename="probe.txt")
        self.assertTrue(info["indexing_enabled"])
        self.assertTrue(info["probe_indexed"])
        self.assertTrue(any(c == ["mdutil", "-s", "/System/Volumes/Data"] for c in calls))


if __name__ == "__main__":
    unittest.main()
