#!/usr/bin/env python3
"""Verify Lumen release readiness across manifests, docs, site, wiki, and live release artifacts.

Usage:
  python3 -B scripts/check-release-readiness.py
  python3 -B scripts/check-release-readiness.py --version 0.9.0
  python3 -B scripts/check-release-readiness.py --version 0.9.0 --assets-dir release-assets
  python3 -B scripts/check-release-readiness.py --version 0.9.0 --post-release
"""

from __future__ import annotations

import argparse
import base64
import hashlib
import importlib.util
import json
import os
import pathlib
import re
import stat
import subprocess
import sys
import tempfile
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[1]
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$")
_FEED_MOD = None


def load_publish_feed_module():
    global _FEED_MOD
    if _FEED_MOD is not None:
        return _FEED_MOD
    script_path = ROOT / "scripts/publish-update-feed.py"
    spec = importlib.util.spec_from_file_location("lumen_publish_update_feed", script_path)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"Failed to load {script_path}")
    mod = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = mod
    spec.loader.exec_module(mod)
    _FEED_MOD = mod
    return mod


def parse_windows_pubkey_b64(updater_rs_text: str) -> str:
    m = re.search(
        r"(?ms)pub\s+const\s+EMBEDDED_UPDATE_PUBKEY_X963\s*:\s*\[u8;\s*65\]\s*=\s*\[(.*?)\];",
        updater_rs_text,
    )
    if not m:
        raise RuntimeError("Could not locate EMBEDDED_UPDATE_PUBKEY_X963 in windows/src/updater.rs")
    hex_bytes = re.findall(r"0x([0-9a-fA-F]{2})", m.group(1))
    if len(hex_bytes) != 65:
        raise RuntimeError(f"Expected 65 bytes in EMBEDDED_UPDATE_PUBKEY_X963, found {len(hex_bytes)}")
    raw = bytes(int(h, 16) for h in hex_bytes)
    return base64.b64encode(raw).decode("ascii")


def parse_macos_pubkey_b64(updater_swift_text: str) -> str:
    m = re.search(r'updateSigningPublicKeyBase64\s*=\s*"([^"]+)"', updater_swift_text)
    if not m:
        raise RuntimeError("Could not locate updateSigningPublicKeyBase64 in app/LauncherUpdater.swift")
    return m.group(1).strip()


def parse_workflow_pubkeys_b64(workflow_text: str) -> list[str]:
    return [m.group(1).strip() for m in re.finditer(r'--expected-pubkey-b64\s+"([^"]+)"', workflow_text)]


def check_update_signing_contract(
    *,
    root: pathlib.Path = ROOT,
    workflow_text: str | None = None,
    mac_text: str | None = None,
    win_text: str | None = None,
) -> list[str]:
    errors: list[str] = []
    feed_mod = load_publish_feed_module()
    expected_b64 = feed_mod.DEFAULT_EXPECTED_PUBKEY_B64.strip()
    try:
        x963 = feed_mod.decode_expected_pubkey_b64(expected_b64)
        if feed_mod.x963_to_spki_pem(x963) != feed_mod.CONTRACT_SPKI_PEM:
            errors.append("scripts/publish-update-feed.py DEFAULT_EXPECTED_PUBKEY_B64 disagrees with CONTRACT_SPKI_PEM")
    except Exception as exc:
        errors.append(f"scripts/publish-update-feed.py contract public key invalid: {exc}")

    mac_src = mac_text if mac_text is not None else (root / "app/LauncherUpdater.swift").read_text(encoding="utf-8")
    win_src = win_text if win_text is not None else (root / "windows/src/updater.rs").read_text(encoding="utf-8")
    wf_src = (
        workflow_text
        if workflow_text is not None
        else (root / ".github/workflows/release.yml").read_text(encoding="utf-8")
    )

    try:
        mac_b64 = parse_macos_pubkey_b64(mac_src)
        if mac_b64 != expected_b64:
            errors.append(f"app/LauncherUpdater.swift pubkey mismatch: {mac_b64} != {expected_b64}")
    except Exception as exc:
        errors.append(str(exc))

    try:
        win_b64 = parse_windows_pubkey_b64(win_src)
        if win_b64 != expected_b64:
            errors.append(f"windows/src/updater.rs pubkey mismatch: {win_b64} != {expected_b64}")
    except Exception as exc:
        errors.append(str(exc))

    wf_pubkeys = parse_workflow_pubkeys_b64(wf_src)
    if len(wf_pubkeys) < 2:
        errors.append(
            f".github/workflows/release.yml expected at least 2 --expected-pubkey-b64 flags, found {len(wf_pubkeys)}"
        )
    for idx, key_b64 in enumerate(wf_pubkeys, 1):
        if key_b64 != expected_b64:
            errors.append(f".github/workflows/release.yml pubkey #{idx} mismatch: {key_b64} != {expected_b64}")

    if "group: release-publish" not in wf_src or "cancel-in-progress: false" not in wf_src:
        errors.append(".github/workflows/release.yml publish job must set concurrency group 'release-publish' with cancel-in-progress: false")
    if re.search(r"push\s+--force\s+origin\s+.*refs/heads/update-feed", wf_src):
        errors.append(".github/workflows/release.yml must not force-push update-feed (use parented commit-tree -p without --force)")
    if "Refusing to publish unsigned update manifests" not in wf_src:
        errors.append(".github/workflows/release.yml must fail fast when LUMEN_UPDATE_SIGNING_KEY_PEM is unset on release publishes")

    top_section = wf_src.split("\njobs:", 1)[0]
    m_top_perm = re.search(r"(?ms)^permissions:\s*\n((?:[ \t]+.*\n?)*)", top_section)
    top_perm_block = m_top_perm.group(1) if m_top_perm else ""
    if not re.search(r"(?m)^\s*contents:\s*read\s*$", top_perm_block) or re.search(
        r"(?m)^\s*contents:\s*write\s*$", top_perm_block
    ):
        errors.append(".github/workflows/release.yml top-level permissions must keep contents: read")

    m_publish = re.search(r"(?ms)^  publish:\s*\n(.*)", wf_src)
    if not m_publish:
        errors.append(".github/workflows/release.yml is missing publish job")
    else:
        pub_block = m_publish.group(1)
        pub_header = pub_block.split("\n    steps:", 1)[0]
        expected_if = "if: ${{ github.event_name != 'workflow_dispatch' || !inputs.allow_unsigned_update_feed }}"
        if expected_if not in pub_header:
            errors.append(
                ".github/workflows/release.yml publish job must guard entry with "
                "dry-run exclusion condition"
            )
        m_pub_perm = re.search(r"(?ms)^    permissions:\s*\n((?:      .*\n?)*)", pub_header)
        pub_perm_block = m_pub_perm.group(1) if m_pub_perm else ""
        if not re.search(r"(?m)^\s*contents:\s*write\s*$", pub_perm_block):
            errors.append(".github/workflows/release.yml publish job must declare permissions: { contents: write }")
        if "allow_unsigned_update_feed" in pub_block.split("\n    steps:", 1)[-1]:
            errors.append(".github/workflows/release.yml publish steps must not reference allow_unsigned_update_feed")
        if "skipping ECDSA P-256 update manifest signing" in pub_block or "skipping update-feed branch publish" in pub_block:
            errors.append(".github/workflows/release.yml publish job must not allow exit-0 unsigned skips")
        verify_idx = pub_block.find("check-release-readiness.py")
        assets_flag_idx = pub_block.find("--assets-dir")
        gh_release_idx = pub_block.find("gh release ")
        if verify_idx < 0 or assets_flag_idx < 0 or gh_release_idx < 0 or verify_idx > gh_release_idx:
            errors.append(
                ".github/workflows/release.yml publish job must run check-release-readiness.py --assets-dir "
                "before the first gh release write"
            )
        elif "continue-on-error" in pub_block[max(0, verify_idx - 250) : verify_idx + 250]:
            errors.append(
                ".github/workflows/release.yml manifest verification step must not set continue-on-error"
            )

    return errors


def _read_nonempty_regular_file(path: pathlib.Path, label: str) -> tuple[bytes | None, str | None]:
    try:
        st = os.lstat(path)
    except FileNotFoundError:
        return None, f"{label}: file missing"
    except OSError as exc:
        return None, f"{label}: unable to stat file: {exc}"
    if not stat.S_ISREG(st.st_mode):
        return None, f"{label}: must be a regular file (not a symlink or directory)"
    if st.st_size <= 0:
        return None, f"{label}: file is empty"
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_BINARY", 0)
    try:
        fd = os.open(str(path), flags)
    except OSError as exc:
        return None, f"{label}: unable to open regular file: {exc}"
    try:
        fst = os.fstat(fd)
        if not stat.S_ISREG(fst.st_mode):
            return None, f"{label}: must be a regular file"
        if fst.st_size <= 0:
            return None, f"{label}: file is empty"
        with os.fdopen(fd, "rb") as fh:
            fd = -1
            data = fh.read()
    finally:
        if fd >= 0:
            os.close(fd)
    if not data:
        return None, f"{label}: file is empty"
    return data, None


def check_release_assets_dir(
    assets_dir: pathlib.Path,
    version: str,
    *,
    pubkey_pem: str | None = None,
    expected_build: str | None = None,
) -> list[str]:
    errors: list[str] = []
    if not assets_dir.is_dir():
        return [f"assets-dir does not exist or is not a directory: {assets_dir}"]

    feed_mod = load_publish_feed_module()
    effective_pubkey = feed_mod.CONTRACT_SPKI_PEM if pubkey_pem is None else pubkey_pem
    required_files: list[str] = []
    disk_bytes: dict[str, bytes] = {}

    for manifest_name in ("lumen-update.json", "lumen-update-windows.json"):
        sig_name = f"{manifest_name}.sig"
        required_files.extend([manifest_name, sig_name])

        manifest_bytes, m_err = _read_nonempty_regular_file(assets_dir / manifest_name, f"assets/{manifest_name}")
        if m_err:
            errors.append(m_err)
        elif manifest_bytes is not None:
            disk_bytes[manifest_name] = manifest_bytes

        sig_bytes, s_err = _read_nonempty_regular_file(assets_dir / sig_name, f"assets/{sig_name}")
        sig_text: str | None = None
        if s_err:
            errors.append(s_err)
        elif sig_bytes is not None:
            disk_bytes[sig_name] = sig_bytes
            try:
                sig_text = sig_bytes.decode("utf-8")
            except UnicodeDecodeError as exc:
                errors.append(f"assets/{sig_name}: detached .sig is not valid UTF-8: {exc}")

        if manifest_bytes is not None and sig_text is not None:
            errors.extend(
                verify_signed_manifest_pair(
                    f"assets/{manifest_name}",
                    manifest_bytes,
                    sig_text,
                    effective_pubkey,
                    expected_version=version,
                    expected_build=expected_build,
                )
            )

    sums_bytes, sums_err = _read_nonempty_regular_file(assets_dir / "SHA256SUMS.txt", "assets/SHA256SUMS.txt")
    if sums_err:
        errors.append(sums_err)
        return errors
    assert sums_bytes is not None
    try:
        sums_text = sums_bytes.decode("utf-8")
    except UnicodeDecodeError as exc:
        errors.append(f"assets/SHA256SUMS.txt: file is not valid UTF-8: {exc}")
        return errors

    sha_map: dict[str, str] = {}
    for line_no, line in enumerate(sums_text.splitlines(), 1):
        match = re.fullmatch(r"([0-9a-fA-F]{64})  (.+)", line)
        if not match:
            errors.append(f"assets/SHA256SUMS.txt:{line_no}: malformed checksum line")
            continue
        digest, fname = match.group(1).lower(), match.group(2)
        if fname in sha_map:
            errors.append(f"assets/SHA256SUMS.txt:{line_no}: duplicate entry for '{fname}'")
            continue
        sha_map[fname] = digest

    for fname in required_files:
        recorded = sha_map.get(fname)
        if recorded is None:
            errors.append(f"assets/SHA256SUMS.txt: missing required entry for '{fname}'")
        elif fname in disk_bytes:
            actual = hashlib.sha256(disk_bytes[fname]).hexdigest().lower()
            if actual != recorded:
                errors.append(
                    f"assets/SHA256SUMS.txt: digest mismatch for '{fname}' (recorded {recorded}, actual {actual})"
                )

    return errors


def verify_signed_manifest_pair(
    label: str,
    manifest_bytes: bytes | None,
    sig_text: str | None,
    pubkey_pem: str,
    *,
    expected_version: str | None = None,
    expected_build: str | None = None,
    min_version: str | None = None,
    require_mirrors: bool = False,
) -> list[str]:
    errors: list[str] = []
    feed_mod = load_publish_feed_module()
    if manifest_bytes is None:
        errors.append(f"{label}: manifest file missing")
        return errors
    if sig_text is None or not sig_text.strip():
        errors.append(f"{label}: detached .sig signature missing")
        return errors
    try:
        feed_mod.verify_bytes(manifest_bytes, sig_text, pubkey_pem)
    except Exception as exc:
        errors.append(f"{label}: cryptographic ECDSA P-256 signature verification failed: {exc}")
        return errors

    try:
        if require_mirrors:
            feed_mod.validate_mirrors_bytes(manifest_bytes, label)
        elif expected_version is not None or min_version is not None or expected_build is not None:
            actual_ver = feed_mod.read_manifest_version(manifest_bytes, label)
            if expected_version is not None:
                want_ver = feed_mod.parse_semver(expected_version)
                if actual_ver.normalized != want_ver.normalized:
                    errors.append(
                        f"{label}: manifest version '{actual_ver.normalized}' != expected '{want_ver.normalized}'"
                    )
            if expected_build is not None:
                build = json.loads(manifest_bytes).get("build")
                if build != expected_build:
                    errors.append(f"{label}: manifest build {build!r} != expected {expected_build!r}")
            if min_version is not None:
                floor_ver = feed_mod.parse_semver(min_version)
                if actual_ver < floor_ver:
                    errors.append(
                        f"{label}: manifest version '{actual_ver.normalized}' < expected minimum '{floor_ver.normalized}'"
                    )
    except Exception as exc:
        errors.append(f"{label}: manifest content check failed: {exc}")
    return errors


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

    win_ui_js_files = sorted(
        str(p.relative_to(ROOT)).replace("\\", "/")
        for p in (ROOT / "windows/ui").glob("*.js")
        if p.is_file()
    )
    expect(bool(win_ui_js_files), "No JavaScript files discovered under windows/ui/*.js")
    js_files = ["site/app.js", *win_ui_js_files]
    expect(bool(js_files), "No JavaScript files discovered for syntax checking")
    for js_file in js_files:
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

    # 4c. ECDSA P-256 update signing public key parity & release workflow fail-fast/lock checks
    errors.extend(check_update_signing_contract())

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
        "Lumen-macos-universal.dmg",
        "Lumen-macos-universal.zip",
        f"Lumen-{version}-win64-setup.exe",
        f"Lumen-{version}-win64-portable.zip",
        "lumen-update.json",
        "lumen-update.json.sig",
        "lumen-update-windows.json",
        "lumen-update-windows.json.sig",
        "SHA256SUMS.txt",
    }
    missing_assets = sorted(required_assets - asset_names)
    expect(not missing_assets, f"Release {tag} missing required assets: {missing_assets}")

    # 1b. Cryptographically verify detached .sig signatures on GitHub Release manifests
    feed_mod = load_publish_feed_module()
    with tempfile.TemporaryDirectory(prefix="lumen-post-release-verify-") as tmp:
        tdp = pathlib.Path(tmp)
        for manifest_name in ("lumen-update.json", "lumen-update-windows.json"):
            sig_name = f"{manifest_name}.sig"
            if manifest_name not in asset_names or sig_name not in asset_names:
                continue
            rc_m, out_m = run_cmd(
                ["gh", "release", "download", tag, "-p", manifest_name, "-D", str(tdp), "--clobber"]
            )
            rc_s, out_s = run_cmd(
                ["gh", "release", "download", tag, "-p", sig_name, "-D", str(tdp), "--clobber"]
            )
            m_bytes = (tdp / manifest_name).read_bytes() if rc_m == 0 and (tdp / manifest_name).is_file() else None
            s_text = (
                (tdp / sig_name).read_text(encoding="utf-8")
                if rc_s == 0 and (tdp / sig_name).is_file()
                else None
            )
            if rc_m != 0:
                errors.append(f"Failed to download {manifest_name} from {tag}: {out_m}")
            if rc_s != 0:
                errors.append(f"Failed to download {sig_name} from {tag}: {out_s}")
            if rc_m == 0 and rc_s == 0:
                errors.extend(
                    verify_signed_manifest_pair(
                        f"release:{tag}/{manifest_name}",
                        m_bytes,
                        s_text,
                        feed_mod.CONTRACT_SPKI_PEM,
                        expected_version=version,
                    )
                )

    # 1c. Cryptographically verify live update-feed branch manifests & .sig signatures
    def fetch_update_feed_bytes(filename: str) -> bytes | None:
        rc_f, out_f = run_cmd(
            ["gh", "api", f"repos/Surfire/Lumen/contents/{filename}?ref=update-feed", "--jq", ".content"]
        )
        if rc_f != 0 or not out_f.strip():
            return None
        try:
            return base64.b64decode(out_f)
        except Exception:
            return None

    feed_checks: list[tuple[str, bool, str | None]] = [
        ("macos-prerelease.json", False, version),
        ("windows-prerelease.json", False, version),
        ("mirrors.json", True, None),
    ]
    if not is_prerelease:
        feed_checks.extend(
            [
                ("macos-stable.json", False, version),
                ("windows-stable.json", False, version),
            ]
        )
    for fname, is_mirrors, floor_ver in feed_checks:
        f_bytes = fetch_update_feed_bytes(fname)
        sig_bytes = fetch_update_feed_bytes(f"{fname}.sig")
        sig_text = sig_bytes.decode("utf-8", errors="replace") if sig_bytes is not None else None
        errors.extend(
            verify_signed_manifest_pair(
                f"update-feed/{fname}",
                f_bytes,
                sig_text,
                feed_mod.CONTRACT_SPKI_PEM,
                min_version=floor_ver,
                require_mirrors=is_mirrors,
            )
        )

    # 2. Download SHA256SUMS.txt and verify Homebrew + Winget SHA-256 (GA only)
    rc, sums_text = run_cmd(["gh", "release", "download", tag, "-p", "SHA256SUMS.txt", "-O", "-"])
    expect(rc == 0, f"Failed to download SHA256SUMS.txt from {tag}: {sums_text}")
    sha_map: dict[str, str] = {}
    for line in sums_text.splitlines():
        parts = line.strip().split()
        if len(parts) == 2 and re.fullmatch(r"[0-9a-fA-F]{64}", parts[0]):
            sha_map[parts[1]] = parts[0].lower()

    if not is_prerelease:
        mac_zip_sha = sha_map.get("Lumen-macos-universal.zip", "")
        win_setup_sha = sha_map.get(f"Lumen-{version}-win64-setup.exe", "")
        expect(bool(mac_zip_sha), "SHA256SUMS.txt missing Lumen-macos-universal.zip")
        expect(bool(win_setup_sha), f"SHA256SUMS.txt missing Lumen-{version}-win64-setup.exe")

        # 2a. Surfire/homebrew-tap live cask
        rc, tap_b64 = run_cmd(["gh", "api", "repos/Surfire/homebrew-tap/contents/Casks/lumen.rb", "--jq", ".content"])
        if rc == 0:
            tap_rb = base64.b64decode(tap_b64).decode("utf-8")
            expect(f'version "{version}"' in tap_rb, f"Surfire/homebrew-tap Casks/lumen.rb is not at version {version}")
            expect("Lumen-macos-universal.zip" in tap_rb, "Surfire/homebrew-tap Casks/lumen.rb url does not reference Lumen-macos-universal.zip")
            expect("depends_on arch: :arm64" not in tap_rb, "Surfire/homebrew-tap Casks/lumen.rb still restricts depends_on arch: :arm64")
            if mac_zip_sha:
                expect(f'sha256 "{mac_zip_sha}"' in tap_rb, "Surfire/homebrew-tap Casks/lumen.rb sha256 mismatch")
        else:
            errors.append(f"Could not inspect Surfire/homebrew-tap: {tap_b64}")

        # 2b. In-repo Homebrew cask mirror
        repo_cask = read_text("packaging/homebrew/Casks/lumen.rb")
        expect(f'version "{version}"' in repo_cask, f"packaging/homebrew/Casks/lumen.rb is not at version {version}")
        expect("Lumen-macos-universal.zip" in repo_cask, "packaging/homebrew/Casks/lumen.rb url does not reference Lumen-macos-universal.zip")
        expect("depends_on arch: :arm64" not in repo_cask, "packaging/homebrew/Casks/lumen.rb still restricts depends_on arch: :arm64")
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


def run_self_test() -> int:
    feed_mod = load_publish_feed_module()

    # 1. Repository contract parity must pass cleanly.
    repo_errs = check_update_signing_contract()
    assert not repo_errs, f"Repository update signing contract check failed: {repo_errs}"

    # 2. Contract mismatch / force-push / missing fail-fast must be caught.
    bad_wf = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8").replace(
        "Refusing to publish unsigned update manifests", "skipping silently"
    )
    bad_errs = check_update_signing_contract(workflow_text=bad_wf)
    assert any("fail fast" in e for e in bad_errs), f"Expected fail-fast error, got {bad_errs}"

    bad_mac = (ROOT / "app/LauncherUpdater.swift").read_text(encoding="utf-8").replace(
        feed_mod.DEFAULT_EXPECTED_PUBKEY_B64, "A" * 88
    )
    mac_errs = check_update_signing_contract(mac_text=bad_mac)
    assert any("LauncherUpdater.swift pubkey mismatch" in e for e in mac_errs), f"Expected mac pubkey mismatch, got {mac_errs}"

    # 3. Ephemeral ECDSA P-256 signature verification matrix: missing sig, tampered/bad sig, valid sig.
    with tempfile.TemporaryDirectory(prefix="lumen-readiness-selftest-") as tmp:
        tdp = pathlib.Path(tmp)
        key_good = tdp / "good.pem"
        key_other = tdp / "other.pem"
        feed_mod._run_openssl(["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(key_good)])
        feed_mod._run_openssl(["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(key_other)])
        _, pub_good = feed_mod.derive_p256_pubkey(key_good)
        _, pub_other = feed_mod.derive_p256_pubkey(key_other)

        manifest = json.dumps({"version": "0.12.0", "build": "77"}).encode("utf-8") + b"\n"
        good_sig = feed_mod.sign_bytes(manifest, key_good, pub_good)
        other_sig = feed_mod.sign_bytes(manifest, key_other, pub_other)

        # 3a. Missing signature -> fails
        missing_errs = verify_signed_manifest_pair("missing-sig", manifest, None, pub_good, expected_version="0.12.0")
        assert any("signature missing" in e for e in missing_errs), f"Expected missing-sig failure, got {missing_errs}"

        # 3b. Tampered payload / wrong-key signature -> fails
        tampered = manifest.replace(b"0.12.0", b"0.12.1")
        tampered_errs = verify_signed_manifest_pair("tampered", tampered, good_sig, pub_good, expected_version="0.12.1")
        assert any("cryptographic ECDSA P-256" in e for e in tampered_errs), f"Expected tampered failure, got {tampered_errs}"
        wrong_key_errs = verify_signed_manifest_pair("wrong-key", manifest, other_sig, pub_good, expected_version="0.12.0")
        assert any("cryptographic ECDSA P-256" in e for e in wrong_key_errs), f"Expected wrong-key failure, got {wrong_key_errs}"

        # 3c. Good signature + matching version -> passes; version mismatch -> fails
        ok_errs = verify_signed_manifest_pair("good", manifest, good_sig, pub_good, expected_version="0.12.0")
        assert not ok_errs, f"Expected good signature to pass, got {ok_errs}"
        ver_errs = verify_signed_manifest_pair("bad-ver", manifest, good_sig, pub_good, expected_version="0.13.0")
        assert any("manifest version" in e for e in ver_errs), f"Expected version mismatch, got {ver_errs}"

    print("OK: check-release-readiness.py self-test passed (contract parity + missing/bad/good ECDSA P-256 cases).")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify Lumen release readiness and post-release sync.")
    parser.add_argument("--version", help="Expected semantic version (defaults to Cargo.toml package version)")
    parser.add_argument("--build", help="Expected numeric build number (optional)")
    parser.add_argument(
        "--assets-dir",
        help="Verify a local release assets directory (non-empty regular dual manifests + .sig against CONTRACT_SPKI_PEM, version match, and SHA256SUMS.txt)",
    )
    parser.add_argument(
        "--post-release",
        action="store_true",
        help="Also verify live GitHub Release assets, cryptographic .sig signatures, update-feed branch, Homebrew tap, Winget SHA-256, GitHub Pages, and GitHub Wiki sync",
    )
    parser.add_argument(
        "--self-test",
        action="store_true",
        help="Run local unit self-tests for update signing contract parity and missing/bad/good ECDSA P-256 verification",
    )
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    if args.assets_dir and args.post_release:
        print("ERROR: --assets-dir and --post-release cannot be used together", file=sys.stderr)
        return 2

    version = args.version or parse_cargo_pkg_version("Cargo.toml")
    if not SEMVER_RE.match(version):
        print(f"ERROR: invalid semantic version '{version}'", file=sys.stderr)
        return 2

    mode = "prerelease" if "-" in version else "GA"
    if args.assets_dir:
        errors = check_release_assets_dir(pathlib.Path(args.assets_dir), version, expected_build=args.build)
        if errors:
            print(f"FAIL: Lumen release assets check ({version}, {mode}) found {len(errors)} issue(s):", file=sys.stderr)
            for idx, err in enumerate(errors, 1):
                print(f"  {idx}. {err}", file=sys.stderr)
            return 1
        print(f"OK: Lumen release assets check passed ({version}, {mode}, assets-dir).")
        return 0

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
