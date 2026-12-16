"""Tests for SF_DATALESS audit, ls -lO parsing, footprint parsing, sanitization, and SHA256SUMS."""

from __future__ import annotations

from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from launcher_bench.evidence import sanitize_obj, verify_sha256sums, write_sha256sums  # noqa: E402
from launcher_bench.icloud import evaluate_hydration_audit, parse_ls_lO_output  # noqa: E402
from launcher_bench.metrics import parse_footprint_output, parse_ps_output  # noqa: E402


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
        }
        clean = sanitize_obj(dirty, username="chenmin")
        self.assertEqual(clean["path"], "/Users/<redacted>/Library/Application Support/Lumen")
        self.assertEqual(clean["shared"], "/Users/Shared/corpus")
        self.assertEqual(clean["nested"][0], "/home/<redacted>/bench")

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


if __name__ == "__main__":
    unittest.main()
