"""Tests for Markdown comparison and Surfire Shared Spec v1 SVG rendering."""

from __future__ import annotations

import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from launcher_bench.compare import compare_results  # noqa: E402


def _make_synthetic_result(
    tool_id: str,
    display_name: str,
    short_label: str,
    wake_p95: float,
    search_p95: float,
    tts_p95_s: float,
    app_mib: float,
    shared_mds_mib: float | None,
    idle_cpu: float,
    icloud_status: str,
    pinyin_hit: bool,
    dmg_mb: float | None,
    process_count: int = 1,
) -> dict:
    return {
        "schema_version": 1,
        "platform": "macos",
        "status": "measured",
        "synthetic_fixture": True,
        "tool": tool_id,
        "display_name": display_name,
        "short_label": short_label,
        "tool_metadata": {"version": "0.0.0-fixture"},
        "corpus": {"entries": 500000, "seed": 42},
        "latency": {
            "overall_excluding_capability_checks": {
                "samples": 90,
                "hits": 90,
                "misses": 0,
                "top5_hit_rate": 1.0,
                "wake_latency_ms": {"p50_ms": wake_p95 * 0.7, "p95_ms": wake_p95, "p99_ms": wake_p95 * 1.15},
                "search_to_screen_ms": {"p50_ms": search_p95 * 0.75, "p95_ms": search_p95, "p99_ms": search_p95 * 1.2},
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
        "time_to_searchable": {
            "samples": 20,
            "p50_s": round(tts_p95_s * 0.6, 2),
            "p95_s": tts_p95_s,
            "timeout_pct": 0.0,
        },
        "memory_and_size": {
            "app_footprint_mib": app_mib,
            "app_process_count": process_count,
            "shared_spotlight_mds_mib": shared_mds_mib,
            "dmg_size_mb": dmg_mb,
            "app_size_mb": round(dmg_mb * 2.1, 1) if dmg_mb else None,
        },
        "idle_cpu": {"mean_cpu_pct": idle_cpu},
        "icloud_zero_pull": {
            "status": icloud_status,
            "verdict": (
                "PASS"
                if icloud_status == "PASS"
                else ("FAIL (Hydrated)" if icloud_status == "FAIL" else "NOT TESTED")
            ),
        },
    }


class CompareAndSvgTests(unittest.TestCase):
    def test_compare_and_svg_rendering_synthetic_fixture(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            res_dir = root / "results"
            out_dir = root / "report"
            res_dir.mkdir()

            fixtures = {
                "lumen.json": _make_synthetic_result(
                    "lumen", "Lumen", "Lumen", 38.4, 46.2, 0.85, 72.4, None, 0.02, "PASS", True, 26.3
                ),
                "spotlight.json": _make_synthetic_result(
                    "spotlight", "macOS Spotlight", "Spotlight", 94.0, 185.0, 6.40, 96.5, 412.0, 0.35, "PASS", False, None
                ),
                "raycast-root.json": _make_synthetic_result(
                    "raycast-root", "Raycast (Root Search)", "Raycast Root", 58.2, 240.5, 7.20, 248.0, 412.0, 0.48, "not_tested", False, 84.1
                ),
                "raycast-files.json": _make_synthetic_result(
                    "raycast-files", "Raycast (Search Files)", "Raycast Files", 60.1, 198.4, 6.90, 252.0, 412.0, 0.50, "not_tested", False, 84.1
                ),
                "alfred.json": _make_synthetic_result(
                    "alfred", "Alfred 5", "Alfred 5", 52.0, 172.0, 6.10, 64.2, 412.0, 0.14, "FAIL", False, 19.5
                ),
                "ueli.json": _make_synthetic_result(
                    "ueli",
                    "Ueli 9 (Electron)",
                    "Ueli 9",
                    78.5,
                    214.3,
                    6.80,
                    318.4,
                    412.0,
                    0.62,
                    "not_tested",
                    False,
                    112.0,
                    process_count=5,
                ),
            }
            for fname, payload in fixtures.items():
                (res_dir / fname).write_text(json.dumps(payload, indent=2), encoding="utf-8")

            out = compare_results(res_dir, out_dir)
            self.assertTrue(out["synthetic_fixture"])
            self.assertEqual(out["tools_count"], 6)

            md_text = Path(out["comparison_md"]).read_text(encoding="utf-8")
            self.assertIn("SYNTHETIC FIXTURE ONLY", md_text)
            self.assertIn("Capability Gap", md_text)
            self.assertIn("mds` + `mds_stores`", md_text)
            self.assertIn("Raycast (Search Files)", md_text)
            self.assertIn("Ueli 9 (Electron)", md_text)
            self.assertIn("318.4 MiB (5p)", md_text)

            dark_svg = Path(out["dark_svg"]).read_text(encoding="utf-8")
            light_svg = Path(out["light_svg"]).read_text(encoding="utf-8")
            self.assertNotIn("&amp;amp;", dark_svg)
            self.assertNotIn("&amp;amp;", light_svg)
            self.assertIn("Raycast (Search Files)", dark_svg)
            self.assertIn("Ueli 9 (Electron)", dark_svg)
            self.assertIn("318.4 MiB (5p)", dark_svg)

            # Verify Surfire Shared Spec v1 palette tokens
            for color in ("#0D1117", "#30363D", "#38BDF8", "#22C55E"):
                self.assertIn(color, dark_svg)
            for color in ("#FFFFFF", "#D0D7DE", "#0284C7", "#16A34A"):
                self.assertIn(color, light_svg)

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

    def test_macos_compare_rejects_windows_json(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            res_dir = root / "results"
            out_dir = root / "report"
            res_dir.mkdir()
            (res_dir / "lumen-win.json").write_text(
                json.dumps({"platform": "windows", "tool": "lumen-win", "status": "measured"}),
                encoding="utf-8",
            )
            with self.assertRaisesRegex(ValueError, "Windows result"):
                compare_results(res_dir, out_dir)


if __name__ == "__main__":
    unittest.main()
