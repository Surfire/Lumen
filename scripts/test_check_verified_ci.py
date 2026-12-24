#!/usr/bin/env python3
"""Unit tests for scripts/check-verified-ci.py scope classification and dotfile handling."""

from __future__ import annotations

import importlib.util
import pathlib
import subprocess
import sys
import unittest

try:
    import yaml
except ModuleNotFoundError:
    yaml = None

SCRIPT_PATH = pathlib.Path(__file__).resolve().parent / "check-verified-ci.py"
SPEC = importlib.util.spec_from_file_location("check_verified_ci", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
MOD = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = MOD
SPEC.loader.exec_module(MOD)


def expected_flags(**overrides: str) -> dict[str, str]:
    base = {
        "run_linux_core": "false",
        "run_macos_rust": "false",
        "run_macos_app": "false",
        "run_macos_intel": "false",
        "run_macos_packaging": "false",
        "run_macos_universal": "false",
        "run_win_root": "false",
        "run_win_app": "false",
    }
    base.update(overrides)
    return base


class CheckVerifiedCITests(unittest.TestCase):
    def test_normalize_repo_path_preserves_leading_dot(self) -> None:
        self.assertEqual(MOD.normalize_repo_path(".github/workflows/pages.yml"), ".github/workflows/pages.yml")
        self.assertEqual(MOD.normalize_repo_path("./.github/workflows/pages.yml"), ".github/workflows/pages.yml")
        self.assertEqual(MOD.normalize_repo_path("././.gitignore"), ".gitignore")
        self.assertEqual(MOD.normalize_repo_path("windows\\ui\\app.js"), "windows/ui/app.js")
        self.assertEqual(MOD.normalize_repo_path("/app/LumenApp.swift"), "app/LumenApp.swift")

    def test_non_code_dotfiles_and_docs_skip_heavy_jobs(self) -> None:
        cases = [
            [".github/workflows/pages.yml"],
            [".github/workflows/release.yml"],
            [".gitignore", ".gitattributes", "LICENSE"],
            ["README.md", "docs/i18n/README.ja.md", "site/index.html", "benchmarks/launcher-bench/run.py"],
            ["./.github/workflows/pages.yml", "site/styles.css", "wiki/Home.md"],
        ]
        for paths in cases:
            with self.subTest(paths=paths):
                self.assertEqual(MOD.classify_files(paths), expected_flags())

    def test_shared_core_paths_skip_intel_and_packaging_on_routine_prs(self) -> None:
        for path in ("crates/lumen-domain/src/lib.rs", "src/main.rs", "Cargo.lock", "tests/cli.rs"):
            with self.subTest(path=path):
                self.assertEqual(
                    MOD.classify_files([path]),
                    expected_flags(
                        run_linux_core="true",
                        run_macos_rust="true",
                        run_macos_app="true",
                        run_win_root="true",
                        run_win_app="true",
                    ),
                )

    def test_macos_swift_only(self) -> None:
        self.assertEqual(
            MOD.classify_files(["app/LumenApp.swift"]),
            expected_flags(run_macos_app="true"),
        )

    def test_windows_only(self) -> None:
        for path in ("windows/src/main.rs", "windows/ui/app.js"):
            with self.subTest(path=path):
                self.assertEqual(
                    MOD.classify_files([path]),
                    expected_flags(run_win_app="true"),
                )

    def test_build_script_with_shared_core_has_no_early_break_bug(self) -> None:
        self.assertEqual(
            MOD.classify_files(["Cargo.toml", "scripts/build-app.sh"]),
            expected_flags(
                run_linux_core="true",
                run_macos_rust="true",
                run_macos_app="true",
                run_macos_intel="true",
                run_macos_packaging="true",
                run_macos_universal="true",
                run_win_root="true",
                run_win_app="true",
            ),
        )

    def test_packaging_only_triggers_universal_and_packaging_without_intel(self) -> None:
        self.assertEqual(
            MOD.classify_files(["scripts/package-release.sh"]),
            expected_flags(
                run_macos_app="true",
                run_macos_packaging="true",
                run_macos_universal="true",
            ),
        )

    def test_force_intel_enables_macos_app_intel_packaging_universal(self) -> None:
        for paths in (["app/LumenApp.swift"], ["README.md"]):
            with self.subTest(paths=paths):
                self.assertEqual(
                    MOD.classify_files(paths, force_intel=True),
                    expected_flags(
                        run_macos_app="true",
                        run_macos_intel="true",
                        run_macos_packaging="true",
                        run_macos_universal="true",
                    ),
                )

    def test_empty_paths_fail_safe_to_all_true(self) -> None:
        self.assertEqual(
            MOD.classify_files([]),
            {
                "run_linux_core": "true",
                "run_macos_rust": "true",
                "run_macos_app": "true",
                "run_macos_intel": "true",
                "run_macos_packaging": "true",
                "run_macos_universal": "true",
                "run_win_root": "true",
                "run_win_app": "true",
            },
        )

    @unittest.skipIf(yaml is None, "PyYAML not installed")
    def test_linux_result_reaches_ci_gate(self) -> None:
        workflow = SCRIPT_PATH.parents[1] / ".github/workflows/ci.yml"
        jobs = yaml.safe_load(workflow.read_text(encoding="utf-8"))["jobs"]
        gate = jobs["ci-gate"]
        self.assertIn("verify-linux", gate["needs"])
        evaluate = gate["steps"][0]
        env = {key: "success" for key in evaluate["env"]}
        self.assertEqual(evaluate["env"]["VERIFY_LINUX_RESULT"], "${{ needs.verify-linux.result }}")
        for result in ("success", "skipped", "failure", "cancelled"):
            with self.subTest(result=result):
                env["VERIFY_LINUX_RESULT"] = result
                proc = subprocess.run(["bash", "-eu", "-c", evaluate["run"]], env=env, capture_output=True)
                self.assertEqual(proc.returncode, 0 if result in ("success", "skipped") else 1)

    def test_ci_workflow_triggers_shared_core_verification(self) -> None:
        self.assertEqual(
            MOD.classify_files([".github/workflows/ci.yml"]),
            expected_flags(
                run_linux_core="true",
                run_macos_rust="true",
                run_macos_app="true",
                run_win_root="true",
                run_win_app="true",
            ),
        )


if __name__ == "__main__":
    unittest.main()
