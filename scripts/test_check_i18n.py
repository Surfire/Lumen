#!/usr/bin/env python3
"""Unit tests for scripts/check-i18n.py regression gates."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

SCRIPT_PATH = Path(__file__).resolve().parent / "check-i18n.py"
SPEC = importlib.util.spec_from_file_location("check_i18n", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
check_i18n = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check_i18n)


def make_fixture_repo(tmpdir: Path) -> Path:
    locales = tmpdir / "locales"
    locales.mkdir(parents=True)
    for loc in check_i18n.SUPPORTED_LOCALES:
        (locales / f"{loc}.json").write_text(
            json.dumps({"common.ok": f"OK-{loc}", "greeting": "Hi {name}"}, ensure_ascii=False),
            encoding="utf-8",
        )
    (tmpdir / "app").mkdir()
    (tmpdir / "windows" / "src").mkdir(parents=True)
    (tmpdir / "windows" / "ui").mkdir(parents=True)
    return tmpdir


class CheckI18nTest(unittest.TestCase):
    def test_repo_passes(self) -> None:
        errors: list[str] = []
        check_i18n.check_locale_catalogs(errors)
        self.assertEqual(errors, [])

    def test_rejects_unknown_key(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = make_fixture_repo(Path(td))
            (root / "app" / "Sample.swift").write_text(
                'let x = L10n.t("missing.key")\n', encoding="utf-8"
            )
            errors: list[str] = []
            check_i18n.check_locale_catalogs(errors, repo_root=root)
            self.assertTrue(any("missing.key" in e for e in errors), errors)

    def test_rejects_l10n_pick(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = make_fixture_repo(Path(td))
            (root / "app" / "Sample.swift").write_text(
                'let x = L10n.pick("确定", "OK")\n', encoding="utf-8"
            )
            errors: list[str] = []
            check_i18n.check_locale_catalogs(errors, repo_root=root)
            self.assertTrue(any("L10n.pick" in e for e in errors), errors)

    def test_rejects_swift_bilingual_t(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = make_fixture_repo(Path(td))
            (root / "app" / "Sample.swift").write_text(
                'let x = model.t("确定", "OK")\n', encoding="utf-8"
            )
            errors: list[str] = []
            check_i18n.check_locale_catalogs(errors, repo_root=root)
            self.assertTrue(any(".t(zh, en)" in e for e in errors), errors)

    def test_rejects_data_i18n_en(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = make_fixture_repo(Path(td))
            (root / "windows" / "ui" / "sample.html").write_text(
                '<span data-i18n-en="OK" data-i18n-zh="确定">OK</span>\n', encoding="utf-8"
            )
            errors: list[str] = []
            check_i18n.check_locale_catalogs(errors, repo_root=root)
            self.assertTrue(any("data-*-zh/en" in e for e in errors), errors)

    def test_rejects_js_bilingual_t(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = make_fixture_repo(Path(td))
            (root / "windows" / "ui" / "sample.js").write_text(
                'const s = t("确定", "OK");\n', encoding="utf-8"
            )
            errors: list[str] = []
            check_i18n.check_locale_catalogs(errors, repo_root=root)
            self.assertTrue(any("bilingual t(zh, en)" in e for e in errors), errors)

    def test_rejects_rust_i18n_pick(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = make_fixture_repo(Path(td))
            (root / "windows" / "src" / "sample.rs").write_text(
                'let s = crate::i18n::pick(locale, "确定", "OK");\n', encoding="utf-8"
            )
            errors: list[str] = []
            check_i18n.check_locale_catalogs(errors, repo_root=root)
            self.assertTrue(any("i18n::pick" in e for e in errors), errors)


if __name__ == "__main__":
    unittest.main()
