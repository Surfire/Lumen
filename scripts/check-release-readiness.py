#!/usr/bin/env python3
"""Verify Lumen release readiness across manifests, docs, site, wiki, and live release artifacts.

Usage:
  python3 -B scripts/check-release-readiness.py
  python3 -B scripts/check-release-readiness.py --version 0.9.0
  python3 -B scripts/check-release-readiness.py --version 0.9.0 --post-release
"""

from __future__ import annotations

import argparse
import base64
import json
import os
import pathlib
import re
import subprocess
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[1]
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$")


def read_text(rel: str) -> str:
    return (ROOT / rel).read_text(encoding="utf-8")


def parse_cargo_pkg_version(rel: str) -> str:
    m = re.search(r'(?ms)^\[package\]\s+.*?^version\s*=\s*"([^"]+)"', read_text(rel))
    if not m:
        raise RuntimeError(f"Could not find [package] version in {rel}")
    return m.group(1)


def parse_lock_pkg_version(rel: str, pkg_name: str) -> str:
    pattern = rf'(?ms)^\[\[package\]\]\s*\nname\s*=\s*"{re.escape(pkg_name)}"\s*\nversion\s*=\s*"([^"]+)"'
    m = re.search(pattern, read_text(rel))
    if not m:
        raise RuntimeError(f"Could not find [[package]] {pkg_name} version in {rel}")
    return m.group(1)


def run_cmd(cmd: list[str], *, cwd: pathlib.Path = ROOT) -> tuple[int, str]:
    proc = subprocess.run(cmd, cwd=str(cwd), capture_output=True, text=True)
    out = (proc.stdout or "") + (("\n" + proc.stderr) if proc.stderr else "")
    return proc.returncode, out.strip()


def check_preflight(version: str, expected_build: str | None) -> list[str]:
    errors: list[str] = []
    is_prerelease = "-" in version

    def expect(cond: bool, msg: str) -> None:
        if not cond:
            errors.append(msg)

    # 1. Version consistency across all 8 release manifests
    checks = [
        ("Cargo.toml", parse_cargo_pkg_version("Cargo.toml")),
        ("Cargo.lock (lumen)", parse_lock_pkg_version("Cargo.lock", "lumen")),
        ("windows/Cargo.toml", parse_cargo_pkg_version("windows/Cargo.toml")),
        ("windows/Cargo.lock (lumen)", parse_lock_pkg_version("windows/Cargo.lock", "lumen")),
        ("windows/Cargo.lock (lumen-win)", parse_lock_pkg_version("windows/Cargo.lock", "lumen-win")),
    ]
    build_sh = read_text("scripts/build-app.sh")
    m_mac_ver = re.search(r"<key>CFBundleShortVersionString</key><string>([^<]+)</string>", build_sh)
    m_mac_build = re.search(r"<key>CFBundleVersion</key><string>([^<]+)</string>", build_sh)
    checks.append(("scripts/build-app.sh (CFBundleShortVersionString)", m_mac_ver.group(1) if m_mac_ver else "MISSING"))

    ps1 = read_text("scripts/build-win-installer.ps1")
    m_ps1 = re.search(r'\[string\]\$Version\s*=\s*"([^"]+)"', ps1)
    checks.append(("scripts/build-win-installer.ps1 ($Version)", m_ps1.group(1) if m_ps1 else "MISSING"))

    iss = read_text("windows/installer/lumen.iss")
    m_iss = re.search(r'#define\s+MyAppVersion\s+"([^"]+)"', iss)
    checks.append(("windows/installer/lumen.iss (MyAppVersion)", m_iss.group(1) if m_iss else "MISSING"))

    for label, actual in checks:
        expect(actual == version, f"Version mismatch in {label}: expected {version}, found {actual}")

    # Build number parity between macOS Info.plist and Windows fallback build number
    mac_build = m_mac_build.group(1) if m_mac_build else None
    shell_rel = "windows/src/shell/state.rs" if (ROOT / "windows/src/shell/state.rs").exists() else "windows/src/shell.rs"
    shell_rs = read_text(shell_rel)
    m_win_build = re.search(r'option_env!\("LUMEN_BUILD_NUMBER"\)\s*\.unwrap_or\("(\d+)"\)', shell_rs)
    win_build = m_win_build.group(1) if m_win_build else None
    expect(mac_build is not None and mac_build.isdigit(), f"Invalid CFBundleVersion in scripts/build-app.sh: {mac_build}")
    expect(win_build is not None, f"Could not locate LUMEN_BUILD_NUMBER fallback in {shell_rel}")
    if mac_build and win_build:
        expect(
            mac_build == win_build,
            f"Build number mismatch: scripts/build-app.sh={mac_build} vs {shell_rel}={win_build}",
        )
    if expected_build is not None:
        expect(mac_build == expected_build, f"Expected build {expected_build}, found {mac_build}")

    # 2. CHANGELOG top heading
    changelog = read_text("CHANGELOG.md")
    m_first_h2 = re.search(r"(?m)^##\s+(.+)$", changelog)
    first_h2 = m_first_h2.group(1).strip() if m_first_h2 else ""
    expect(
        first_h2.startswith(version),
        f"CHANGELOG.md top section must start with '## {version}', found '## {first_h2}'",
    )

    # 3. i18n + Winget manifest hygiene gate (blocks occupied Lumen.Lumen ID)
    rc, out = run_cmd([sys.executable, "-B", "scripts/check-i18n.py"])
    expect(rc == 0, f"scripts/check-i18n.py failed:\n{out}")

    # 3b. Ensure occupied WinGet ID `Lumen.Lumen` is never recommended in public docs/site
    public_docs = [
        "README.md",
        "README.en.md",
        "site/index.html",
        "site/app.js",
        *[str(p.relative_to(ROOT)) for p in sorted((ROOT / "wiki").glob("*.md"))],
    ]
    for rel in public_docs:
        txt = read_text(rel)
        expect(
            "lumen.lumen" not in txt.lower(),
            f"{rel} must not reference occupied WinGet PackageIdentifier 'Lumen.Lumen'",
        )

    # 4. Website asset link integrity & JS syntax
    site_html = read_text("site/index.html")
    refs = sorted(set(re.findall(r'(?:src|poster|data-src-\w+|data-poster-\w+)="(\./assets/[^"]+)"', site_html)))
    for ref in refs:
        rel = ref[2:]
        exists = (ROOT / "site" / rel).exists() or (ROOT / rel).exists()
        expect(exists, f"Broken website asset reference in site/index.html: {ref}")

    for js_file in (
        "site/app.js",
        "windows/ui/app.js",
        "windows/ui/agent.js",
        "windows/ui/settings.js",
        "windows/ui/preview.js",
        "windows/ui/i18n.js",
    ):
        rc, out = run_cmd(["node", "--check", js_file])
        expect(rc == 0, f"JS syntax check failed for {js_file}: {out}")

    # 4b. Canonical macOS Swift source manifest parity
    manifest_lines = [
        line.strip()
        for line in read_text("scripts/swift-sources.txt").splitlines()
        if line.strip() and not line.lstrip().startswith("#")
    ]
    manifest_set = set(manifest_lines)
    expect(
        len(manifest_lines) == len(manifest_set),
        "scripts/swift-sources.txt contains duplicate Swift source entries",
    )
    standalone_swift = {
        "app/LumenApp.swift",
        "app/LauncherSmoke.swift",
        "app/ExtractPdf.swift",
        "app/ExtractImageOcr.swift",
    }
    actual_swift = {str(p.relative_to(ROOT)).replace("\\", "/") for p in sorted((ROOT / "app").glob("*.swift"))}
    missing_from_manifest = sorted(actual_swift - manifest_set - standalone_swift)
    stale_in_manifest = sorted(manifest_set - actual_swift)
    overlap_standalone = sorted(manifest_set & standalone_swift)
    expect(
        not missing_from_manifest,
        f"app/*.swift files missing from scripts/swift-sources.txt: {missing_from_manifest}",
    )
    expect(
        not stale_in_manifest,
        f"scripts/swift-sources.txt lists nonexistent Swift files: {stale_in_manifest}",
    )
    expect(
        not overlap_standalone,
        f"scripts/swift-sources.txt must not include standalone entry/helper files: {overlap_standalone}",
    )

    # 5. GA-only public surface synchronization (README, Website, Wiki)
    if not is_prerelease:
        vtag = f"v{version}"
        minor_tag = "v" + ".".join(version.split(".")[:2])

        for doc in ("README.md", "README.en.md"):
            txt = read_text(doc)
            expect(
                vtag in txt or minor_tag in txt,
                f"{doc} does not mention {vtag} or {minor_tag}",
            )

        for site_file in ("site/index.html", "site/app.js"):
            txt = read_text(site_file)
            expect(vtag in txt, f"{site_file} does not mention {vtag}")

        wiki_ga_files = [
            "wiki/Home.md",
            "wiki/_Footer.md",
            "wiki/zh-Getting-Started.md",
            "wiki/en-Getting-Started.md",
            "wiki/zh-Shortcuts-and-Commands.md",
            "wiki/en-Shortcuts-and-Commands.md",
        ]
        for wf in wiki_ga_files:
            txt = read_text(wf)
            expect(vtag in txt, f"{wf} does not mention {vtag} (remember to update wiki/ and run scripts/sync-wiki.sh --push)")

    return errors


def check_post_release(version: str) -> list[str]:
    errors: list[str] = []
    is_prerelease = "-" in version
    tag = f"v{version}"

    def expect(cond: bool, msg: str) -> None:
        if not cond:
            errors.append(msg)

    # 1. GitHub Release & required assets
    rc, out = run_cmd(["gh", "release", "view", tag, "--json", "isDraft,isPrerelease,assets,url"])
    if rc != 0:
        errors.append(f"GitHub Release {tag} not found or gh CLI failed: {out}")
        return errors
    rel_data = json.loads(out)
    expect(not rel_data.get("isDraft"), f"Release {tag} is still a draft")
    expect(
        bool(rel_data.get("isPrerelease")) == is_prerelease,
        f"Release {tag} isPrerelease={rel_data.get('isPrerelease')} does not match version {version}",
    )
    asset_names = {a["name"] for a in rel_data.get("assets", [])}
    required_assets = {
        "Lumen-macos-arm64.dmg",
        "Lumen-macos-arm64.zip",
        f"Lumen-{version}-win64-setup.exe",
        f"Lumen-{version}-win64-portable.zip",
        "lumen-update.json",
        "lumen-update-windows.json",
        "SHA256SUMS.txt",
    }
    missing_assets = sorted(required_assets - asset_names)
    expect(not missing_assets, f"Release {tag} missing required assets: {missing_assets}")

    # 2. Download SHA256SUMS.txt and verify Homebrew + Winget SHA-256 (GA only)
    rc, sums_text = run_cmd(["gh", "release", "download", tag, "-p", "SHA256SUMS.txt", "-O", "-"])
    expect(rc == 0, f"Failed to download SHA256SUMS.txt from {tag}: {sums_text}")
    sha_map: dict[str, str] = {}
    for line in sums_text.splitlines():
        parts = line.strip().split()
        if len(parts) == 2 and re.fullmatch(r"[0-9a-fA-F]{64}", parts[0]):
            sha_map[parts[1]] = parts[0].lower()

    if not is_prerelease:
        mac_zip_sha = sha_map.get("Lumen-macos-arm64.zip", "")
        win_setup_sha = sha_map.get(f"Lumen-{version}-win64-setup.exe", "")
        expect(bool(mac_zip_sha), "SHA256SUMS.txt missing Lumen-macos-arm64.zip")
        expect(bool(win_setup_sha), f"SHA256SUMS.txt missing Lumen-{version}-win64-setup.exe")

        # 2a. Surfire/homebrew-tap live cask
        rc, tap_b64 = run_cmd(["gh", "api", "repos/Surfire/homebrew-tap/contents/Casks/lumen.rb", "--jq", ".content"])
        if rc == 0:
            tap_rb = base64.b64decode(tap_b64).decode("utf-8")
            expect(f'version "{version}"' in tap_rb, f"Surfire/homebrew-tap Casks/lumen.rb is not at version {version}")
            if mac_zip_sha:
                expect(f'sha256 "{mac_zip_sha}"' in tap_rb, "Surfire/homebrew-tap Casks/lumen.rb sha256 mismatch")
        else:
            errors.append(f"Could not inspect Surfire/homebrew-tap: {tap_b64}")

        # 2b. In-repo Homebrew cask mirror
        repo_cask = read_text("packaging/homebrew/Casks/lumen.rb")
        expect(f'version "{version}"' in repo_cask, f"packaging/homebrew/Casks/lumen.rb is not at version {version}")
        if mac_zip_sha:
            expect(f'sha256 "{mac_zip_sha}"' in repo_cask, "packaging/homebrew/Casks/lumen.rb sha256 mismatch")

        # 2c. Optional Winget manifest SHA-256 check (only when a verified non-Lumen.Lumen ID is present)
        winget_root = ROOT / "windows/installer/winget/manifests"
        winget_matches = (
            sorted(winget_root.rglob(f"{version}/*.installer.yaml"))
            if winget_root.is_dir()
            else []
        )
        for winget_inst in winget_matches:
            expect(
                "lumen.lumen" not in winget_inst.name.lower(),
                f"Occupied WinGet manifest must not be present: {winget_inst}",
            )
            wt = winget_inst.read_text(encoding="utf-8")
            if win_setup_sha:
                expect(
                    win_setup_sha.upper() in wt.upper(),
                    f"Winget {version} InstallerSha256 does not match Release SHA256SUMS.txt ({win_setup_sha.upper()})",
                )

        # 2d. Live GitHub Wiki sync check (dry-run must report already up to date)
        rc, wiki_out = run_cmd(["sh", "scripts/sync-wiki.sh"])
        expect(
            rc == 0 and "Wiki is already up to date." in wiki_out,
            f"Live GitHub Wiki is out of sync with wiki/*.md (run `sh scripts/sync-wiki.sh --push`):\n{wiki_out}",
        )

        # 2e. Live GitHub Pages HTTP check
        try:
            with urllib.request.urlopen("https://surfire.github.io/Lumen/", timeout=15) as resp:
                body = resp.read().decode("utf-8", errors="replace")
                expect(resp.status == 200, f"GitHub Pages returned HTTP {resp.status}")
                expect(tag in body, f"Live GitHub Pages HTML does not contain {tag}")
        except Exception as exc:
            errors.append(f"Failed to verify live GitHub Pages: {exc}")

    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Lumen release readiness and post-release sync.")
    parser.add_argument("--version", help="Expected semantic version (defaults to Cargo.toml package version)")
    parser.add_argument("--build", help="Expected numeric build number (optional)")
    parser.add_argument(
        "--post-release",
        action="store_true",
        help="Also verify live GitHub Release assets, Homebrew tap, Winget SHA-256, GitHub Pages, and GitHub Wiki sync",
    )
    args = parser.parse_args()

    version = args.version or parse_cargo_pkg_version("Cargo.toml")
    if not SEMVER_RE.match(version):
        print(f"ERROR: invalid semantic version '{version}'", file=sys.stderr)
        return 2

    mode = "prerelease" if "-" in version else "GA"
    errors = check_preflight(version, args.build)
    if args.post_release:
        errors.extend(check_post_release(version))

    if errors:
        print(f"FAIL: Lumen release readiness check ({version}, {mode}) found {len(errors)} issue(s):", file=sys.stderr)
        for idx, err in enumerate(errors, 1):
            print(f"  {idx}. {err}", file=sys.stderr)
        return 1

    scope = "preflight + post-release" if args.post_release else "preflight"
    print(f"OK: Lumen release readiness check passed ({version}, {mode}, {scope}).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
