"""Process-group footprint, package size, and idle CPU measurements."""

from __future__ import annotations

from pathlib import Path
import platform
import re
import statistics
import subprocess
import time
from typing import Any

_FOOTPRINT_LINE_RE = re.compile(
    r"(?:phys_footprint|Physical footprint)\s*:\s*([0-9]+(?:\.[0-9]+)?)\s*([KMGB]?i?B?)?",
    re.IGNORECASE,
)

_UNIT_TO_MIB = {
    "": 1.0 / (1024.0 * 1024.0),
    "B": 1.0 / (1024.0 * 1024.0),
    "K": 1.0 / 1024.0,
    "KB": 1.0 / 1024.0,
    "KIB": 1.0 / 1024.0,
    "M": 1.0,
    "MB": 1.0,
    "MIB": 1.0,
    "G": 1024.0,
    "GB": 1024.0,
    "GIB": 1024.0,
}


def parse_footprint_output(text: str) -> float | None:
    """Sum physical footprint (MiB) across process blocks in macOS `footprint` output."""
    matches = _FOOTPRINT_LINE_RE.findall(text)
    if not matches:
        return None
    total_mib = 0.0
    for val_str, unit in matches:
        scale = _UNIT_TO_MIB.get(unit.upper(), 1.0)
        total_mib += float(val_str) * scale
    return round(total_mib, 2)


def parse_ps_output(text: str) -> list[dict[str, Any]]:
    """Parse `ps -axo pid=,ppid=,rss=,pcpu=,comm=` rows safely even with spaces in comm."""
    rows: list[dict[str, Any]] = []
    for raw in text.splitlines():
        line = raw.strip()
        if not line:
            continue
        parts = line.split(None, 4)
        if len(parts) < 5:
            continue
        try:
            pid = int(parts[0])
            ppid = int(parts[1])
            rss_kib = int(parts[2])
            cpu_pct = float(parts[3])
            comm = parts[4].strip()
        except ValueError:
            continue
        rows.append(
            {
                "pid": pid,
                "ppid": ppid,
                "rss_kib": rss_kib,
                "cpu_pct": cpu_pct,
                "comm": comm,
                "basename": Path(comm).name,
            }
        )
    return rows


def find_matching_processes(process_names: list[str] | tuple[str, ...]) -> list[dict[str, Any]]:
    """Return live processes matching any target executable basename or .app path."""
    res = subprocess.run(
        ["ps", "-axo", "pid=,ppid=,rss=,pcpu=,comm="],
        capture_output=True,
        text=True,
        timeout=5,
        check=False,
    )
    if res.returncode != 0:
        return []
    targets = {name.lower() for name in process_names}
    all_rows = parse_ps_output(res.stdout)
    matched: list[dict[str, Any]] = []
    matched_pids: set[int] = set()

    for row in all_rows:
        base_lower = row["basename"].lower()
        comm_lower = row["comm"].lower()
        is_direct = base_lower in targets or any(f"/{t}.app/" in comm_lower for t in targets)
        if is_direct:
            matched.append(row)
            matched_pids.add(row["pid"])

    # Include child helper processes spawned directly by matched launcher PIDs.
    changed = True
    while changed:
        changed = False
        for row in all_rows:
            if row["pid"] not in matched_pids and row["ppid"] in matched_pids:
                matched.append(row)
                matched_pids.add(row["pid"])
                changed = True
    return matched


def _measure_pids_footprint(pids: list[int], fallback_rss_kib: int) -> tuple[float | None, str]:
    if not pids:
        return None, "not_running"
    if platform.system() == "Darwin":
        try:
            res = subprocess.run(
                ["footprint", *[str(p) for p in pids]],
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            if res.returncode == 0:
                parsed = parse_footprint_output(res.stdout)
                if parsed is not None:
                    return parsed, "footprint"
        except Exception:
            pass
    return round(fallback_rss_kib / 1024.0, 2), "ps_rss_fallback"


def measure_process_group_footprint(process_names: list[str] | tuple[str, ...]) -> dict[str, Any]:
    """Measure target app process-group footprint AND separate Spotlight mds/mds_stores footprint."""
    app_procs = find_matching_processes(process_names)
    app_pids = [p["pid"] for p in app_procs]
    app_rss_kib = sum(p["rss_kib"] for p in app_procs)
    app_mib, app_method = _measure_pids_footprint(app_pids, app_rss_kib)

    mds_procs = find_matching_processes(("mds", "mds_stores"))
    mds_pids = [p["pid"] for p in mds_procs]
    mds_rss_kib = sum(p["rss_kib"] for p in mds_procs)
    mds_mib, mds_method = _measure_pids_footprint(mds_pids, mds_rss_kib)

    return {
        "app_footprint_mib": app_mib,
        "app_rss_mib": round(app_rss_kib / 1024.0, 2) if app_procs else None,
        "app_process_count": len(app_procs),
        "app_method": app_method,
        "shared_spotlight_mds_mib": mds_mib,
        "shared_spotlight_mds_rss_mib": round(mds_rss_kib / 1024.0, 2) if mds_procs else None,
        "shared_spotlight_mds_process_count": len(mds_procs),
        "shared_spotlight_mds_method": mds_method,
    }


def measure_package_sizes(app_path: Path | None, dmg_path: Path | None = None) -> dict[str, Any]:
    """Measure installed .app disk usage and optional .dmg size in decimal MB & bytes."""
    app_size_bytes: int | None = None
    if app_path is not None and app_path.exists():
        res = subprocess.run(
            ["du", "-sk", str(app_path)],
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        if res.returncode == 0 and res.stdout.strip():
            first_token = res.stdout.strip().split()[0]
            if first_token.isdigit():
                app_size_bytes = int(first_token) * 1024

    dmg_size_bytes: int | None = None
    if dmg_path is not None and dmg_path.expanduser().is_file():
        dmg_size_bytes = int(dmg_path.expanduser().stat().st_size)

    return {
        "app_size_bytes": app_size_bytes,
        "app_size_mb": round(app_size_bytes / 1_000_000.0, 2) if app_size_bytes is not None else None,
        "dmg_size_bytes": dmg_size_bytes,
        "dmg_size_mb": round(dmg_size_bytes / 1_000_000.0, 2) if dmg_size_bytes is not None else None,
    }


def measure_idle_cpu(
    process_names: list[str] | tuple[str, ...],
    duration_s: float = 60.0,
    interval_s: float = 1.0,
) -> dict[str, Any]:
    """Sample process-group steady-state idle %CPU over duration_s."""
    if duration_s <= 0:
        return {
            "mean_cpu_pct": None,
            "max_cpu_pct": None,
            "samples": 0,
            "duration_s": 0.0,
            "wakeups_per_s": None,
            "method": "skipped",
        }

    samples: list[float] = []
    start = time.monotonic()
    deadline = start + duration_s
    while True:
        procs = find_matching_processes(process_names)
        samples.append(round(sum(p["cpu_pct"] for p in procs), 3))
        now = time.monotonic()
        if now >= deadline:
            break
        time.sleep(min(interval_s, max(0.05, deadline - now)))

    return {
        "mean_cpu_pct": round(statistics.mean(samples), 3) if samples else None,
        "max_cpu_pct": round(max(samples), 3) if samples else None,
        "samples": len(samples),
        "duration_s": round(time.monotonic() - start, 2),
        "wakeups_per_s": None,
        "method": "ps_sample",
    }
