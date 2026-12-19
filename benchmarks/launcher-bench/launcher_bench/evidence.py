"""Evidence sanitization, machine environment capture, and SHA-256 verification."""

from __future__ import annotations

import getpass
import hashlib
import os
from pathlib import Path
import platform
import re
import socket
import subprocess
import sys
from typing import Any

from . import __version__
from .profiles import CANONICAL_TOOL_ORDER, TOOL_PROFILES, read_app_metadata, resolve_installed_app

_USERS_RE = re.compile(r"(/Users/)(?!(?:<redacted>|Shared)(?:/|$))([^/\s\"']+)")
_HOME_RE = re.compile(r"(/home/)(?!(?:<redacted>)(?:/|$))([^/\s\"']+)")
_WIN_USERS_RE = re.compile(
    r"([A-Za-z]:[/\\]Users[/\\])(?!(?:<redacted>|Public|Default|Default User|All Users)(?:[/\\]|$))([^/\\\s\"']+)",
    re.IGNORECASE,
)


def sanitize_text(text: str, username: str | None = None, hostname: str | None = None) -> str:
    """Redact local usernames and optional hostname from macOS/Linux/Windows paths and text."""
    out = _USERS_RE.sub(r"\1<redacted>", text)
    out = _HOME_RE.sub(r"\1<redacted>", out)
    out = _WIN_USERS_RE.sub(r"\1<redacted>", out)
    active_user = username or os.environ.get("USER") or os.environ.get("USERNAME") or getpass.getuser()
    if active_user and active_user not in {"root", "<redacted>", "Shared", "Public", "Default"}:
        out = out.replace(f"/Users/{active_user}", "/Users/<redacted>")
        out = out.replace(f"/home/{active_user}", "/home/<redacted>")
        out = re.sub(
            rf"([A-Za-z]:[/\\]Users[/\\]){re.escape(active_user)}(?=[/\\\s\"']|$)",
            r"\1<redacted>",
            out,
            flags=re.IGNORECASE,
        )
    if hostname:
        out = out.replace(hostname, "<host>")
    return out


def sanitize_obj(obj: Any, username: str | None = None, hostname: str | None = None) -> Any:
    """Recursively sanitize strings inside dicts/lists/tuples."""
    if isinstance(obj, str):
        return sanitize_text(obj, username=username, hostname=hostname)
    if isinstance(obj, Path):
        return sanitize_text(str(obj), username=username, hostname=hostname)
    if isinstance(obj, list):
        return [sanitize_obj(item, username=username, hostname=hostname) for item in obj]
    if isinstance(obj, tuple):
        return [sanitize_obj(item, username=username, hostname=hostname) for item in obj]
    if isinstance(obj, dict):
        return {
            sanitize_text(str(k), username=username, hostname=hostname): sanitize_obj(
                v, username=username, hostname=hostname
            )
            for k, v in obj.items()
        }
    return obj


def _run_quiet(cmd: list[str], cwd: Path | None = None) -> str | None:
    try:
        res = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=5, check=False)
        if res.returncode == 0:
            return res.stdout.strip()
    except Exception:
        return None
    return None


def _read_power_source() -> str:
    if platform.system() != "Darwin":
        return "unknown"
    out = _run_quiet(["pmset", "-g", "batt"])
    if not out:
        return "unknown"
    first = out.splitlines()[0] if out.splitlines() else ""
    if "AC Power" in first:
        return "AC Power"
    if "Battery Power" in first:
        return "Battery Power"
    return first or "unknown"


def collect_environment(
    tool_ids: list[str] | tuple[str, ...] | None = None,
    app_overrides: dict[str, Path] | None = None,
    repo_root: Path | None = None,
) -> dict[str, Any]:
    """Collect sanitized hardware, OS, power, and installed launcher metadata."""
    system = platform.system()
    os_product = _run_quiet(["sw_vers", "-productName"]) if system == "Darwin" else system
    os_version = _run_quiet(["sw_vers", "-productVersion"]) if system == "Darwin" else platform.release()
    os_build = _run_quiet(["sw_vers", "-buildVersion"]) if system == "Darwin" else None
    cpu_brand = (
        _run_quiet(["sysctl", "-n", "machdep.cpu.brand_string"])
        if system == "Darwin"
        else platform.processor()
    )
    mem_raw = _run_quiet(["sysctl", "-n", "hw.memsize"]) if system == "Darwin" else None
    mem_bytes = int(mem_raw) if mem_raw and mem_raw.isdigit() else 0
    mem_gib = round(mem_bytes / (1024**3), 2) if mem_bytes else None

    git_commit = _run_quiet(["git", "rev-parse", "HEAD"], cwd=repo_root)
    swift_ver = _run_quiet(["swiftc", "--version"])
    ffmpeg_ver = _run_quiet(["ffmpeg", "-version"])
    ffmpeg_line = ffmpeg_ver.splitlines()[0] if ffmpeg_ver else None

    selected_tools = list(tool_ids or CANONICAL_TOOL_ORDER)
    tools_info: dict[str, Any] = {}
    for tool_id in selected_tools:
        profile = TOOL_PROFILES.get(tool_id)
        if profile is None:
            continue
        override = app_overrides.get(tool_id) if app_overrides else None
        app_path = resolve_installed_app(profile, explicit_app_path=override)
        meta = read_app_metadata(app_path)
        tools_info[tool_id] = {
            "display_name": profile.display_name,
            "app_path": sanitize_text(str(app_path)) if app_path else None,
            **meta,
        }

    hostname = socket.gethostname()
    env_doc = {
        "harness_version": __version__,
        "platform": {
            "system": system,
            "product_name": os_product,
            "os_version": os_version,
            "os_build": os_build,
            "arch": platform.machine(),
            "cpu_brand": cpu_brand,
            "physical_memory_bytes": mem_bytes or None,
            "physical_memory_gib": mem_gib,
            "power_source": _read_power_source(),
        },
        "toolchain": {
            "python_version": sys.version.split()[0],
            "swift_version": swift_ver.splitlines()[0] if swift_ver else None,
            "ffmpeg_version": ffmpeg_line,
        },
        "repo_commit": git_commit,
        "tools": tools_info,
    }
    return sanitize_obj(env_doc, hostname=hostname)


def sha256_file(path: Path) -> str:
    """Compute SHA-256 hex digest of a file in 1 MiB chunks."""
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        while True:
            chunk = fh.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
    return digest.hexdigest()


def write_sha256sums(root_dir: Path, files: list[Path], out_file: Path) -> dict[str, str]:
    """Write canonical sorted SHA256SUMS.txt covering existing files under root_dir."""
    root_dir = root_dir.resolve()
    entries: list[tuple[str, str]] = []
    seen: set[str] = set()
    for path in files:
        resolved = path.resolve()
        if not resolved.is_file():
            continue
        try:
            rel = resolved.relative_to(root_dir).as_posix()
        except ValueError:
            rel = resolved.name
        if rel in seen:
            continue
        seen.add(rel)
        entries.append((rel, sha256_file(resolved)))

    entries.sort(key=lambda item: item[0])
    out_file.parent.mkdir(parents=True, exist_ok=True)
    lines = [f"{digest}  {rel}\n" for rel, digest in entries]
    out_file.write_text("".join(lines), encoding="utf-8")
    return {rel: digest for rel, digest in entries}


def verify_sha256sums(root_dir: Path, sums_file: Path) -> tuple[bool, list[str]]:
    """Verify SHA256SUMS.txt entries against files on disk."""
    root_dir = root_dir.resolve()
    failures: list[str] = []
    if not sums_file.is_file():
        return False, [f"Missing checksum file: {sums_file}"]
    for raw_line in sums_file.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line:
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            failures.append(f"Malformed checksum line: {raw_line}")
            continue
        expected_digest, rel = parts[0].lower(), parts[1].lstrip("*")
        target = root_dir / rel
        if not target.is_file():
            failures.append(f"Missing artifact: {rel}")
            continue
        actual_digest = sha256_file(target)
        if actual_digest != expected_digest:
            failures.append(f"Digest mismatch for {rel}: expected {expected_digest}, got {actual_digest}")
    return len(failures) == 0, failures
