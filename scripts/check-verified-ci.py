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
import re
import subprocess
import sys
import urllib.error
import urllib.request

LOCAL_MACOS_STATUS_CONTEXT = "lumen/local-macos-verified"
HEX40_RE = re.compile(r"^[0-9a-fA-F]{40}$")
TREE_SHA_RE = re.compile(r"\btree=([0-9a-f]{40})\b")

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
    "scripts/dev-install.sh",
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


def resolve_git_tree(ref: str = "HEAD", repo_root: pathlib.Path | None = None) -> str:
    cwd = repo_root or pathlib.Path(__file__).resolve().parents[1]
    return subprocess.check_output(
        ["git", "rev-parse", f"{ref}^{{tree}}"],
        cwd=str(cwd),
        text=True,
    ).strip().lower()


def check_local_macos_attestation(
    repo: str,
    head_sha: str,
    actual_checkout_tree: str,
    token: str,
) -> tuple[bool, str]:
    """Verify Owner-signed `lumen/local-macos-verified` Commit Status matching checkout tree.

    Strictly fail-closed: any missing field, API/network error, non-owner/non-User creator,
    non-success state, or tree SHA mismatch returns (False, reason).
    """
    if not token:
        return False, "missing GITHUB_TOKEN"
    if not repo or "/" not in repo:
        return False, f"invalid repository {repo!r}"
    repo_owner = repo.split("/", 1)[0].strip()
    if not repo_owner:
        return False, f"missing repository owner in {repo!r}"
    if not head_sha or not HEX40_RE.fullmatch(head_sha):
        return False, f"invalid head_sha {head_sha!r}"
    expected_tree = (actual_checkout_tree or "").strip().lower()
    if not HEX40_RE.fullmatch(expected_tree):
        return False, f"invalid actual_checkout_tree {actual_checkout_tree!r}"

    try:
        statuses = gh_api_json(f"repos/{repo}/commits/{head_sha}/statuses?per_page=100", token)
    except Exception as exc:
        return False, f"commit statuses API error: {exc}"

    if not isinstance(statuses, list):
        return False, "unexpected commit statuses response type"

    # Inspect only the newest status for this context (ordered by created_at/id,
    # falling back to GitHub's reverse-chronological list order when omitted).
    matching = [
        (idx, item)
        for idx, item in enumerate(statuses)
        if isinstance(item, dict) and item.get("context") == LOCAL_MACOS_STATUS_CONTEXT
    ]
    if not matching:
        return False, f"no {LOCAL_MACOS_STATUS_CONTEXT} status on {head_sha[:12]}"

    def _status_sort_key(pair: tuple[int, dict[str, object]]) -> tuple[str, int, int]:
        idx, item = pair
        created = item.get("created_at")
        raw_id = item.get("id")
        return (
            created if isinstance(created, str) else "",
            raw_id if isinstance(raw_id, int) else 0,
            -idx,
        )

    _, newest = max(matching, key=_status_sort_key)

    state = newest.get("state")
    if state != "success":
        return False, f"{LOCAL_MACOS_STATUS_CONTEXT} state is {state!r}, expected 'success'"

    creator = newest.get("creator")
    if not isinstance(creator, dict):
        return False, "missing creator on commit status"
    creator_type = creator.get("type")
    creator_login = creator.get("login")
    if creator_type != "User":
        return False, f"commit status creator.type is {creator_type!r}, expected 'User'"
    if not isinstance(creator_login, str) or creator_login.lower() != repo_owner.lower():
        return False, f"commit status creator {creator_login!r} does not match repo owner {repo_owner!r}"

    description = newest.get("description")
    if not isinstance(description, str):
        return False, "missing description on commit status"
    matches = TREE_SHA_RE.findall(description)
    if len(matches) != 1:
        return False, f"commit status description must contain exactly one tree=<40-hex> (found {len(matches)})"

    attested_tree = matches[0]
    if attested_tree != expected_tree:
        return (
            False,
            f"attested tree {attested_tree[:12]} does not match checkout tree {expected_tree[:12]}",
        )

    return True, f"owner {creator_login} verified exact tree {attested_tree[:12]} on {head_sha[:12]}"


PUSH_MAIN_DEDUP_JOBS: tuple[tuple[str, str, list[str]], ...] = (
    ("run_linux_core", "verify-linux", ["Verify Linux x86_64 core"]),
    ("run_macos_rust", "verify", ["Verify Rust formatting, lints, and tests"]),
    (
        "run_macos_app",
        "verify",
        ["Build release app bundle and run headless smoke", "Run Swift property tests"],
    ),
    (
        "run_macos_intel",
        "verify-macos-intel",
        [
            "Run Rust tests on Intel macOS",
            "Build Intel app bundle and run headless smoke",
            "Run Swift property tests on Intel macOS",
        ],
    ),
    ("run_win_root", "verify-windows", ["Run Clippy lints", "Run Rust tests"]),
    ("run_win_app", "verify-windows", ["Run Windows launcher Clippy lints", "Run Windows launcher tests"]),
)


def find_candidate_shas(repo: str, sha: str, local_tree: str, token: str) -> list[str]:
    """Return [sha] plus same-tree PR head SHAs merged into main as `sha`.

    Fails safe: on any API/network error or invalid input, returns `[sha]` (or
    previously matched candidates).
    """
    candidates: list[str] = [sha]
    expected_tree = (local_tree or "").strip().lower()
    if not token or not repo or not sha or not HEX40_RE.fullmatch(expected_tree):
        return candidates
    try:
        pulls = gh_api_json(f"repos/{repo}/commits/{sha}/pulls", token)
        if isinstance(pulls, list):
            for pr in pulls:
                if not isinstance(pr, dict):
                    continue
                if pr.get("merge_commit_sha") != sha:
                    continue
                base = pr.get("base") or {}
                head = pr.get("head") or {}
                head_sha = head.get("sha")
                if base.get("ref") != "main" or not isinstance(head_sha, str) or not HEX40_RE.fullmatch(head_sha):
                    continue
                try:
                    head_commit = gh_api_json(f"repos/{repo}/git/commits/{head_sha}", token)
                except Exception as exc:
                    print(f"Warning: could not inspect PR head commit {head_sha[:12]}: {exc}", file=sys.stderr)
                    continue
                head_tree = (
                    (head_commit.get("tree") or {}).get("sha")
                    if isinstance(head_commit, dict)
                    else None
                )
                if isinstance(head_tree, str) and head_tree.lower() == expected_tree and head_sha not in candidates:
                    candidates.append(head_sha)
    except Exception as exc:
        print(f"Warning: could not query associated PRs for {sha[:12]}: {exc}", file=sys.stderr)
    return candidates


def _dedup_push_main_scope(repo: str, head_sha: str, token: str) -> dict[str, str]:
    """On `push` to `refs/heads/main`, skip jobs already verified on the exact Git tree.

    Strictly fail-closed: any missing token/SHA, git/API error, tree mismatch, or
    missing required step keeps the corresponding flag `"true"`.
    """
    result = _all_scope_flags(True)
    if not token or not repo or not HEX40_RE.fullmatch(head_sha):
        print("Missing token/repo/head_sha for push/main dedup; running full suite.", file=sys.stderr)
        return result

    try:
        local_tree = resolve_git_tree("HEAD")
    except Exception as exc:
        print(f"Could not resolve HEAD^{{tree}} ({exc}); running full suite.", file=sys.stderr)
        return result

    candidates = find_candidate_shas(repo, head_sha, local_tree, token)

    for flag, job_name, required_steps in PUSH_MAIN_DEDUP_JOBS:
        for cand in candidates:
            try:
                job_id = job_passed_steps(repo, cand, job_name, required_steps, token)
            except Exception as exc:
                print(
                    f"Warning: check lookup failed for {job_name} on {cand[:12]} ({exc}); keeping {flag}=true.",
                    file=sys.stderr,
                )
                continue
            if job_id is not None:
                result[flag] = "false"
                print(
                    f"Exact tree {local_tree[:12]} already passed '{job_name}' "
                    f"(job {job_id}, commit {cand[:12]}); skipping {flag}.",
                    file=sys.stderr,
                )
                break

    if result["run_macos_rust"] == "true" or result["run_macos_app"] == "true":
        for cand in candidates:
            attested, reason = check_local_macos_attestation(repo, cand, local_tree, token)
            if attested:
                result["run_macos_rust"] = "false"
                result["run_macos_app"] = "false"
                print(
                    f"Exact tree {local_tree[:12]} already verified via local macOS attestation "
                    f"({reason}); skipping run_macos_rust/run_macos_app.",
                    file=sys.stderr,
                )
                break

    return result


def cmd_ci_scope(args: argparse.Namespace) -> int:
    default_all = _all_scope_flags(True)
    event_name = (getattr(args, "event_name", "") or "").strip()
    ref = (getattr(args, "ref", "") or "").strip()
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN") or ""

    if event_name == "push" and ref == "refs/heads/main":
        head_sha = (getattr(args, "head_sha", "") or os.environ.get("GITHUB_SHA", "")).strip()
        result = _dedup_push_main_scope(args.repo, head_sha, token)
        print(f"push/main scope for {head_sha[:12]}: {result}", file=sys.stderr)
        write_outputs(args.github_output, result)
        return 0

    if not args.pr or (event_name and event_name != "pull_request"):
        print(f"Non-PR event ({event_name or 'unknown'}); running full verification suite.", file=sys.stderr)
        write_outputs(args.github_output, default_all)
        return 0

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
    force_cloud_macos = str(getattr(args, "force_cloud_macos", "false")).lower() in ("1", "true", "yes")
    result = classify_files(files, force_intel=force_intel)

    if result["run_macos_rust"] == "true" or result["run_macos_app"] == "true":
        if force_cloud_macos:
            print("force-cloud-macos label set; keeping cloud macOS verification enabled.", file=sys.stderr)
        else:
            head_sha = (getattr(args, "head_sha", "") or "").strip()
            try:
                actual_tree = resolve_git_tree("HEAD")
            except Exception as exc:
                actual_tree = ""
                print(
                    f"Could not resolve checkout HEAD^{{tree}} ({exc}); keeping cloud macOS verification enabled.",
                    file=sys.stderr,
                )
            if actual_tree:
                attested, reason = check_local_macos_attestation(args.repo, head_sha, actual_tree, token)
                if attested:
                    result["run_macos_rust"] = "false"
                    result["run_macos_app"] = "false"
                    print(
                        f"Local macOS attestation accepted ({reason}); skipping cloud macOS Rust/App jobs.",
                        file=sys.stderr,
                    )
                else:
                    print(
                        f"Local macOS attestation not applied ({reason}); keeping cloud macOS verification enabled.",
                        file=sys.stderr,
                    )

    print(
        f"PR #{args.pr} changed {len(files)} file(s) "
        f"(force_intel={force_intel}, force_cloud_macos={force_cloud_macos}): {result}",
        file=sys.stderr,
    )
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
        local_tree = resolve_git_tree(args.sha)
    except Exception as exc:
        return emit(False, f"Could not resolve local Git tree for {args.sha} ({exc}); running full gates.")

    candidates = find_candidate_shas(args.repo, args.sha, local_tree, token)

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

    if args.job == "verify":
        for cand in candidates:
            attested, reason = check_local_macos_attestation(args.repo, cand, local_tree, token)
            if attested:
                return emit(
                    True,
                    f"Exact Git tree {local_tree[:12]} already verified via local macOS attestation "
                    f"({reason}); skipping duplicate fmt/clippy/test.",
                )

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
    p_scope.add_argument("--head-sha", default="")
    p_scope.add_argument("--event-name", default=os.environ.get("GITHUB_EVENT_NAME", ""))
    p_scope.add_argument("--ref", default=os.environ.get("GITHUB_REF", ""))
    p_scope.add_argument("--force-intel", default="false")
    p_scope.add_argument("--force-cloud-macos", default="false")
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
