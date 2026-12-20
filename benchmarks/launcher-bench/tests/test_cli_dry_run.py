"""End-to-end CLI dry-run smoke test."""

from __future__ import annotations

import getpass
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from launcher_bench.evidence import verify_sha256sums  # noqa: E402

CLI_BIN = Path(__file__).resolve().parent.parent / "launcher-bench"


class CliDryRunTests(unittest.TestCase):
    def test_cli_prepare_and_dry_run_lumen(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            corpus = root / "corpus"
            out_dir = root / "out"

            prep = subprocess.run(
                [str(CLI_BIN), "prepare", "--entries", "400", "--corpus", str(corpus), "--seed", "42"],
                capture_output=True,
                text=True,
                check=True,
                timeout=30,
            )
            prep_json = json.loads(prep.stdout)
            self.assertEqual(prep_json["entries"], 400)
            self.assertEqual(prep_json["queries_count"], 40)

            dry = subprocess.run(
                [str(CLI_BIN), "run", "--tool", "lumen", "--corpus", str(corpus), "--out-dir", str(out_dir), "--dry-run"],
                capture_output=True,
                text=True,
                check=True,
                timeout=60,
            )
            dry_json = json.loads(dry.stdout)
            self.assertEqual(dry_json["status"], "dry_run")
            self.assertIsNone(dry_json["metrics"])
            self.assertFalse((out_dir / "results" / "lumen.json").exists())
            self.assertTrue((out_dir / "dry_run_lumen.json").is_file())
            self.assertTrue((out_dir / "environment.json").is_file())

            env_text = (out_dir / "environment.json").read_text(encoding="utf-8")
            active_user = getpass.getuser()
            if active_user and active_user not in {"root", "Shared"}:
                self.assertNotIn(f"/Users/{active_user}", env_text)

            ok, errs = verify_sha256sums(out_dir, out_dir / "SHA256SUMS.txt")
            self.assertTrue(ok, errs)

            pre = subprocess.run(
                [str(CLI_BIN), "preflight", "--tool", "ueli", "--corpus", str(corpus)],
                capture_output=True,
                text=True,
                check=True,
                timeout=30,
            )
            pre_json = json.loads(pre.stdout)
            self.assertEqual(pre_json["tool"], "ueli")
            self.assertIn("running_processes", pre_json)

            dry_ueli = subprocess.run(
                [str(CLI_BIN), "run", "--tool", "ueli", "--corpus", str(corpus), "--out-dir", str(out_dir), "--dry-run"],
                capture_output=True,
                text=True,
                check=True,
                timeout=60,
            )
            dry_ueli_json = json.loads(dry_ueli.stdout)
            self.assertEqual(dry_ueli_json["platform"], "macos")
            self.assertEqual(dry_ueli_json["tool"], "ueli")
            self.assertEqual(dry_ueli_json["hotkey"], "option+space")
            self.assertIsNone(dry_ueli_json["metrics"])
            self.assertTrue((out_dir / "dry_run_ueli.json").is_file())


if __name__ == "__main__":
    unittest.main()
