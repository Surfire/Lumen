#!/usr/bin/env python3
"""Unit tests for scripts/check-verified-ci.py scope classification and dotfile handling."""

from __future__ import annotations

import argparse
import importlib.util
import io
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest
import urllib.error
from contextlib import redirect_stderr, redirect_stdout
from unittest import mock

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


HEAD_SHA = "a" * 40
TREE_SHA = "1" * 40
STALE_TREE_SHA = "2" * 40


def make_status(
    *,
    context: str = "lumen/local-macos-verified",
    state: str = "success",
    login: str = "Surfire",
    creator_type: str = "User",
    description: str = f"tree={TREE_SHA} arch=arm64 macOS=26.1 42s",
) -> dict[str, object]:
    return {
        "context": context,
        "state": state,
        "creator": {"login": login, "type": creator_type},
        "description": description,
    }


class LocalMacOSAttestationTests(unittest.TestCase):
    def test_valid_owner_and_matching_tree_accepted(self) -> None:
        statuses = [
            make_status(context="unrelated/check", state="failure", login="other"),
            make_status(login="surfire"),
        ]
        with mock.patch.object(MOD, "gh_api_json", return_value=statuses) as api_mock:
            ok, reason = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
        self.assertTrue(ok, reason)
        api_mock.assert_called_once_with(f"repos/Surfire/Lumen/commits/{HEAD_SHA}/statuses?per_page=100", "tok")

    def test_fork_or_non_owner_creator_rejected(self) -> None:
        for login, ctype in (("contributor", "User"), ("Surfire", "Bot"), ("Surfire", "Organization")):
            with self.subTest(login=login, creator_type=ctype):
                statuses = [make_status(login=login, creator_type=ctype)]
                with mock.patch.object(MOD, "gh_api_json", return_value=statuses):
                    ok, _ = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
                self.assertFalse(ok)

    def test_tree_mismatch_or_malformed_description_rejected(self) -> None:
        cases = [
            f"tree={STALE_TREE_SHA} arch=arm64 macOS=26.1 42s",
            "arch=arm64 macOS=26.1 42s",
            f"tree={TREE_SHA[:39]} arch=arm64",
            f"tree={TREE_SHA}0 arch=arm64",
            f"tree={TREE_SHA} tree={STALE_TREE_SHA} arch=arm64",
        ]
        for desc in cases:
            with self.subTest(description=desc):
                with mock.patch.object(MOD, "gh_api_json", return_value=[make_status(description=desc)]):
                    ok, _ = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
                self.assertFalse(ok)

    def test_failed_or_pending_newest_status_rejected_even_with_older_success(self) -> None:
        for state in ("failure", "pending", "error"):
            with self.subTest(state=state):
                statuses = [
                    make_status(state=state),
                    make_status(state="success"),
                ]
                with mock.patch.object(MOD, "gh_api_json", return_value=statuses):
                    ok, _ = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
                self.assertFalse(ok)

        # Even if returned out of list order, newer created_at/id failure must override older success.
        out_of_order = [
            {**make_status(state="success"), "id": 10, "created_at": "2026-12-30T10:00:00Z"},
            {**make_status(state="failure"), "id": 11, "created_at": "2026-12-30T10:05:00Z"},
        ]
        with mock.patch.object(MOD, "gh_api_json", return_value=out_of_order):
            ok, _ = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
        self.assertFalse(ok)

    def test_missing_status_and_api_errors_fail_closed(self) -> None:
        with mock.patch.object(MOD, "gh_api_json", return_value=[make_status(context="other/ctx")]):
            ok, _ = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
        self.assertFalse(ok)

        with mock.patch.object(MOD, "gh_api_json", side_effect=urllib.error.URLError("boom")):
            ok, _ = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
        self.assertFalse(ok)

        with mock.patch.object(MOD, "gh_api_json", return_value={"message": "Not Found"}):
            ok, _ = MOD.check_local_macos_attestation("Surfire/Lumen", HEAD_SHA, TREE_SHA, "tok")
        self.assertFalse(ok)

    def _run_ci_scope(
        self,
        *,
        pr: str = "201",
        head_sha: str = HEAD_SHA,
        event_name: str = "pull_request",
        ref: str = "",
        force_intel: str = "false",
        force_cloud_macos: str = "false",
        changed_files: list[str] | None = None,
        statuses: object = None,
        checkout_tree: str = TREE_SHA,
        status_error: Exception | None = None,
    ) -> dict[str, str]:
        files_payload = [{"filename": f} for f in (changed_files or ["src/main.rs"])]
        statuses_payload = statuses if statuses is not None else [make_status()]

        def fake_api(endpoint: str, token: str) -> object:
            if "/pulls/" in endpoint and "/files" in endpoint:
                return files_payload
            if "/statuses" in endpoint:
                if status_error is not None:
                    raise status_error
                return statuses_payload
            raise AssertionError(f"Unexpected endpoint: {endpoint}")

        with tempfile.TemporaryDirectory() as tmp:
            gh_out = pathlib.Path(tmp) / "github_output"
            args = argparse.Namespace(
                repo="Surfire/Lumen",
                pr=pr,
                head_sha=head_sha,
                event_name=event_name,
                ref=ref,
                force_intel=force_intel,
                force_cloud_macos=force_cloud_macos,
                github_output=str(gh_out),
            )
            with (
                mock.patch.dict(os.environ, {"GITHUB_TOKEN": "tok"}, clear=False),
                mock.patch.object(MOD, "gh_api_json", side_effect=fake_api),
                mock.patch.object(MOD, "resolve_git_tree", return_value=checkout_tree),
                redirect_stdout(io.StringIO()),
                redirect_stderr(io.StringIO()),
            ):
                rc = MOD.cmd_ci_scope(args)
            self.assertEqual(rc, 0)
            return dict(
                line.split("=", 1) for line in gh_out.read_text(encoding="utf-8").splitlines() if "=" in line
            )

    def test_ci_scope_skips_macos_arm64_when_attested_and_keeps_linux_windows_intel(self) -> None:
        out = self._run_ci_scope(changed_files=["src/main.rs", "scripts/build-app.sh"])
        self.assertEqual(
            out,
            expected_flags(
                run_linux_core="true",
                run_macos_rust="false",
                run_macos_app="false",
                run_macos_intel="true",
                run_macos_packaging="true",
                run_macos_universal="true",
                run_win_root="true",
                run_win_app="true",
            ),
        )

    def test_ci_scope_force_cloud_macos_label_overrides_attestation(self) -> None:
        out = self._run_ci_scope(changed_files=["src/main.rs"], force_cloud_macos="true")
        self.assertEqual(out["run_macos_rust"], "true")
        self.assertEqual(out["run_macos_app"], "true")

    def test_ci_scope_non_main_push_and_workflow_dispatch_never_skip(self) -> None:
        for pr, event_name, ref in (
            ("", "workflow_dispatch", "refs/heads/main"),
            ("", "push", "refs/heads/feature"),
            ("201", "push", "refs/heads/feature"),
            ("201", "workflow_dispatch", "refs/heads/main"),
        ):
            with self.subTest(pr=pr, event_name=event_name, ref=ref):
                out = self._run_ci_scope(pr=pr, event_name=event_name, ref=ref)
                self.assertEqual(out, MOD._all_scope_flags(True))

    def test_ci_scope_fails_closed_on_tree_mismatch_non_owner_or_api_error(self) -> None:
        for label, kwargs in (
            ("stale_base", {"checkout_tree": STALE_TREE_SHA}),
            ("fork_creator", {"statuses": [make_status(login="forker")]}),
            ("failed_status", {"statuses": [make_status(state="failure")]}),
            ("api_error", {"status_error": urllib.error.URLError("timeout")}),
        ):
            with self.subTest(case=label):
                out = self._run_ci_scope(changed_files=["src/main.rs"], **kwargs)
                self.assertEqual(out["run_macos_rust"], "true")
                self.assertEqual(out["run_macos_app"], "true")

    def _run_verify_release_ci(
        self,
        *,
        job: str = "verify",
        force_full: str = "false",
        statuses: object = None,
        checkout_tree: str = TREE_SHA,
    ) -> str:
        statuses_payload = statuses if statuses is not None else [make_status()]

        def fake_api(endpoint: str, token: str) -> object:
            if endpoint.endswith("/pulls"):
                return []
            if "/check-runs" in endpoint:
                return {"check_runs": []}
            if "/statuses" in endpoint:
                return statuses_payload
            raise AssertionError(f"Unexpected endpoint: {endpoint}")

        with tempfile.TemporaryDirectory() as tmp:
            gh_out = pathlib.Path(tmp) / "github_output"
            args = argparse.Namespace(
                repo="Surfire/Lumen",
                sha=HEAD_SHA,
                job=job,
                required_step=["Verify Rust formatting, lints, and tests"],
                force_full=force_full,
                github_output=str(gh_out),
            )
            with (
                mock.patch.dict(os.environ, {"GITHUB_TOKEN": "tok"}, clear=False),
                mock.patch.object(MOD, "gh_api_json", side_effect=fake_api),
                mock.patch.object(MOD, "resolve_git_tree", return_value=checkout_tree),
                redirect_stdout(io.StringIO()),
                redirect_stderr(io.StringIO()),
            ):
                rc = MOD.cmd_verify_release_ci(args)
            self.assertEqual(rc, 0)
            outputs = dict(
                line.split("=", 1) for line in gh_out.read_text(encoding="utf-8").splitlines() if "=" in line
            )
            return outputs["skip_tests"]

    def test_verify_release_ci_accepts_owner_local_attestation_for_verify_job_only(self) -> None:
        self.assertEqual(self._run_verify_release_ci(job="verify"), "true")
        self.assertEqual(self._run_verify_release_ci(job="verify", force_full="true"), "false")
        self.assertEqual(self._run_verify_release_ci(job="verify", checkout_tree=STALE_TREE_SHA), "false")
        self.assertEqual(self._run_verify_release_ci(job="verify", statuses=[make_status(login="other")]), "false")
        self.assertEqual(self._run_verify_release_ci(job="verify-windows"), "false")

    @unittest.skipIf(yaml is None, "PyYAML not installed")
    def test_workflows_wire_statuses_read_ci_gate_and_intel_isolation(self) -> None:
        repo_root = SCRIPT_PATH.parents[1]
        ci_wf = yaml.safe_load((repo_root / ".github/workflows/ci.yml").read_text(encoding="utf-8"))
        rel_wf = yaml.safe_load((repo_root / ".github/workflows/release.yml").read_text(encoding="utf-8"))
        self.assertEqual(ci_wf["permissions"]["statuses"], "read")
        self.assertEqual(rel_wf["permissions"]["statuses"], "read")

        # ci-gate must accept verify=skipped when local macOS attestation skipped cloud verify.
        evaluate = ci_wf["jobs"]["ci-gate"]["steps"][0]
        env = {key: "success" for key in evaluate["env"]}
        env["VERIFY_RESULT"] = "skipped"
        proc = subprocess.run(["bash", "-eu", "-c", evaluate["run"]], env=env, capture_output=True)
        self.assertEqual(proc.returncode, 0)

        # verify-macos-intel must not be gated off when run_macos_rust/run_macos_app are false.
        intel_if = ci_wf["jobs"]["verify-macos-intel"]["if"]
        self.assertIn("run_macos_intel == 'true'", intel_if)
        self.assertNotIn("run_macos_rust", intel_if)
        self.assertNotIn("run_macos_app", intel_if)

    def test_local_verify_macos_script_safety_invariants(self) -> None:
        script = SCRIPT_PATH.parent / "local-verify-macos.sh"
        self.assertTrue(os.access(script, os.X_OK), "scripts/local-verify-macos.sh must be executable")
        help_proc = subprocess.run(["sh", str(script), "--help"], capture_output=True, text=True)
        self.assertEqual(help_proc.returncode, 0, help_proc.stderr)
        self.assertIn("--attest", help_proc.stdout)

        bad_proc = subprocess.run(["sh", str(script), "--unknown-flag"], capture_output=True, text=True)
        self.assertEqual(bad_proc.returncode, 2)

        # Test dirty-tree rejection (--attest) and main-branch rejection (--push) in an isolated repo.
        with tempfile.TemporaryDirectory() as tmp:
            tmp_repo = pathlib.Path(tmp) / "repo"
            (tmp_repo / "scripts").mkdir(parents=True)
            copied = tmp_repo / "scripts/local-verify-macos.sh"
            copied.write_text(script.read_text(encoding="utf-8"), encoding="utf-8")
            copied.chmod(0o755)
            subprocess.run(["git", "init", "-b", "main"], cwd=str(tmp_repo), check=True, capture_output=True)
            subprocess.run(["git", "config", "user.email", "t@example.com"], cwd=str(tmp_repo), check=True)
            subprocess.run(["git", "config", "user.name", "Test"], cwd=str(tmp_repo), check=True)
            subprocess.run(["git", "add", "."], cwd=str(tmp_repo), check=True)
            subprocess.run(["git", "commit", "-m", "init"], cwd=str(tmp_repo), check=True, capture_output=True)

            if sys.platform == "darwin":
                # --push on main must fail fast before running any cargo commands.
                push_main = subprocess.run([str(copied), "--push"], cwd=str(tmp_repo), capture_output=True, text=True)
                self.assertNotEqual(push_main.returncode, 0)
                self.assertIn("main", push_main.stderr)

                # Dirty tree with --attest must fail fast before running any cargo commands.
                (tmp_repo / "dirty.txt").write_text("dirty\n", encoding="utf-8")
                dirty_attest = subprocess.run(
                    [str(copied), "--attest"], cwd=str(tmp_repo), capture_output=True, text=True
                )
                self.assertNotEqual(dirty_attest.returncode, 0)
                self.assertIn("clean", dirty_attest.stderr)
            else:
                # Non-macOS hosts must fail fast before running any checks.
                non_mac = subprocess.run([str(copied), "--attest"], cwd=str(tmp_repo), capture_output=True, text=True)
                self.assertNotEqual(non_mac.returncode, 0)
                self.assertIn("Darwin", non_mac.stderr)


PR_HEAD_SHA = "b" * 40


class PushMainDedupTests(unittest.TestCase):
    def _run_push_main_scope(
        self,
        *,
        head_sha: str = HEAD_SHA,
        checkout_tree: str = TREE_SHA,
        pr_head_sha: str = PR_HEAD_SHA,
        pr_head_tree: str = TREE_SHA,
        merge_commit_sha: str = HEAD_SHA,
        base_ref: str = "main",
        passed_jobs: dict[tuple[str, str], list[str]] | None = None,
        statuses_by_sha: dict[str, list[dict[str, object]]] | None = None,
        api_error_substr: str | None = None,
    ) -> dict[str, str]:
        passed_jobs = passed_jobs or {}
        statuses_by_sha = statuses_by_sha or {}
        job_id_map: dict[int, list[str]] = {}
        next_job_id = 100

        def fake_api(endpoint: str, token: str) -> object:
            nonlocal next_job_id
            if api_error_substr and api_error_substr in endpoint:
                raise urllib.error.URLError("simulated network error")
            if endpoint.endswith(f"/commits/{head_sha}/pulls"):
                return [
                    {
                        "merge_commit_sha": merge_commit_sha,
                        "base": {"ref": base_ref},
                        "head": {"sha": pr_head_sha},
                    }
                ]
            if endpoint.endswith(f"/git/commits/{pr_head_sha}"):
                return {"sha": pr_head_sha, "tree": {"sha": pr_head_tree}}
            if "/check-runs?check_name=" in endpoint:
                # Format: repos/{repo}/commits/{sha}/check-runs?check_name={job}&per_page=20
                sha = endpoint.split("/commits/", 1)[1].split("/check-runs", 1)[0]
                job_name = endpoint.split("check_name=", 1)[1].split("&", 1)[0]
                steps = passed_jobs.get((sha, job_name))
                if steps is None:
                    return {"check_runs": []}
                jid = next_job_id
                next_job_id += 1
                job_id_map[jid] = steps
                return {
                    "check_runs": [
                        {
                            "id": jid,
                            "name": job_name,
                            "status": "completed",
                            "conclusion": "success",
                        }
                    ]
                }
            if "/actions/jobs/" in endpoint:
                jid = int(endpoint.rsplit("/", 1)[1])
                steps = job_id_map.get(jid, [])
                return {
                    "steps": [
                        {"name": s, "status": "completed", "conclusion": "success"}
                        for s in steps
                    ]
                }
            if "/statuses" in endpoint:
                sha = endpoint.split("/commits/", 1)[1].split("/statuses", 1)[0]
                return statuses_by_sha.get(sha, [])
            raise AssertionError(f"Unexpected endpoint: {endpoint}")

        with tempfile.TemporaryDirectory() as tmp:
            gh_out = pathlib.Path(tmp) / "github_output"
            args = argparse.Namespace(
                repo="Surfire/Lumen",
                pr="",
                head_sha=head_sha,
                event_name="push",
                ref="refs/heads/main",
                force_intel="false",
                force_cloud_macos="false",
                github_output=str(gh_out),
            )
            with (
                mock.patch.dict(os.environ, {"GITHUB_TOKEN": "tok"}, clear=False),
                mock.patch.object(MOD, "gh_api_json", side_effect=fake_api),
                mock.patch.object(MOD, "resolve_git_tree", return_value=checkout_tree),
                redirect_stdout(io.StringIO()),
                redirect_stderr(io.StringIO()),
            ):
                rc = MOD.cmd_ci_scope(args)
            self.assertEqual(rc, 0)
            return dict(
                line.split("=", 1) for line in gh_out.read_text(encoding="utf-8").splitlines() if "=" in line
            )

    def test_push_main_skips_all_verified_jobs_on_same_tree_merged_pr(self) -> None:
        out = self._run_push_main_scope(
            passed_jobs={
                (PR_HEAD_SHA, "verify-linux"): ["Verify Linux x86_64 core"],
                (PR_HEAD_SHA, "verify"): [
                    "Verify Rust formatting, lints, and tests",
                    "Build release app bundle and run headless smoke",
                    "Run Swift property tests",
                ],
                (PR_HEAD_SHA, "verify-macos-intel"): [
                    "Run Rust tests on Intel macOS",
                    "Build Intel app bundle and run headless smoke",
                    "Run Swift property tests on Intel macOS",
                ],
                (PR_HEAD_SHA, "verify-windows"): [
                    "Run Clippy lints",
                    "Run Windows launcher Clippy lints",
                    "Run Rust tests",
                    "Run Windows launcher tests",
                ],
            }
        )
        for key in (
            "run_linux_core",
            "run_macos_rust",
            "run_macos_app",
            "run_macos_intel",
            "run_win_root",
            "run_win_app",
        ):
            self.assertEqual(out[key], "false", f"{key} should be skipped")

    def test_push_main_partial_pass_only_skips_exact_verified_jobs(self) -> None:
        out = self._run_push_main_scope(
            passed_jobs={
                (PR_HEAD_SHA, "verify-linux"): ["Verify Linux x86_64 core"],
                (PR_HEAD_SHA, "verify"): ["Build release app bundle and run headless smoke"],
                (PR_HEAD_SHA, "verify-windows"): ["Run Windows launcher Clippy lints", "Run Windows launcher tests"],
            }
        )
        self.assertEqual(out["run_linux_core"], "false")
        self.assertEqual(out["run_macos_rust"], "true")
        # Missing "Run Swift property tests" -> fail closed!
        self.assertEqual(out["run_macos_app"], "true")
        self.assertEqual(out["run_macos_intel"], "true")
        self.assertEqual(out["run_win_root"], "true")
        self.assertEqual(out["run_win_app"], "false")

    def test_push_main_accepts_owner_local_macos_attestation_on_same_tree_pr_head(self) -> None:
        out = self._run_push_main_scope(
            statuses_by_sha={PR_HEAD_SHA: [make_status()]},
        )
        self.assertEqual(out["run_macos_rust"], "false")
        self.assertEqual(out["run_macos_app"], "false")
        self.assertEqual(out["run_linux_core"], "true")
        self.assertEqual(out["run_macos_intel"], "true")
        self.assertEqual(out["run_win_root"], "true")
        self.assertEqual(out["run_win_app"], "true")

    def test_push_main_fails_closed_on_tree_mismatch_wrong_merge_sha_or_api_error(self) -> None:
        all_passed = {
            (PR_HEAD_SHA, "verify-linux"): ["Verify Linux x86_64 core"],
            (PR_HEAD_SHA, "verify"): [
                "Verify Rust formatting, lints, and tests",
                "Build release app bundle and run headless smoke",
                "Run Swift property tests",
            ],
            (PR_HEAD_SHA, "verify-macos-intel"): [
                "Run Rust tests on Intel macOS",
                "Build Intel app bundle and run headless smoke",
                "Run Swift property tests on Intel macOS",
            ],
            (PR_HEAD_SHA, "verify-windows"): [
                "Run Clippy lints",
                "Run Windows launcher Clippy lints",
                "Run Rust tests",
                "Run Windows launcher tests",
            ],
        }
        for label, kwargs in (
            ("tree_mismatch", {"pr_head_tree": STALE_TREE_SHA}),
            ("wrong_merge_commit", {"merge_commit_sha": "c" * 40}),
            ("non_main_base", {"base_ref": "develop"}),
            ("pulls_api_error", {"api_error_substr": "/pulls"}),
            ("check_runs_api_error", {"api_error_substr": "/check-runs"}),
        ):
            with self.subTest(case=label):
                out = self._run_push_main_scope(passed_jobs=all_passed, **kwargs)
                self.assertEqual(out, MOD._all_scope_flags(True))

    def test_verify_release_ci_matches_same_tree_pr_head_via_find_candidate_shas(self) -> None:
        def fake_api(endpoint: str, token: str) -> object:
            if endpoint.endswith(f"/commits/{HEAD_SHA}/pulls"):
                return [
                    {
                        "merge_commit_sha": HEAD_SHA,
                        "base": {"ref": "main"},
                        "head": {"sha": PR_HEAD_SHA},
                    }
                ]
            if endpoint.endswith(f"/git/commits/{PR_HEAD_SHA}"):
                return {"sha": PR_HEAD_SHA, "tree": {"sha": TREE_SHA}}
            if f"/commits/{HEAD_SHA}/check-runs" in endpoint:
                return {"check_runs": []}
            if f"/commits/{PR_HEAD_SHA}/check-runs" in endpoint:
                return {
                    "check_runs": [
                        {"id": 777, "name": "verify", "status": "completed", "conclusion": "success"}
                    ]
                }
            if endpoint.endswith("/actions/jobs/777"):
                return {
                    "steps": [
                        {
                            "name": "Verify Rust formatting, lints, and tests",
                            "status": "completed",
                            "conclusion": "success",
                        }
                    ]
                }
            raise AssertionError(f"Unexpected endpoint: {endpoint}")

        with tempfile.TemporaryDirectory() as tmp:
            gh_out = pathlib.Path(tmp) / "github_output"
            args = argparse.Namespace(
                repo="Surfire/Lumen",
                sha=HEAD_SHA,
                job="verify",
                required_step=["Verify Rust formatting, lints, and tests"],
                force_full="false",
                github_output=str(gh_out),
            )
            with (
                mock.patch.dict(os.environ, {"GITHUB_TOKEN": "tok"}, clear=False),
                mock.patch.object(MOD, "gh_api_json", side_effect=fake_api),
                mock.patch.object(MOD, "resolve_git_tree", return_value=TREE_SHA),
                redirect_stdout(io.StringIO()),
                redirect_stderr(io.StringIO()),
            ):
                rc = MOD.cmd_verify_release_ci(args)
            self.assertEqual(rc, 0)
            outputs = dict(
                line.split("=", 1) for line in gh_out.read_text(encoding="utf-8").splitlines() if "=" in line
            )
            self.assertEqual(outputs["skip_tests"], "true")

    @unittest.skipIf(yaml is None, "PyYAML not installed")
    def test_ci_workflow_permissions_preflight_args_and_warm_cache_gating(self) -> None:
        repo_root = SCRIPT_PATH.parents[1]
        ci_wf = yaml.safe_load((repo_root / ".github/workflows/ci.yml").read_text(encoding="utf-8"))
        self.assertEqual(ci_wf["permissions"]["checks"], "read")
        self.assertEqual(ci_wf["permissions"]["actions"], "read")

        preflight_steps = ci_wf["jobs"]["preflight"]["steps"]
        scope_step = next(s for s in preflight_steps if s.get("id") == "scope")
        self.assertIn("github.event.pull_request.head.sha || github.sha", scope_step["run"])
        self.assertIn('--event-name "${{ github.event_name }}"', scope_step["run"])
        self.assertIn('--ref "${{ github.ref }}"', scope_step["run"])

        verify_step = next(s for s in preflight_steps if s["name"].startswith("Verify shell scripts"))
        self.assertIn("scripts/dev-install.sh --self-test", verify_step["run"])

        warm_job = ci_wf["jobs"]["warm-windows-release-cache"]
        self.assertEqual(warm_job["needs"], "preflight")
        warm_if = warm_job["if"]
        self.assertIn("run_win_root == 'true' || needs.preflight.outputs.run_win_app == 'true'", warm_if)
        self.assertIn("github.event_name == 'workflow_dispatch'", warm_if)


if __name__ == "__main__":
    unittest.main()
