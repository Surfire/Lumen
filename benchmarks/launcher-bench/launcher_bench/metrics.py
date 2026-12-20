"""Process-group footprint, package size, and idle CPU measurements."""

from __future__ import annotations

from pathlib import Path
import platform
import re
import statistics
import subprocess
import time
from typing import Any

_SUMMARY_FOOTPRINT_RE = re.compile(
    r"Summary Footprint:\s*([0-9]+(?:\.[0-9]+)?)\s*([KMGB]?i?B?)?",
    re.IGNORECASE,
)
_FOOTPRINT_HEADER_RE = re.compile(
    r"^[^\n=]+\[(\d+)\]:[^\n]*$",
    re.MULTILINE,
)
_FOOTPRINT_SUMMARY_BOUNDARY_RE = re.compile(r"^Summary Footprint:", re.MULTILINE | re.IGNORECASE)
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


def _to_mib(val_str: str, unit: str) -> float:
    return float(val_str) * _UNIT_TO_MIB.get(unit.upper(), 1.0)


def parse_footprint_output(text: str) -> float | None:
    """Parse deduplicated multi-PID Summary Footprint or sum per-PID physical footprints (MiB)."""
    summary_matches = _SUMMARY_FOOTPRINT_RE.findall(text)
    if summary_matches:
        val_str, unit = summary_matches[-1]
        return round(_to_mib(val_str, unit), 2)

    matches = _FOOTPRINT_LINE_RE.findall(text)
    if not matches:
        return None
    total_mib = sum(_to_mib(val_str, unit) for val_str, unit in matches)
    return round(total_mib, 2)


def parse_footprint_by_pid(text: str) -> dict[int, float]:
    """Extract per-PID physical footprint (MiB) from macOS `footprint` output sections."""
    result: dict[int, float] = {}
    headers = list(_FOOTPRINT_HEADER_RE.finditer(text))
    summary_match = _FOOTPRINT_SUMMARY_BOUNDARY_RE.search(text)
    end_limit = summary_match.start() if summary_match else len(text)
    for idx, hdr in enumerate(headers):
        start = hdr.end()
        end = headers[idx + 1].start() if idx + 1 < len(headers) else end_limit
        if start >= end:
            continue
        body = text[start:end]
        match = _FOOTPRINT_LINE_RE.search(body)
        if match:
            result[int(hdr.group(1))] = round(_to_mib(match.group(1), match.group(2)), 2)
    return result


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


def match_processes_from_rows(
    all_rows: list[dict[str, Any]],
    process_names: list[str] | tuple[str, ...],
    helper_process_prefixes: list[str] | tuple[str, ...] = (),
) -> list[dict[str, Any]]:
    """Match target launcher main and helper/Electron processes from parsed `ps` rows."""
    targets = {name.lower() for name in process_names}
    helper_prefixes = tuple(prefix.lower() for prefix in helper_process_prefixes if prefix)
    matched: list[dict[str, Any]] = []
    matched_pids: set[int] = set()

    for row in all_rows:
        base_lower = row["basename"].lower()
        comm_lower = row["comm"].lower()
        is_nested_helper_path = ".app/contents/frameworks/" in comm_lower or ".app/contents/helpers/" in comm_lower
        in_app_bundle = any(f"/{t}.app/" in comm_lower for t in targets)
        matches_helper_prefix = any(base_lower.startswith(p) for p in helper_prefixes)

        if base_lower in targets and not is_nested_helper_path:
            role = "main"
        elif in_app_bundle or matches_helper_prefix:
            role = "helper"
        else:
            continue

        annotated = dict(row)
        annotated["role"] = role
        matched.append(annotated)
        matched_pids.add(row["pid"])

    # Include child helper processes spawned directly or transitively by matched launcher PIDs.
    changed = True
    while changed:
        changed = False
        for row in all_rows:
            if row["pid"] not in matched_pids and row["ppid"] in matched_pids:
                annotated = dict(row)
                annotated["role"] = "helper"
                matched.append(annotated)
                matched_pids.add(row["pid"])
                changed = True
    return matched


def find_matching_processes(
    process_names: list[str] | tuple[str, ...],
    helper_process_prefixes: list[str] | tuple[str, ...] = (),
) -> list[dict[str, Any]]:
    """Return live processes matching any target executable basename, .app path, or helper prefix."""
    res = subprocess.run(
        ["ps", "-axo", "pid=,ppid=,rss=,pcpu=,comm="],
        capture_output=True,
        text=True,
        timeout=5,
        check=False,
    )
    if res.returncode != 0:
        return []
    all_rows = parse_ps_output(res.stdout)
    return match_processes_from_rows(
        all_rows,
        process_names=process_names,
        helper_process_prefixes=helper_process_prefixes,
    )


def _measure_pids_footprint(pids: list[int], fallback_rss_kib: int) -> tuple[float | None, str, dict[int, float]]:
    if not pids:
        return None, "not_running", {}
    if platform.system() == "Darwin":
        try:
            res = subprocess.run(
                ["footprint", "--noCategories", *[str(p) for p in pids]],
                capture_output=True,
                text=True,
                timeout=15,
                check=False,
            )
            if res.returncode == 0:
                parsed = parse_footprint_output(res.stdout)
                if parsed is not None:
                    return parsed, "footprint", parse_footprint_by_pid(res.stdout)
        except Exception:
            pass
    return round(fallback_rss_kib / 1024.0, 2), "ps_rss_fallback", {}


def summarize_process_group_memory(
    app_procs: list[dict[str, Any]],
    mds_procs: list[dict[str, Any]],
    app_mib: float | None,
    app_method: str,
    mds_mib: float | None,
    mds_method: str,
    per_pid_footprint_mib: dict[int, float] | None = None,
) -> dict[str, Any]:
    """Summarize main + helper/Electron process-group memory separately from shared mds."""
    fp_map = per_pid_footprint_mib or {}
    main_procs = [p for p in app_procs if p.get("role", "main") == "main"]
    helper_procs = [p for p in app_procs if p.get("role") == "helper"]
    app_rss_kib = sum(p["rss_kib"] for p in app_procs)
    main_rss_kib = sum(p["rss_kib"] for p in main_procs)
    helper_rss_kib = sum(p["rss_kib"] for p in helper_procs)
    mds_rss_kib = sum(p["rss_kib"] for p in mds_procs)

    process_details = [
        {
            "pid": p["pid"],
            "ppid": p["ppid"],
            "basename": p["basename"],
            "role": p.get("role", "main"),
            "rss_mib": round(p["rss_kib"] / 1024.0, 2),
            "footprint_mib": fp_map.get(p["pid"]),
            "cpu_pct": p["cpu_pct"],
        }
        for p in app_procs
    ]

    return {
        "app_footprint_mib": app_mib,
        "app_rss_mib": round(app_rss_kib / 1024.0, 2) if app_procs else None,
        "app_main_rss_mib": round(main_rss_kib / 1024.0, 2) if main_procs else (0.0 if app_procs else None),
        "app_helper_rss_mib": round(helper_rss_kib / 1024.0, 2) if helper_procs else (0.0 if app_procs else None),
        "app_process_count": len(app_procs),
        "app_main_process_count": len(main_procs),
        "app_helper_process_count": len(helper_procs),
        "app_method": app_method,
        "app_processes": process_details,
        "shared_spotlight_mds_mib": mds_mib,
        "shared_spotlight_mds_rss_mib": round(mds_rss_kib / 1024.0, 2) if mds_procs else None,
        "shared_spotlight_mds_process_count": len(mds_procs),
        "shared_spotlight_mds_method": mds_method,
    }


def measure_process_group_footprint(
    process_names: list[str] | tuple[str, ...],
    helper_process_prefixes: list[str] | tuple[str, ...] = (),
) -> dict[str, Any]:
    """Measure target app process-group footprint AND separate Spotlight mds/mds_stores footprint."""
    app_procs = find_matching_processes(process_names, helper_process_prefixes=helper_process_prefixes)
    app_pids = [p["pid"] for p in app_procs]
    app_rss_kib = sum(p["rss_kib"] for p in app_procs)
    app_mib, app_method, app_per_pid = _measure_pids_footprint(app_pids, app_rss_kib)

    mds_procs = find_matching_processes(("mds", "mds_stores"))
    mds_pids = [p["pid"] for p in mds_procs]
    mds_rss_kib = sum(p["rss_kib"] for p in mds_procs)
    mds_mib, mds_method, _ = _measure_pids_footprint(mds_pids, mds_rss_kib)

    return summarize_process_group_memory(
        app_procs=app_procs,
        mds_procs=mds_procs,
        app_mib=app_mib,
        app_method=app_method,
        mds_mib=mds_mib,
        mds_method=mds_method,
        per_pid_footprint_mib=app_per_pid,
    )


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
    helper_process_prefixes: list[str] | tuple[str, ...] = (),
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
        procs = find_matching_processes(process_names, helper_process_prefixes=helper_process_prefixes)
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
