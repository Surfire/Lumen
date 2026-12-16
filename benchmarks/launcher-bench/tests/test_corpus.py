"""Tests for deterministic APFS corpus and blind query manifest generation."""

from __future__ import annotations

import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from launcher_bench.corpus import prepare_corpus  # noqa: E402


class CorpusTests(unittest.TestCase):
    def test_deterministic_prepare_2000_files(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            c1 = root / "corpus_a"
            c2 = root / "corpus_b"

            res1 = prepare_corpus(c1, entries=2000, seed=42)
            res2 = prepare_corpus(c2, entries=2000, seed=42)

            self.assertEqual(res1["status"], "created")
            self.assertEqual(res2["status"], "created")
            self.assertEqual(res1["corpus_paths_sha256"], res2["corpus_paths_sha256"])

            files_a = sorted(p.relative_to(c1).as_posix() for p in c1.rglob("*") if p.is_file() and p.parent.name.startswith("shard-"))
            files_b = sorted(p.relative_to(c2).as_posix() for p in c2.rglob("*") if p.is_file() and p.parent.name.startswith("shard-"))
            self.assertEqual(len(files_a), 2000)
            self.assertEqual(files_a, files_b)

            manifest_text = (c1 / "corpus_manifest.json").read_text(encoding="utf-8")
            queries_text = (c1 / "queries.json").read_text(encoding="utf-8")
            self.assertNotIn("/Users/", manifest_text)
            self.assertNotIn("/Users/", queries_text)

            queries_doc = json.loads(queries_text)
            queries = queries_doc["queries"]
            self.assertEqual(len(queries), 40)
            self.assertEqual(len(queries_doc["schedule"]), 120)

            by_cat: dict[str, list[dict]] = {}
            for q in queries:
                by_cat.setdefault(q["category"], []).append(q)
                self.assertTrue((c1 / q["expected_relpath"]).is_file())

            self.assertEqual(set(by_cat.keys()), {"exact_ascii", "multiword_camelcase", "cjk_fullname", "pinyin_initials"})
            for cat, items in by_cat.items():
                self.assertEqual(len(items), 10)
                if cat == "pinyin_initials":
                    self.assertTrue(all(item["capability_check"] is True for item in items))
                else:
                    self.assertTrue(all(item["capability_check"] is False for item in items))

            # Idempotent reuse
            res_reuse = prepare_corpus(c1, entries=2000, seed=42)
            self.assertEqual(res_reuse["status"], "reused")

            # Parameter mismatch without --force raises ValueError
            with self.assertRaises(ValueError):
                prepare_corpus(c1, entries=2000, seed=99)


if __name__ == "__main__":
    unittest.main()
