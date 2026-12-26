#!/usr/bin/env python3
"""Atomically synchronize version and sha256 in a Homebrew Cask file (lumen.rb).

Usage:
  python3 -B scripts/sync-homebrew-cask.py --version 0.15.0 --sha256 <64-hex>
  python3 -B scripts/sync-homebrew-cask.py --version 0.15.0 --sums SHA256SUMS.txt --cask packaging/homebrew/Casks/lumen.rb
  python3 -B scripts/sync-homebrew-cask.py --self-test
"""

from __future__ import annotations

import argparse
import os
import pathlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
DEFAULT_CASK = ROOT / "packaging/homebrew/Casks/lumen.rb"
DEFAULT_ASSET = "Lumen-macos-universal.zip"
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?$")
SHA256_RE = re.compile(r"^[0-9a-fA-F]{64}$")
SUM_LINE_RE = re.compile(r"^([0-9a-fA-F]{64})\s+\*?(.+)$")


def normalize_version(raw: str) -> str:
    ver = raw.strip()
    if ver.startswith("v") and SEMVER_RE.match(ver[1:]):
        ver = ver[1:]
    if not SEMVER_RE.match(ver):
        raise ValueError(f"Invalid semantic version: {raw!r}")
    return ver


def normalize_sha256(raw: str) -> str:
    digest = raw.strip().lower()
    if not SHA256_RE.match(digest):
        raise ValueError(f"Invalid SHA-256 hex digest: {raw!r}")
    return digest


def parse_sha256_from_sums(sums_path: pathlib.Path, asset_name: str = DEFAULT_ASSET) -> str:
    if not sums_path.exists():
        raise FileNotFoundError(f"SHA256SUMS file does not exist: {sums_path}")
    st = os.lstat(sums_path)
    if not stat.S_ISREG(st.st_mode):
        raise ValueError(f"SHA256SUMS path must be a regular file: {sums_path}")

    found: str | None = None
    text = sums_path.read_text(encoding="utf-8")
    for line_no, line in enumerate(text.splitlines(), 1):
        stripped = line.strip()
        if not stripped:
            continue
        match = SUM_LINE_RE.match(stripped)
        if not match:
            raise ValueError(f"{sums_path}:{line_no}: malformed checksum line: {line!r}")
        digest, fname = match.group(1).lower(), match.group(2).strip()
        if fname == asset_name:
            if found is not None and found != digest:
                raise ValueError(f"{sums_path}:{line_no}: conflicting duplicate entries for {asset_name!r}")
            found = digest

    if found is None:
        raise ValueError(f"{sums_path}: entry for {asset_name!r} not found")
    return found


def render_updated_cask(text: str, version: str, sha256: str) -> str:
    ver = normalize_version(version)
    digest = normalize_sha256(sha256)

    updated, v_count = re.subn(
        r'^(\s*version\s+)"[^"]*"',
        rf'\g<1>"{ver}"',
        text,
        count=1,
        flags=re.MULTILINE,
    )
    updated, s_count = re.subn(
        r'^(\s*sha256\s+)"[^"]*"',
        rf'\g<1>"{digest}"',
        updated,
        count=1,
        flags=re.MULTILINE,
    )
    updated = updated.replace("Lumen-macos-arm64.zip", DEFAULT_ASSET)
    updated = re.sub(r"^\s*depends_on\s+arch:\s*:arm64\s*\n", "", updated, flags=re.MULTILINE)

    if v_count != 1 or s_count != 1:
        raise ValueError(
            f"Expected exactly 1 version and 1 sha256 stanza in cask (replaced version={v_count}, sha256={s_count})"
        )
    if DEFAULT_ASSET not in updated:
        raise ValueError(f"Cask URL does not reference {DEFAULT_ASSET}")
    return updated


def check_ruby_syntax(path: pathlib.Path) -> bool:
    ruby = shutil.which("ruby")
    if not ruby:
        return False
    proc = subprocess.run([ruby, "-c", str(path)], capture_output=True, text=True)
    if proc.returncode != 0:
        detail = ((proc.stdout or "") + "\n" + (proc.stderr or "")).strip()
        raise RuntimeError(f"ruby -c validation failed for {path}: {detail}")
    return True


def sync_cask_file(cask_path: pathlib.Path, version: str, sha256: str) -> tuple[str, str, bool]:
    if not cask_path.exists():
        raise FileNotFoundError(f"Cask file does not exist: {cask_path}")
    st = os.lstat(cask_path)
    if not stat.S_ISREG(st.st_mode):
        raise ValueError(f"Cask target must be a regular file (not a symlink or directory): {cask_path}")

    ver = normalize_version(version)
    digest = normalize_sha256(sha256)
    original = cask_path.read_text(encoding="utf-8")
    updated = render_updated_cask(original, ver, digest)
    mode = stat.S_IMODE(st.st_mode)

    fd, raw_tmp = tempfile.mkstemp(
        prefix=f".{cask_path.name}.",
        suffix=".tmp",
        dir=str(cask_path.parent),
    )
    tmp_path = pathlib.Path(raw_tmp)
    try:
        os.fchmod(fd, mode)
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as fh:
            fd = -1
            fh.write(updated)
            fh.flush()
            os.fsync(fh.fileno())
        ruby_checked = check_ruby_syntax(tmp_path)
        os.replace(tmp_path, cask_path)
    finally:
        if fd >= 0:
            os.close(fd)
        if tmp_path.exists():
            tmp_path.unlink(missing_ok=True)

    return ver, digest, ruby_checked


def run_self_test() -> int:
    template = DEFAULT_CASK.read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="lumen-cask-sync-selftest-") as tmp:
        tdp = pathlib.Path(tmp)
        cask = tdp / "lumen.rb"
        cask.write_text(template, encoding="utf-8")

        # 1. Direct --version + --sha256 update (including legacy arm64 migration & optional 'v' prefix).
        legacy = template.replace(DEFAULT_ASSET, "Lumen-macos-arm64.zip").replace(
            "  depends_on macos: :sonoma\n",
            "  depends_on macos: :sonoma\n  depends_on arch: :arm64\n",
        )
        cask.write_text(legacy, encoding="utf-8")
        sha_a = "a" * 64
        ver, digest, _ = sync_cask_file(cask, "v0.15.1", sha_a.upper())
        assert ver == "0.15.1", ver
        assert digest == sha_a, digest
        content_a = cask.read_text(encoding="utf-8")
        assert '  version "0.15.1"\n' in content_a, content_a
        assert f'  sha256 "{sha_a}"\n' in content_a, content_a
        assert DEFAULT_ASSET in content_a, content_a
        assert "depends_on arch: :arm64" not in content_a, content_a

        # 2. Update from SHA256SUMS.txt.
        sha_b = "0123456789abcdef" * 4
        sums = tdp / "SHA256SUMS.txt"
        sums.write_text(
            f"{'f' * 64}  Lumen-macos-universal.dmg\n"
            f"{sha_b}  {DEFAULT_ASSET}\n"
            f"{'e' * 64}  lumen-update.json\n",
            encoding="utf-8",
        )
        parsed_b = parse_sha256_from_sums(sums)
        assert parsed_b == sha_b, parsed_b
        sync_cask_file(cask, "0.16.0", parsed_b)
        content_b = cask.read_text(encoding="utf-8")
        assert '  version "0.16.0"\n' in content_b, content_b
        assert f'  sha256 "{sha_b}"\n' in content_b, content_b

        # 3. Validation failures leave the existing file completely untouched.
        for bad_ver, bad_sha in [("not-a-semver", sha_b), ("0.16.1", "xyz123")]:
            try:
                sync_cask_file(cask, bad_ver, bad_sha)
            except ValueError:
                pass
            else:
                raise AssertionError(f"Expected ValueError for ({bad_ver!r}, {bad_sha!r})")
        assert cask.read_text(encoding="utf-8") == content_b

        # Missing entry in SHA256SUMS.txt must fail cleanly.
        bad_sums = tdp / "BAD_SUMS.txt"
        bad_sums.write_text(f"{'f' * 64}  Lumen-macos-universal.dmg\n", encoding="utf-8")
        try:
            parse_sha256_from_sums(bad_sums)
        except ValueError as exc:
            assert DEFAULT_ASSET in str(exc)
        else:
            raise AssertionError("Expected ValueError when universal zip is absent from SHA256SUMS.txt")

        # Symlink target must be refused.
        link = tdp / "symlink.rb"
        link.symlink_to(cask)
        try:
            sync_cask_file(link, "0.16.1", sha_b)
        except ValueError:
            pass
        else:
            raise AssertionError("Expected ValueError for symlink cask target")

    print("OK: sync-homebrew-cask.py self-test passed.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Atomically update version and sha256 in Homebrew Cask lumen.rb.")
    parser.add_argument("--version", help="Release semantic version (e.g. 0.15.0)")
    digest_group = parser.add_mutually_exclusive_group()
    digest_group.add_argument("--sha256", help="Explicit 64-character hex SHA-256 of Lumen-macos-universal.zip")
    digest_group.add_argument("--sums", help="Path to SHA256SUMS.txt containing Lumen-macos-universal.zip")
    parser.add_argument(
        "--cask",
        default=str(DEFAULT_CASK),
        help="Path to Homebrew Cask file (default: packaging/homebrew/Casks/lumen.rb)",
    )
    parser.add_argument(
        "--asset",
        default=DEFAULT_ASSET,
        help=f"Asset filename in SHA256SUMS.txt when using --sums (default: {DEFAULT_ASSET})",
    )
    parser.add_argument("--self-test", action="store_true", help="Run isolated unit self-tests in a temporary directory")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    if not args.version or (not args.sha256 and not args.sums):
        parser.error("--version and either --sha256 or --sums are required (or pass --self-test)")

    try:
        cask_path = pathlib.Path(args.cask)
        sha256 = (
            parse_sha256_from_sums(pathlib.Path(args.sums), asset_name=args.asset)
            if args.sums
            else str(args.sha256)
        )
        ver, digest, ruby_checked = sync_cask_file(cask_path, args.version, sha256)
    except Exception as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1

    syntax_note = "ruby -c ok" if ruby_checked else "ruby not found; syntax check skipped"
    print(f"Updated {cask_path} -> v{ver} ({digest}, {syntax_note})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
