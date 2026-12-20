"""Windows Private Working Set RAM, helper attribution, idle CPU, and package size metrics."""

from __future__ import annotations

import os
from pathlib import Path
import re
import statistics
from typing import Any

from launcher_bench.evidence import sanitize_text

from .profiles import WinToolProfile

_USER_DATA_DIR_RE = re.compile(r"--user-data-dir(?:=|\s+)(?:\"([^\"]+)\"|'([^']+)'|(\S+))", re.IGNORECASE)
_SVC_FLAG_RE = re.compile(r"(?:^|\s)-(?:svc|service)(?:\s|$)", re.IGNORECASE)


def _strip_exe_stem(name: str) -> str:
    base = name.replace("\\", "/").rsplit("/", 1)[-1].strip().lower()
    if base.endswith(".exe"):
        return base[:-4]
    return base


def _norm_win_path(path_str: str) -> str:
    return path_str.replace("/", "\\").rstrip("\\").lower()


def _extract_install_root(exe_path: str) -> str:
    """Return normalized install directory (stepping up out of Squirrel app-x.y.z if present)."""
    norm = _norm_win_path(exe_path)
    if "\\" not in norm:
        return ""
    parent = norm.rsplit("\\", 1)[0]
    leaf = parent.rsplit("\\", 1)[-1]
    if leaf.startswith("app-") and "\\" in parent:
        return parent.rsplit("\\", 1)[0]
    return parent


def _extract_user_data_dir(command_line: str) -> str:
    match = _USER_DATA_DIR_RE.search(command_line or "")
    if not match:
        return ""
    return (match.group(1) or match.group(2) or match.group(3) or "").lower()


def _is_everything_service(row: dict[str, Any]) -> bool:
    session_id = row.get("session_id")
    cmdline = str(row.get("command_line") or "")
    if _SVC_FLAG_RE.search(cmdline):
        return True
    try:
        if session_id is not None and int(session_id) == 0:
            return True
    except (TypeError, ValueError):
        pass
    return False


def _row_mem_bytes(row: dict[str, Any]) -> tuple[int, bool]:
    """Return (bytes, used_private_working_set)."""
    priv = row.get("private_working_set_bytes")
    if priv is not None:
        try:
            return max(0, int(priv)), True
        except (TypeError, ValueError):
            pass
    ws = row.get("working_set_bytes")
    try:
        return max(0, int(ws or 0)), False
    except (TypeError, ValueError):
        return 0, False


def _to_mib(num_bytes: int) -> float:
    return round(num_bytes / (1024.0 * 1024.0), 2)


def classify_and_sum_windows_processes(
    profile: WinToolProfile,
    process_rows: list[dict[str, Any]],
) -> dict[str, Any]:
    """Attribute main, helper, and shared backend Windows processes transparently."""
    main_names = {n.lower() for n in profile.main_process_names}
    helper_names = {n.lower() for n in profile.helper_process_names}
    companion_names = {n.lower() for n in profile.companion_runner_names}
    service_names = {n.lower() for n in profile.service_process_names}

    role_by_pid: dict[int, str] = {}
    install_roots: set[str] = set()
    rows_by_pid: dict[int, dict[str, Any]] = {}
    for row in process_rows:
        try:
            pid = int(row["pid"])
        except (KeyError, TypeError, ValueError):
            continue
        rows_by_pid[pid] = row

    # Pass 1: Direct main processes (and Everything Service split).
    for pid, row in rows_by_pid.items():
        stem = _strip_exe_stem(str(row.get("name") or row.get("executable_path") or ""))
        exe_norm = _norm_win_path(str(row.get("executable_path") or ""))
        if stem in main_names:
            if profile.tool_id == "everything":
                # Do not conflate another launcher's bundled Everything plugin instance (e.g. FlowLauncher)
                # with standalone Voidtools Everything.
                if "\\flowlauncher\\" in exe_norm:
                    continue
                if _is_everything_service(row):
                    role_by_pid[pid] = "helper"
                    continue
            role_by_pid[pid] = "main"
            root = _extract_install_root(str(row.get("executable_path") or ""))
            if root:
                install_roots.add(root)
        elif profile.tool_id == "everything" and stem in service_names and _is_everything_service(row):
            if "\\flowlauncher\\" in exe_norm:
                continue
            role_by_pid[pid] = "helper"

    # Pass 2: Companion runner (PowerToys.exe for PowerToys Run) and FlowLauncher install-dir helpers.
    for pid, row in rows_by_pid.items():
        if pid in role_by_pid:
            continue
        stem = _strip_exe_stem(str(row.get("name") or row.get("executable_path") or ""))
        exe_norm = _norm_win_path(str(row.get("executable_path") or ""))
        if companion_names and stem in companion_names:
            role_by_pid[pid] = "helper"
            continue
        if profile.tool_id == "flow-launcher":
            if any(exe_norm.startswith(root + "\\") for root in install_roots):
                role_by_pid[pid] = "helper"
                continue
            if "\\flowlauncher\\" in exe_norm:
                role_by_pid[pid] = "helper"
                continue

    # Pass 3: Transitive child descendants of matched main/helper PIDs.
    # For PowerToys Run, do NOT sweep unrelated PowerToys.<OtherModule>.exe siblings spawned by PowerToys.exe.
    unrelated_powertoys_modules: list[str] = []
    if profile.tool_id == "powertoys-run":
        for row in rows_by_pid.values():
            stem = _strip_exe_stem(str(row.get("name") or row.get("executable_path") or ""))
            if stem.startswith("powertoys.") and stem not in main_names:
                name = str(row.get("name") or stem)
                if name not in unrelated_powertoys_modules:
                    unrelated_powertoys_modules.append(name)
        unrelated_powertoys_modules.sort()

    changed = True
    while changed:
        changed = False
        for pid, row in rows_by_pid.items():
            if pid in role_by_pid:
                continue
            try:
                ppid = int(row.get("ppid", -1))
            except (TypeError, ValueError):
                continue
            if ppid not in role_by_pid:
                continue
            stem = _strip_exe_stem(str(row.get("name") or row.get("executable_path") or ""))
            if profile.tool_id == "powertoys-run":
                parent_stem = _strip_exe_stem(
                    str(rows_by_pid[ppid].get("name") or rows_by_pid[ppid].get("executable_path") or "")
                )
                # Only descend from PowerLauncher itself, not from PowerToys.exe into FancyZones/ColorPicker/etc.
                if parent_stem in companion_names and stem not in main_names:
                    continue
            role_by_pid[pid] = "helper"
            changed = True

    # Pass 4: Lumen-owned WebView2 helpers matched strictly by user-data-dir (never unrelated Edge/WebView2).
    if profile.tool_id == "lumen-win" and "msedgewebview2" in helper_names:
        for pid, row in rows_by_pid.items():
            if pid in role_by_pid:
                continue
            stem = _strip_exe_stem(str(row.get("name") or row.get("executable_path") or ""))
            if stem == "msedgewebview2":
                udd = _extract_user_data_dir(str(row.get("command_line") or ""))
                if "lumen" in udd:
                    role_by_pid[pid] = "helper"
        # Include descendants of those matched WebView2 brokers as well.
        changed = True
        while changed:
            changed = False
            for pid, row in rows_by_pid.items():
                if pid in role_by_pid:
                    continue
                try:
                    ppid = int(row.get("ppid", -1))
                except (TypeError, ValueError):
                    continue
                if ppid in role_by_pid:
                    role_by_pid[pid] = "helper"
                    changed = True

    main_priv_bytes = 0
    helper_priv_bytes = 0
    total_ws_bytes = 0
    main_count = 0
    helper_count = 0
    any_row = False
    all_private = True
    details: list[dict[str, Any]] = []

    for pid in sorted(role_by_pid.keys()):
        row = rows_by_pid[pid]
        role = role_by_pid[pid]
        mem_bytes, used_priv = _row_mem_bytes(row)
        ws_bytes = max(0, int(row.get("working_set_bytes") or mem_bytes))
        cpu_pct = float(row.get("cpu_pct") or 0.0)
        any_row = True
        if not used_priv:
            all_private = False
        total_ws_bytes += ws_bytes
        if role == "main":
            main_count += 1
            main_priv_bytes += mem_bytes
        else:
            helper_count += 1
            helper_priv_bytes += mem_bytes

        details.append(
            {
                "pid": pid,
                "ppid": int(row.get("ppid", 0)),
                "name": sanitize_text(str(row.get("name") or "")),
                "role": role,
                "private_working_set_mib": _to_mib(mem_bytes),
                "working_set_mib": _to_mib(ws_bytes),
                "cpu_pct": round(cpu_pct, 3),
            }
        )

    # Separate shared Windows Search indexer and external Everything backend (never double-counted).
    search_indexer_bytes = 0
    search_indexer_seen = False
    ext_everything_bytes = 0
    ext_everything_seen = False

    for pid, row in rows_by_pid.items():
        if pid in role_by_pid:
            continue
        stem = _strip_exe_stem(str(row.get("name") or row.get("executable_path") or ""))
        if stem == "searchindexer":
            mem_bytes, _ = _row_mem_bytes(row)
            search_indexer_bytes += mem_bytes
            search_indexer_seen = True
        elif profile.tool_id != "everything" and stem in {"everything", "everything64"}:
            mem_bytes, _ = _row_mem_bytes(row)
            ext_everything_bytes += mem_bytes
            ext_everything_seen = True

    if not any_row:
        return {
            "main_working_set_mib": None,
            "helper_working_set_mib": None,
            "total_private_working_set_mib": None,
            "total_working_set_mib": None,
            "process_count": 0,
            "main_process_count": 0,
            "helper_process_count": 0,
            "memory_method": "not_running",
            "processes": [],
            "shared_windows_search_mib": _to_mib(search_indexer_bytes) if search_indexer_seen else None,
            "shared_external_everything_mib": _to_mib(ext_everything_bytes) if ext_everything_seen else None,
            "unrelated_powertoys_modules": unrelated_powertoys_modules,
            "total_cpu_pct": 0.0,
        }

    main_mib = _to_mib(main_priv_bytes)
    helper_mib = _to_mib(helper_priv_bytes)
    total_priv_mib = _to_mib(main_priv_bytes + helper_priv_bytes)
    return {
        "main_working_set_mib": main_mib,
        "helper_working_set_mib": helper_mib,
        "total_private_working_set_mib": total_priv_mib,
        "total_working_set_mib": _to_mib(total_ws_bytes),
        "process_count": main_count + helper_count,
        "main_process_count": main_count,
        "helper_process_count": helper_count,
        "memory_method": "win32_private_working_set" if all_private else "working_set_fallback",
        "processes": details,
        "shared_windows_search_mib": _to_mib(search_indexer_bytes) if search_indexer_seen else None,
        "shared_external_everything_mib": _to_mib(ext_everything_bytes) if ext_everything_seen else None,
        "unrelated_powertoys_modules": unrelated_powertoys_modules,
        "total_cpu_pct": round(sum(item["cpu_pct"] for item in details), 3),
    }


def summarize_idle_cpu_samples(samples: list[float], duration_s: float) -> dict[str, Any]:
    """Summarize steady-state Windows process-group idle %CPU samples."""
    if duration_s <= 0 or not samples:
        return {
            "mean_cpu_pct": None,
            "max_cpu_pct": None,
            "samples": 0,
            "duration_s": round(max(0.0, duration_s), 2),
            "method": "skipped" if duration_s <= 0 else "no_samples",
        }
    return {
        "mean_cpu_pct": round(statistics.mean(samples), 3),
        "max_cpu_pct": round(max(samples), 3),
        "samples": len(samples),
        "duration_s": round(duration_s, 2),
        "method": "win32_perf_sample",
    }


def _directory_size_bytes(directory: Path) -> int:
    total = 0
    for root, _dirs, files in os.walk(directory):
        root_path = Path(root)
        for fname in files:
            try:
                total += (root_path / fname).stat().st_size
            except OSError:
                continue
    return total


def measure_windows_package_sizes(
    exe_path: Path | None,
    installer_path: Path | None = None,
) -> dict[str, Any]:
    """Measure Windows install directory usage and optional installer (.exe/.msi) size."""
    install_size_bytes: int | None = None
    if exe_path is not None and exe_path.exists():
        install_dir = exe_path.parent if exe_path.is_file() else exe_path
        if install_dir.is_dir():
            install_size_bytes = _directory_size_bytes(install_dir)

    installer_size_bytes: int | None = None
    if installer_path is not None:
        inst = installer_path.expanduser()
        if inst.is_file():
            installer_size_bytes = int(inst.stat().st_size)

    return {
        "install_size_bytes": install_size_bytes,
        "install_size_mb": round(install_size_bytes / 1_000_000.0, 2) if install_size_bytes is not None else None,
        "installer_size_bytes": installer_size_bytes,
        "installer_size_mb": round(installer_size_bytes / 1_000_000.0, 2) if installer_size_bytes is not None else None,
    }
