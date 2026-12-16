"""iCloud SF_DATALESS / st_blocks zero-hydration audit helpers."""

from __future__ import annotations

import os
from pathlib import Path
import platform
import re
import subprocess
from typing import Any

# macOS BSD file flag for cloud dataless placeholders (UF_DATALESS / SF_DATALESS).
SF_DATALESS = 0x40000000

_LS_LO_RE = re.compile(
    r"^(?P<mode>\S+)\s+\d+\s+\S+\s+\S+\s+(?P<flags>\S+)\s+(?P<size>\d+)\s+"
    r"(?P<month>\S+)\s+(?P<day>\d+)\s+(?P<time_or_year>\S+)\s+(?P<name>.+)$"
)


def parse_ls_lO_line(line: str) -> dict[str, Any] | None:
    """Parse one `ls -lO` output line into flags, size, and filename."""
    stripped = line.rstrip("\r\n")
    if not stripped or stripped.startswith("total "):
        return None
    match = _LS_LO_RE.match(stripped)
    if not match:
        return None
    flags_raw = match.group("flags")
    flags_list = [] if flags_raw == "-" else [f.strip() for f in flags_raw.split(",") if f.strip()]
    return {
        "name": match.group("name"),
        "mode": match.group("mode"),
        "flags": flags_list,
        "dataless": "dataless" in flags_list,
        "size": int(match.group("size")),
    }


def parse_ls_lO_output(output: str) -> dict[str, dict[str, Any]]:
    """Parse multi-line `ls -lO` output keyed by filename."""
    parsed: dict[str, dict[str, Any]] = {}
    for line in output.splitlines():
        item = parse_ls_lO_line(line)
        if item is not None:
            parsed[item["name"]] = item
    return parsed


def snapshot_icloud_dir(icloud_dir: Path) -> list[dict[str, Any]]:
    """Capture lstat() + `ls -lO` metadata without opening or hydrating file contents."""
    icloud_dir = icloud_dir.resolve()
    if not icloud_dir.is_dir():
        raise FileNotFoundError(f"iCloud directory does not exist: {icloud_dir}")

    records: list[dict[str, Any]] = []
    ls_cache: dict[Path, dict[str, dict[str, Any]]] = {}

    def get_ls_map(parent: Path) -> dict[str, dict[str, Any]]:
        if parent in ls_cache:
            return ls_cache[parent]
        if platform.system() != "Darwin":
            ls_cache[parent] = {}
            return ls_cache[parent]
        try:
            res = subprocess.run(
                ["ls", "-lO", str(parent)],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            ls_cache[parent] = parse_ls_lO_output(res.stdout) if res.returncode == 0 else {}
        except Exception:
            ls_cache[parent] = {}
        return ls_cache[parent]

    for root, dirs, files in os.walk(icloud_dir, followlinks=False):
        dirs.sort()
        files.sort()
        root_path = Path(root)
        ls_map = get_ls_map(root_path)
        for fname in files:
            fpath = root_path / fname
            st = os.lstat(fpath)
            st_flags = int(getattr(st, "st_flags", 0))
            st_blocks = int(getattr(st, "st_blocks", 0))
            ls_entry = ls_map.get(fname, {})
            is_dataless = bool(st_flags & SF_DATALESS) or bool(ls_entry.get("dataless", False))
            records.append(
                {
                    "relpath": fpath.relative_to(icloud_dir).as_posix(),
                    "st_flags": st_flags,
                    "st_size": int(st.st_size),
                    "st_blocks": st_blocks,
                    "ls_flags": ls_entry.get("flags", []),
                    "dataless": is_dataless,
                }
            )
    return records


def evaluate_hydration_audit(
    before: list[dict[str, Any]],
    after: list[dict[str, Any]],
) -> dict[str, Any]:
    """Compare pre/post snapshots for any iCloud SF_DATALESS hydration."""
    after_by_rel = {item["relpath"]: item for item in after}
    before_dataless = [item for item in before if item.get("dataless")]
    checked_count = len(before_dataless)

    if checked_count == 0:
        return {
            "status": "not_tested",
            "verdict": "NOT TESTED (no dataless files)",
            "checked_dataless_count": 0,
            "hydrated_files": [],
        }

    hydrated: list[dict[str, Any]] = []
    for prev in before_dataless:
        rel = prev["relpath"]
        curr = after_by_rel.get(rel)
        if curr is None:
            hydrated.append(
                {
                    "relpath": rel,
                    "reason": "missing_after_run",
                    "before_blocks": prev.get("st_blocks"),
                    "after_blocks": None,
                }
            )
            continue

        lost_dataless = not bool(curr.get("dataless"))
        blocks_grew = int(curr.get("st_blocks", 0)) > int(prev.get("st_blocks", 0))
        if lost_dataless or blocks_grew:
            reasons = []
            if lost_dataless:
                reasons.append("dataless_flag_cleared")
            if blocks_grew:
                reasons.append("st_blocks_increased")
            hydrated.append(
                {
                    "relpath": rel,
                    "reason": ",".join(reasons),
                    "before_blocks": prev.get("st_blocks"),
                    "after_blocks": curr.get("st_blocks"),
                    "before_dataless": bool(prev.get("dataless")),
                    "after_dataless": bool(curr.get("dataless")),
                }
            )

    if hydrated:
        return {
            "status": "FAIL",
            "verdict": "FAIL (Hydrated)",
            "checked_dataless_count": checked_count,
            "hydrated_files": hydrated,
        }
    return {
        "status": "PASS",
        "verdict": "PASS",
        "checked_dataless_count": checked_count,
        "hydrated_files": [],
    }
