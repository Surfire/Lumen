"""Tests for SF_DATALESS audit, ls -lO parsing, footprint parsing, sanitization, and SHA256SUMS."""

from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from launcher_bench.evidence import sanitize_obj, verify_sha256sums, write_sha256sums  # noqa: E402
from launcher_bench.icloud import evaluate_hydration_audit, parse_ls_lO_output  # noqa: E402
from launcher_bench.metrics import (  # noqa: E402
    match_processes_from_rows,
    parse_footprint_by_pid,
    parse_footprint_output,
    parse_ps_output,
    summarize_process_group_memory,
)
from launcher_bench.profiles import get_tool_profile  # noqa: E402


class ICloudAndEvidenceTests(unittest.TestCase):
    def test_parse_ls_lO_output(self) -> None:
        sample = "\n".join(
            [
                "total 16",
                "-rw-r--r--@ 1 alice  staff  dataless 1048576 Dec 16 10:00 Cloud Report.pdf",
                "-rw-r--r--  1 alice  staff  compressed,dataless 524288 Dec 16 10:01 notes.md",
                "-rw-r--r--  1 alice  staff  - 2048 Dec 16 10:02 local.txt",
            ]
        )
        parsed = parse_ls_lO_output(sample)
        self.assertTrue(parsed["Cloud Report.pdf"]["dataless"])
        self.assertEqual(parsed["Cloud Report.pdf"]["size"], 1048576)
        self.assertTrue(parsed["notes.md"]["dataless"])
        self.assertFalse(parsed["local.txt"]["dataless"])

    def test_hydration_audit_pass_fail_and_not_tested(self) -> None:
        empty = evaluate_hydration_audit([], [])
        self.assertEqual(empty["status"], "not_tested")

        before = [
            {"relpath": "a.pdf", "dataless": True, "st_blocks": 0},
            {"relpath": "b.pdf", "dataless": True, "st_blocks": 0},
        ]
        after_ok = [
            {"relpath": "a.pdf", "dataless": True, "st_blocks": 0},
            {"relpath": "b.pdf", "dataless": True, "st_blocks": 0},
        ]
        res_ok = evaluate_hydration_audit(before, after_ok)
        self.assertEqual(res_ok["status"], "PASS")

        after_hydrated = [
            {"relpath": "a.pdf", "dataless": True, "st_blocks": 0},
            {"relpath": "b.pdf", "dataless": False, "st_blocks": 2048},
        ]
        res_fail = evaluate_hydration_audit(before, after_hydrated)
        self.assertEqual(res_fail["status"], "FAIL")
        self.assertEqual(res_fail["verdict"], "FAIL (Hydrated)")
        self.assertEqual(len(res_fail["hydrated_files"]), 1)
        self.assertEqual(res_fail["hydrated_files"][0]["relpath"], "b.pdf")

    def test_sanitize_and_sha256sums_and_tamper_detection(self) -> None:
        dirty = {
            "path": "/Users/chenmin/Library/Application Support/Lumen",
            "shared": "/Users/Shared/corpus",
            "nested": ["/home/alice/bench"],
            "win_path": r"C:\Users\Alice\AppData\Local\Programs\Lumen\lumen-win.exe",
            "win_public": r"C:\Users\Public\Documents\corpus",
            "win_slash": "D:/Users/bob/Downloads/Flow-Launcher.exe",
        }
        clean = sanitize_obj(dirty, username="chenmin")
        self.assertEqual(clean["path"], "/Users/<redacted>/Library/Application Support/Lumen")
        self.assertEqual(clean["shared"], "/Users/Shared/corpus")
        self.assertEqual(clean["nested"][0], "/home/<redacted>/bench")
        self.assertEqual(clean["win_path"], r"C:\Users\<redacted>\AppData\Local\Programs\Lumen\lumen-win.exe")
        self.assertEqual(clean["win_public"], r"C:\Users\Public\Documents\corpus")
        self.assertEqual(clean["win_slash"], "D:/Users/<redacted>/Downloads/Flow-Launcher.exe")

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            f1 = root / "results" / "lumen.json"
            f1.parent.mkdir(parents=True)
            f1.write_text('{"ok": true}\n', encoding="utf-8")
            sums_file = root / "SHA256SUMS.txt"

            write_sha256sums(root, [f1], sums_file)
            ok, errs = verify_sha256sums(root, sums_file)
            self.assertTrue(ok, errs)

            f1.write_text('{"ok": false}\n', encoding="utf-8")
            ok_after, errs_after = verify_sha256sums(root, sums_file)
            self.assertFalse(ok_after)
            self.assertTrue(any("Digest mismatch" in e for e in errs_after))

    def test_footprint_and_ps_parsers(self) -> None:
        fp_sample = """
        Lumen [1234] (64-bit)
        phys_footprint: 68.5 MB
        lumen [1235] (64-bit)
        Physical footprint: 1024 KB
        """
        self.assertEqual(parse_footprint_output(fp_sample), 69.5)

        ps_sample = """
        1234 1 51200 0.2 /Applications/Alfred 5.app/Contents/MacOS/Alfred
        1235 1234 10240 0.0 /Applications/Alfred 5.app/Contents/Helpers/Helper
        """
        rows = parse_ps_output(ps_sample)
        self.assertEqual(len(rows), 2)
        self.assertEqual(rows[0]["basename"], "Alfred")
        self.assertEqual(rows[0]["rss_kib"], 51200)

        # Multi-PID footprint output with kernel-deduplicated Summary Footprint
        multi_fp = """
======================================================================
Ueli [2001]: 64-bit    Footprint: 110 MB (16384 bytes per page)
======================================================================
Auxiliary data:
    phys_footprint: 110 MB
    phys_footprint_peak: 120 MB
======================================================================
Ueli Helper (Renderer) [2002]: 64-bit    Footprint: 140 MB (16384 bytes per page)
======================================================================
Auxiliary data:
    phys_footprint: 140 MB
======================================================================
Summary Footprint: 230 MB
======================================================================
"""
        # Uses deduplicated Summary Footprint (230 MiB) rather than naive sum (250 MiB).
        self.assertEqual(parse_footprint_output(multi_fp), 230.0)
        self.assertEqual(parse_footprint_by_pid(multi_fp), {2001: 110.0, 2002: 140.0})

    def test_ueli_electron_multiprocess_aggregation(self) -> None:
        ueli = get_tool_profile("ueli")
        self.assertEqual(ueli.license, "MIT")
        self.assertTrue(ueli.uses_spotlight_mds)
        self.assertEqual(ueli.default_hotkey, "option+space")

        ps_rows = parse_ps_output(
            "\n".join(
                [
                    "2001 1 92160 0.2 /Applications/Ueli.app/Contents/MacOS/Ueli",
                    "2002 2001 112640 0.3 /Applications/Ueli.app/Contents/Frameworks/Ueli Helper (Renderer).app/Contents/MacOS/Ueli Helper (Renderer)",
                    "2003 2001 40960 0.1 /Applications/Ueli.app/Contents/Frameworks/Ueli Helper (GPU).app/Contents/MacOS/Ueli Helper (GPU)",
                    "2004 2001 30720 0.0 /Applications/Ueli.app/Contents/Frameworks/Ueli Helper (Plugin).app/Contents/MacOS/Ueli Helper (Plugin)",
                    "2005 1 6144 0.0 /Applications/Ueli.app/Contents/Frameworks/Electron Framework.framework/Helpers/chrome_crashpad_handler",
                    "2099 1 81920 1.2 /Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
                    "3001 1 65536 0.4 /System/Library/Frameworks/CoreServices.framework/Frameworks/Metadata.framework/Versions/A/Support/mds_stores",
                ]
            )
        )
        matched = match_processes_from_rows(
            ps_rows,
            process_names=ueli.process_names,
            helper_process_prefixes=ueli.helper_process_prefixes,
        )
        pids = [p["pid"] for p in matched]
        self.assertEqual(pids, [2001, 2002, 2003, 2004, 2005])
        self.assertNotIn(2099, pids)

        mds_matched = match_processes_from_rows(ps_rows, process_names=("mds", "mds_stores"))
        summary = summarize_process_group_memory(
            app_procs=matched,
            mds_procs=mds_matched,
            app_mib=245.0,
            app_method="footprint",
            mds_mib=412.0,
            mds_method="footprint",
            per_pid_footprint_mib={2001: 80.0, 2002: 105.0},
        )
        self.assertEqual(summary["app_process_count"], 5)
        self.assertEqual(summary["app_main_process_count"], 1)
        self.assertEqual(summary["app_helper_process_count"], 4)
        self.assertEqual(summary["app_main_rss_mib"], 90.0)
        self.assertEqual(summary["app_helper_rss_mib"], 186.0)
        self.assertEqual(summary["app_rss_mib"], 276.0)
        self.assertEqual(summary["shared_spotlight_mds_mib"], 412.0)
        by_pid = {item["pid"]: item for item in summary["app_processes"]}
        self.assertEqual(by_pid[2001]["role"], "main")
        self.assertEqual(by_pid[2002]["role"], "helper")
        self.assertEqual(by_pid[2005]["role"], "helper")


if __name__ == "__main__":
    unittest.main()
