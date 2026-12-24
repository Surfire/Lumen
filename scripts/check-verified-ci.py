#!/usr/bin/env python3
"""Helper for Lumen CI path scoping and verified-tree release test deduplication.

Subcommands:
  ci-scope          Classify changed files in a PR to skip irrelevant runner work.
  verify-release-ci Verify via GitHub API whether the exact Git tree already passed CI.

Both subcommands fail safe: on any API/network error or ambiguous state, they run
full verification gates rather than skipping checks.
"""

from __future__ import annotations

import argparse
import json
import os
import pathlib
import subprocess
import sys
import urllib.error
import urllib.request

NON_CODE_PREFIXES = (
    "docs/",
    "wiki/",
    "site/",
    "assets/",
    "benchmarks/",
    "packaging/",
    "windows/installer/winget/",
)
NON_CODE_EXACT = {
    "LICENSE",
    ".gitignore",
    ".gitattributes",
    ".github/workflows/pages.yml",
    ".github/workflows/release.yml",
    "scripts/sync-wiki.sh",
    "scripts/check-release-readiness.py",
    "scripts/check-i18n.py",
    "scripts/publish-update-feed.py",
}
MACOS_APP_EXACT = {
    "scripts/swift-sources.txt",
    "scripts/build-app.sh",
    "scripts/build-swift-core.sh",
    "scripts/run-swift-properties.sh",
    "scripts/test-swift-properties.swift",
    "scripts/package-release.sh",
    "scripts/install-app.py",
    "scripts/smoke-app.py",
    "scripts/smoke-launcher.py",
    "scripts/smoke-relaunch.py",
    "scripts/smoke-translation.py",
    "scripts/smoke-updater.py",
    "scripts/smoke-install-app.py",
    "scripts/setup-local-signing.sh",
}
MACOS_INTEL_EXACT = {
    "scripts/build-app.sh",
    "scripts/build-swift-core.sh",
    "scripts/run-swift-properties.sh",
}
MACOS_PACKAGING_EXACT = {
    "scripts/build-app.sh",
    "scripts/build-swift-core.sh",
    "scripts/package-release.sh",
    "scripts/install-app.py",
    "scripts/setup-local-signing.sh",
}
WINDOWS_ONLY_EXACT = {
    "scripts/build-win-installer.ps1",
}


def write_outputs(path: str | None, values: dict[str, str]) -> None:
    if path:
        with open(path, "a", encoding="utf-8") as fh:
            for k, v in values.items():
                fh.write(f"{k}={v}\n")
    for k, v in values.items():
        print(f"{k}={v}")


def gh_api_json(endpoint: str, token: str) -> object:
    api_base = os.environ.get("GITHUB_API_URL", "https://api.github.com").rstrip("/")
    url = f"{api_base}/{endpoint.lstrip('/')}"
    req = urllib.request.Request(
        url,
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "lumen-ci-helper",
        },
    )
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))


def normalize_repo_path(raw: str) -> str:
    p = raw.replace("\\", "/")
    while p.startswith("./"):
        p = p[2:]
    return p.lstrip("/")


def _all_scope_flags(value: bool = True) -> dict[str, str]:
    flag = "true" if value else "false"
    return {
        "run_linux_core": flag,
        "run_macos_rust": flag,
        "run_macos_app": flag,
        "run_macos_intel": flag,
        "run_macos_packaging": flag,
        "run_macos_universal": flag,
        "run_win_root": flag,
        "run_win_app": flag,
    }


def classify_files(paths: list[str], *, force_intel: bool = False) -> dict[str, str]:
    if not paths:
        return _all_scope_flags(True)

    shared_core = False
    has_macos_app = False
    has_macos_intel = False
    has_macos_packaging = False
    has_windows = False

    for raw in paths:
        p = normalize_repo_path(raw)
        if p in MACOS_INTEL_EXACT:
            has_macos_intel = True
        if p in MACOS_PACKAGING_EXACT:
            has_macos_packaging = True
        if p.endswith(".md") or p.startswith(NON_CODE_PREFIXES) or p in NON_CODE_EXACT:
            continue
        if p.startswith("app/") or p in MACOS_APP_EXACT:
            has_macos_app = True
            continue
        if p.startswith("windows/") or p in WINDOWS_ONLY_EXACT:
            has_windows = True
            continue
        shared_core = True

    run_macos_intel = has_macos_intel or force_intel
    run_macos_packaging = has_macos_packaging or force_intel
    run_macos_universal = has_macos_packaging or force_intel

    return {
        "run_linux_core": "true" if shared_core else "false",
        "run_macos_rust": "true" if shared_core else "false",
        "run_macos_app": "true" if (shared_core or has_macos_app or force_intel) else "false",
        "run_macos_intel": "true" if run_macos_intel else "false",
        "run_macos_packaging": "true" if run_macos_packaging else "false",
        "run_macos_universal": "true" if run_macos_universal else "false",
        "run_win_root": "true" if shared_core else "false",
        "run_win_app": "true" if (shared_core or has_windows) else "false",
    }


def cmd_ci_scope(args: argparse.Namespace) -> int:
    default_all = _all_scope_flags(True)
    if not args.pr:
        print("Non-PR event; running full verification suite.", file=sys.stderr)
        write_outputs(args.github_output, default_all)
        return 0

    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN") or ""
    if not token or not args.repo:
        print("Missing GITHUB_TOKEN or repo; failing safe to full verification.", file=sys.stderr)
        write_outputs(args.github_output, default_all)
        return 0

    files: list[str] = []
    try:
        for page in range(1, 4):
            batch = gh_api_json(f"repos/{args.repo}/pulls/{args.pr}/files?per_page=100&page={page}", token)
            if not isinstance(batch, list):
                raise RuntimeError("unexpected pulls/files response")
            for item in batch:
                if not isinstance(item, dict):
                    continue
                for key in ("filename", "previous_filename"):
                    name = item.get(key)
                    if name:
                        files.append(name)
            if len(batch) < 100:
                break
        else:
            print("PR touches >=300 files; failing safe to full verification.", file=sys.stderr)
            write_outputs(args.github_output, default_all)
            return 0
    except Exception as exc:
        print(f"Could not inspect PR #{args.pr} files ({exc}); failing safe to full verification.", file=sys.stderr)
        write_outputs(args.github_output, default_all)
        return 0

    force_intel = str(args.force_intel).lower() in ("1", "true", "yes")
    result = classify_files(files, force_intel=force_intel)
    print(f"PR #{args.pr} changed {len(files)} file(s) (force_intel={force_intel}): {result}", file=sys.stderr)
    write_outputs(args.github_output, result)
    return 0


def job_passed_steps(repo: str, sha: str, job_name: str, required_steps: list[str], token: str) -> int | None:
    checks_data = gh_api_json(
        f"repos/{repo}/commits/{sha}/check-runs?check_name={job_name}&per_page=20",
        token,
    )
    if not isinstance(checks_data, dict):
        return None
    for run in checks_data.get("check_runs", []):
        if not isinstance(run, dict):
            continue
        if run.get("name") != job_name:
            continue
        if run.get("status") != "completed" or run.get("conclusion") != "success":
            continue
        job_id = run.get("id")
        if not isinstance(job_id, int):
            continue
        job_data = gh_api_json(f"repos/{repo}/actions/jobs/{job_id}", token)
        if not isinstance(job_data, dict):
            continue
        step_status = {
            s.get("name"): (s.get("status"), s.get("conclusion"))
            for s in job_data.get("steps", [])
            if isinstance(s, dict)
        }
        if all(step_status.get(req) == ("completed", "success") for req in required_steps):
            return job_id
    return None


def cmd_verify_release_ci(args: argparse.Namespace) -> int:
    def emit(skip: bool, reason: str) -> int:
        print(reason, file=sys.stderr)
        write_outputs(args.github_output, {"skip_tests": "true" if skip else "false"})
        return 0

    if str(args.force_full).lower() in ("1", "true", "yes"):
        return emit(False, "force_full_checks requested; running full fmt/clippy/test gates.")

    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN") or ""
    if not token or not args.repo or not args.sha:
        return emit(False, "Missing GITHUB_TOKEN/repo/sha; running full fmt/clippy/test gates.")

    required_steps = [s.strip() for s in (args.required_step or []) if s.strip()]
    if not required_steps:
        return emit(False, "No required steps specified; running full fmt/clippy/test gates.")

    try:
        local_tree = subprocess.check_output(
            ["git", "rev-parse", f"{args.sha}^{{tree}}"],
            cwd=str(pathlib.Path(__file__).resolve().parents[1]),
            text=True,
        ).strip()
    except Exception as exc:
        return emit(False, f"Could not resolve local Git tree for {args.sha} ({exc}); running full gates.")

    candidates: list[str] = [args.sha]
    try:
        pulls = gh_api_json(f"repos/{args.repo}/commits/{args.sha}/pulls", token)
        if isinstance(pulls, list):
            for pr in pulls:
                if not isinstance(pr, dict):
                    continue
                if pr.get("merge_commit_sha") != args.sha:
                    continue
                base = pr.get("base") or {}
                head = pr.get("head") or {}
                head_sha = head.get("sha")
                if base.get("ref") != "main" or not head_sha:
                    continue
                head_commit = gh_api_json(f"repos/{args.repo}/git/commits/{head_sha}", token)
                head_tree = (head_commit.get("tree") or {}).get("sha") if isinstance(head_commit, dict) else None
                if head_tree == local_tree and head_sha not in candidates:
                    candidates.append(head_sha)
    except Exception as exc:
        print(f"Warning: could not query associated PRs for {args.sha}: {exc}", file=sys.stderr)

    for cand in candidates:
        try:
            job_id = job_passed_steps(args.repo, cand, args.job, required_steps, token)
            if job_id is not None:
                return emit(
                    True,
                    f"Exact Git tree {local_tree[:12]} already passed CI job '{args.job}' "
                    f"(job {job_id}, commit {cand[:12]}); skipping duplicate fmt/clippy/test.",
                )
        except Exception as exc:
            print(f"Warning: check lookup failed for {cand[:12]}: {exc}", file=sys.stderr)

    return emit(
        False,
        f"No verified CI job '{args.job}' with required steps {required_steps} found for tree {local_tree[:12]}; "
        "running full fmt/clippy/test gates.",
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Lumen CI path scoping and release CI deduplication helper.")
    sub = parser.add_subparsers(dest="command", required=True)

    p_scope = sub.add_parser("ci-scope")
    p_scope.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    p_scope.add_argument("--pr", default="")
    p_scope.add_argument("--force-intel", default="false")
    p_scope.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))

    p_rel = sub.add_parser("verify-release-ci")
    p_rel.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY", ""))
    p_rel.add_argument("--sha", default=os.environ.get("GITHUB_SHA", ""))
    p_rel.add_argument("--job", required=True)
    p_rel.add_argument("--required-step", action="append", required=True)
    p_rel.add_argument("--force-full", default="false")
    p_rel.add_argument("--github-output", default=os.environ.get("GITHUB_OUTPUT"))

    args = parser.parse_args()
    if args.command == "ci-scope":
        return cmd_ci_scope(args)
    return cmd_verify_release_ci(args)


if __name__ == "__main__":
    raise SystemExit(main())
