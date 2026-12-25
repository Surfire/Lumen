"""Windows black-box runner orchestrating preflight, capture, metrics, and SHA-256 evidence."""

from __future__ import annotations

import json
from datetime import datetime, timezone
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import time
from typing import Any

from launcher_bench.corpus import load_corpus_metadata
from launcher_bench.evidence import sanitize_obj, write_sha256sums
from launcher_bench.tiers import (
    evaluate_smoke_diagnostics,
    resolve_tier_runtime_options,
    select_schedule_for_tier,
)

from . import PLATFORM, SCHEMA_VERSION, __version__
from .analyzer import analyze_win_recording
from .metrics import (
    classify_and_sum_windows_processes,
    measure_windows_package_sizes,
    summarize_idle_cpu_samples,
)
from .profiles import (
    CANONICAL_WIN_TOOL_ORDER,
    WIN_TOOL_PROFILES,
    get_win_tool_profile,
    read_win_exe_metadata,
    resolve_installed_exe,
)

WIN_DRIVER_PS1 = Path(__file__).resolve().parent.parent / "helper" / "win-driver.ps1"


def _find_powershell() -> str | None:
    if platform.system() != "Windows":
        return None
    for cand in ("pwsh", "powershell", "powershell.exe"):
        found = shutil.which(cand)
        if found:
            return found
    return None


def _run_ps_json(action: str, extra_args: list[str] | None = None, timeout: int = 30) -> dict[str, Any] | list[Any]:
    ps_bin = _find_powershell()
    if not ps_bin:
        raise RuntimeError("PowerShell (powershell.exe or pwsh) was not found on PATH")
    cmd = [ps_bin, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", str(WIN_DRIVER_PS1), "-Action", action]
    if extra_args:
        cmd.extend(extra_args)
    res = subprocess.run(
        cmd,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
        check=False,
    )
    if res.returncode != 0:
        raise RuntimeError(f"win-driver.ps1 ({action}) failed:\n{res.stderr.strip()}\n{res.stdout.strip()}")
    raw = res.stdout.strip()
    return json.loads(raw) if raw else {}


def _collect_win_environment(
    launcher_id: str | None = None,
    exe_override: Path | None = None,
    ps_preflight: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Collect sanitized Windows environment and installed launcher metadata."""
    is_windows = platform.system() == "Windows"
    tools_info: dict[str, Any] = {}
    targets = [launcher_id] if launcher_id else list(CANONICAL_WIN_TOOL_ORDER)
    for tid in targets:
        profile = WIN_TOOL_PROFILES.get(tid)
        if profile is None:
            continue
        exe_path = resolve_installed_exe(profile, explicit_exe_path=exe_override if tid == launcher_id else None)
        meta = read_win_exe_metadata(exe_path)
        tools_info[tid] = {
            "display_name": profile.display_name,
            "license": profile.license,
            "reference_only": profile.reference_only,
            "exe_path": str(exe_path) if exe_path else None,
            **meta,
        }

    plat: dict[str, Any] = {
        "system": platform.system(),
        "product_name": (ps_preflight or {}).get("os_product") or platform.system(),
        "os_version": (ps_preflight or {}).get("os_version") or platform.release(),
        "os_build": (ps_preflight or {}).get("os_build"),
        "arch": platform.machine(),
        "cpu_brand": (ps_preflight or {}).get("cpu_brand") or platform.processor(),
        "physical_memory_bytes": (ps_preflight or {}).get("physical_memory_bytes"),
        "physical_memory_gib": (ps_preflight or {}).get("physical_memory_gib"),
        "power_source": (ps_preflight or {}).get("power_source") or "unknown",
        "display_width": (ps_preflight or {}).get("display_width"),
        "display_height": (ps_preflight or {}).get("display_height"),
        "dpi_scale_percent": (ps_preflight or {}).get("dpi_scale_percent"),
        "windows_search_service_status": (ps_preflight or {}).get("windows_search_service_status"),
        "winrt_ocr": (ps_preflight or {}).get("winrt_ocr"),
        "uia_available": (ps_preflight or {}).get("uia_available"),
        "host_is_windows": is_windows,
    }
    return sanitize_obj(
        {
            "harness_version": __version__,
            "platform_name": PLATFORM,
            "platform": plat,
            "toolchain": {
                "python_version": sys.version.split()[0],
                "powershell_version": (ps_preflight or {}).get("powershell_version"),
            },
            "tools": tools_info,
        }
    )


def run_win_preflight(
    launcher_id: str | None = None,
    corpus_dir: Path | None = None,
    exe_path_override: Path | None = None,
    dry_run: bool = False,
) -> dict[str, Any]:
    """Check installed Windows launchers, OS/CPU/RAM/DPI, OCR/UIA readiness, and corpus."""
    is_windows = platform.system() == "Windows"
    blockers: list[str] = []
    warnings: list[str] = []
    ps_preflight: dict[str, Any] | None = None
    process_rows: list[dict[str, Any]] = []

    if is_windows:
        try:
            raw = _run_ps_json("preflight", timeout=30)
            if isinstance(raw, dict):
                ps_preflight = raw
                procs = raw.get("processes")
                if isinstance(procs, list):
                    process_rows = procs
        except Exception as exc:
            blockers.append(f"PowerShell preflight failed: {exc}")
    else:
        warnings.append(
            f"Running preflight on {platform.system()} (non-Windows host); live Win32 probes, DPI, OCR, and "
            "Private Working Set process snapshots require Windows 10/11."
        )

    corpus_info: dict[str, Any] | None = None
    if corpus_dir is not None:
        corpus_resolved = corpus_dir.expanduser()
        try:
            manifest, queries_doc = load_corpus_metadata(corpus_resolved)
            corpus_info = {
                "path": str(corpus_resolved),
                "entries": manifest.get("entries"),
                "seed": manifest.get("seed"),
                "corpus_paths_sha256": manifest.get("corpus_paths_sha256"),
                "queries_count": len(queries_doc.get("queries", [])),
                "schedule_count": len(queries_doc.get("schedule", [])),
            }
        except FileNotFoundError as exc:
            if dry_run:
                warnings.append(str(exc))
            else:
                blockers.append(str(exc))

    targets = [launcher_id] if launcher_id else list(CANONICAL_WIN_TOOL_ORDER)
    launchers_report: dict[str, Any] = {}
    for tid in targets:
        profile = get_win_tool_profile(tid)
        exe_override = exe_path_override if tid == launcher_id else None
        exe_path = resolve_installed_exe(profile, explicit_exe_path=exe_override)
        mem_info = classify_and_sum_windows_processes(profile, process_rows) if process_rows else None
        launchers_report[tid] = {
            "display_name": profile.display_name,
            "license": profile.license,
            "reference_only": profile.reference_only,
            "installed": exe_path is not None,
            "exe_path": str(exe_path) if exe_path else None,
            "default_hotkey": profile.default_hotkey,
            "running": bool(mem_info and mem_info["process_count"] > 0) if mem_info else None,
            "memory_snapshot": mem_info,
        }
        if launcher_id and exe_path is None:
            msg = f"Executable not found for {tid!r}; install it or pass --exe-path."
            if dry_run or not is_windows:
                warnings.append(msg)
            else:
                blockers.append(msg)
        if mem_info and mem_info.get("unrelated_powertoys_modules"):
            warnings.append(
                "Unrelated PowerToys modules detected (excluded from PowerToys Run RAM sum): "
                + ", ".join(mem_info["unrelated_powertoys_modules"])
            )

    if is_windows and ps_preflight:
        ocr_info = ps_preflight.get("winrt_ocr") or {}
        if not ocr_info.get("available"):
            warnings.append(
                "Windows Media OCR reported zero installed recognizer languages; "
                "install English/Chinese OCR language packs for reliable Top-5 verification."
            )
        dpi = ps_preflight.get("dpi_scale_percent")
        if dpi and dpi != 100:
            warnings.append(
                f"Display DPI scaling is {dpi}%. Helper enables Per-Monitor DPI v2, "
                "but verify --roi aligns cleanly with the launcher window."
            )

    env_doc = _collect_win_environment(launcher_id=launcher_id, exe_override=exe_path_override, ps_preflight=ps_preflight)
    return sanitize_obj(
        {
            "platform": PLATFORM,
            "environment": env_doc,
            "corpus": corpus_info,
            "launchers": launchers_report,
            "warnings": warnings,
            "blockers": blockers,
            "ready": len(blockers) == 0,
        }
    )


def _sample_win_idle_cpu(
    profile_id: str,
    duration_s: float,
    interval_s: float = 1.0,
) -> dict[str, Any]:
    if duration_s <= 0:
        return summarize_idle_cpu_samples([], duration_s=0.0)
    profile = get_win_tool_profile(profile_id)
    samples: list[float] = []
    start = time.monotonic()
    deadline = start + duration_s
    while True:
        raw = _run_ps_json("sample-processes", timeout=15)
        rows = raw if isinstance(raw, list) else []
        info = classify_and_sum_windows_processes(profile, rows)
        samples.append(float(info.get("total_cpu_pct") or 0.0))
        now = time.monotonic()
        if now >= deadline:
            break
        time.sleep(min(interval_s, max(0.05, deadline - now)))
    return summarize_idle_cpu_samples(samples, duration_s=time.monotonic() - start)


def run_win_benchmark(
    launcher_id: str,
    corpus_dir: Path,
    out_dir: Path,
    dry_run: bool = False,
    fps: int = 60,
    hotkey_override: str | None = None,
    prefix_override: str | None = None,
    dismiss_mode: str = "auto",
    exe_path_override: Path | None = None,
    installer_path: Path | None = None,
    idle_seconds: float | None = None,
    cooldown_seconds: float | None = None,
    ocr_mode: str = "both",
    roi_norm: tuple[float, float, float, float] | None = None,
    roi_auto: bool = False,
    settle_ms: int = 450,
    capture_ms: int = 900,
    cooldown_ms: int = 400,
    run_tier: str = "full",
) -> dict[str, Any]:
    """Run Windows preflight dry-run or black-box SendInput + BitBlt benchmark."""
    _eff_tts, eff_idle_seconds, eff_cooldown_s = resolve_tier_runtime_options(
        run_tier,
        tts_count=0,
        idle_seconds=idle_seconds,
        cooldown_seconds=cooldown_seconds,
    )
    profile = get_win_tool_profile(launcher_id)
    corpus_resolved = corpus_dir.expanduser().resolve()
    out_resolved = out_dir.expanduser().resolve()
    out_resolved.mkdir(parents=True, exist_ok=True)
    results_dir = out_resolved / "results"
    raw_dir = out_resolved / "raw"
    results_dir.mkdir(parents=True, exist_ok=True)
    raw_dir.mkdir(parents=True, exist_ok=True)

    manifest, queries_doc = load_corpus_metadata(corpus_resolved)
    selected_schedule = select_schedule_for_tier(queries_doc.get("schedule", []), run_tier)
    preflight = run_win_preflight(
        launcher_id=launcher_id,
        corpus_dir=corpus_resolved,
        exe_path_override=exe_path_override,
        dry_run=dry_run,
    )

    hotkey = hotkey_override or profile.default_hotkey
    prefix = profile.query_prefix if prefix_override is None else prefix_override
    effective_dismiss = profile.dismiss_mode if dismiss_mode == "auto" else dismiss_mode
    active_roi = roi_norm or profile.default_roi_norm

    env_path = out_resolved / "environment.json"
    env_doc = preflight["environment"]
    env_path.write_text(json.dumps(env_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    queries_sha256 = manifest.get("queries_sha256") or queries_doc.get("queries_sha256")
    machine_info = {
        "cpu_brand": (env_doc.get("platform") or {}).get("cpu_brand"),
        "os_version": (env_doc.get("platform") or {}).get("os_version"),
        "os_build": (env_doc.get("platform") or {}).get("os_build"),
        "arch": (env_doc.get("platform") or {}).get("arch"),
    }

    if dry_run:
        dry_doc = sanitize_obj(
            {
                "schema_version": SCHEMA_VERSION,
                "platform": PLATFORM,
                "status": "dry_run",
                "run_tier": run_tier,
                "synthetic_fixture": False,
                "tool": launcher_id,
                "display_name": profile.display_name,
                "license": profile.license,
                "reference_only": profile.reference_only,
                "hotkey": hotkey,
                "dismiss_mode": effective_dismiss,
                "query_prefix": prefix,
                "fps": fps,
                "roi_mode": "auto" if roi_auto else "manual",
                "roi_norm": list(active_roi),
                "ocr_mode": ocr_mode,
                "idle_seconds": eff_idle_seconds,
                "cooldown_seconds": eff_cooldown_s,
                "corpus_entries": manifest.get("entries"),
                "corpus_seed": manifest.get("seed"),
                "corpus_paths_sha256": manifest.get("corpus_paths_sha256"),
                "queries_sha256": queries_sha256,
                "scheduled_trials": len(selected_schedule),
                "machine": machine_info,
                "preflight": preflight,
                "metrics": None,
                "note": "Dry run only. Real Windows latency and Private Working Set RAM remain TBD until live run.",
            }
        )
        dry_path = out_resolved / f"dry_run_{launcher_id}.json"
        dry_path.write_text(json.dumps(dry_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        write_sha256sums(out_resolved, [env_path, dry_path], out_resolved / "SHA256SUMS.txt")
        return dry_doc

    if platform.system() != "Windows":
        raise RuntimeError(
            f"Live Windows benchmark execution requires Windows 10/11 (current host: {platform.system()}). "
            "Pass --dry-run to validate config and SHA256SUMS on macOS/Linux."
        )
    if not preflight["ready"]:
        raise RuntimeError("Windows preflight checks failed:\n- " + "\n- ".join(preflight["blockers"]))

    frames_dir = raw_dir / f"win_{launcher_id}_frames"
    events_path = raw_dir / f"win_{launcher_id}_events.json"
    roi_str = ",".join(str(v) for v in active_roi)

    queries_in_path = corpus_resolved / "queries.json"
    if run_tier != "full":
        queries_in_path = raw_dir / f"win_{launcher_id}_schedule_{run_tier}.json"
        queries_in_path.write_text(
            json.dumps({**queries_doc, "schedule": selected_schedule}, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )

    ps_args = [
        "-QueriesPath", str(queries_in_path),
        "-FramesDir", str(frames_dir),
        "-EventsOut", str(events_path),
        "-Hotkey", hotkey,
        "-Prefix", prefix,
        "-DismissMode", effective_dismiss,
        "-Roi", roi_str,
        "-Fps", str(fps),
        "-SettleMs", str(settle_ms),
        "-CaptureMs", str(capture_ms),
        "-CooldownMs", str(cooldown_ms),
        "-OcrMode", ocr_mode,
        "-ProcessNames", ",".join(profile.main_process_names),
    ]
    if roi_auto:
        ps_args.append("-AutoRoi")

    _run_ps_json(
        "record-and-drive",
        extra_args=ps_args,
        timeout=max(600, len(selected_schedule) * 10),
    )

    events_doc = json.loads(events_path.read_text(encoding="utf-8-sig"))
    latency_analysis = analyze_win_recording(
        events_path=events_path,
        tool_id=launcher_id,
        frames_dir=frames_dir,
        roi_norm=None if roi_auto else active_roi,
        roi_auto=roi_auto,
    )
    effective_roi = list(latency_analysis.get("roi_norm", active_roi))

    if eff_cooldown_s > 0:
        time.sleep(eff_cooldown_s)

    proc_raw = _run_ps_json("sample-processes", timeout=20)
    proc_rows = proc_raw if isinstance(proc_raw, list) else []
    memory_info = classify_and_sum_windows_processes(profile, proc_rows)
    exe_path = resolve_installed_exe(profile, explicit_exe_path=exe_path_override)
    package_info = measure_windows_package_sizes(exe_path, installer_path=installer_path)
    idle_cpu = _sample_win_idle_cpu(launcher_id, duration_s=eff_idle_seconds)

    smoke_diagnostics: dict[str, Any] | None = None
    if run_tier == "smoke":
        has_full_frame_sync = events_doc.get("timing_source") != "stopwatch_roi_bitblt"
        smoke_diagnostics = evaluate_smoke_diagnostics(
            latency_analysis,
            events_doc=events_doc,
            require_sync_bar=has_full_frame_sync,
        )

    measured_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    result_doc = sanitize_obj(
        {
            "schema_version": SCHEMA_VERSION,
            "platform": PLATFORM,
            "status": "measured",
            "run_tier": run_tier,
            "measured_at": measured_at,
            "synthetic_fixture": False,
            "tool": launcher_id,
            "display_name": profile.display_name,
            "short_label": profile.short_label,
            "license": profile.license,
            "reference_only": profile.reference_only,
            "tool_metadata": read_win_exe_metadata(exe_path),
            "machine": machine_info,
            "config": {
                "hotkey": hotkey,
                "dismiss_mode": effective_dismiss,
                "query_prefix": prefix,
                "fps": fps,
                "roi_mode": "auto" if roi_auto else "manual",
                "roi_norm": effective_roi,
                "detected_roi_norm": events_doc.get("detected_roi_norm"),
                "ocr_mode": ocr_mode,
                "idle_seconds": eff_idle_seconds,
                "uses_windows_search": profile.uses_windows_search,
                "uses_external_everything": profile.uses_external_everything,
            },
            "corpus": {
                "entries": manifest.get("entries"),
                "seed": manifest.get("seed"),
                "corpus_paths_sha256": manifest.get("corpus_paths_sha256"),
                "queries_sha256": queries_sha256,
            },
            "latency": latency_analysis,
            "memory_and_size": {**memory_info, **package_info},
            "idle_cpu": idle_cpu,
            "artifacts": {
                "events": f"raw/{events_path.name}",
                "frames_dir": f"raw/{frames_dir.name}",
            },
            "notes": profile.notes,
        }
    )
    if smoke_diagnostics is not None:
        result_doc["smoke_diagnostics"] = smoke_diagnostics

    result_path = results_dir / f"{launcher_id}.json"
    result_path.write_text(json.dumps(result_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    evidence_files = [
        env_path,
        events_path,
        *sorted(frames_dir.glob("*")),
        *sorted(results_dir.glob("*.json")),
    ]
    write_sha256sums(out_resolved, evidence_files, out_resolved / "SHA256SUMS.txt")
    return result_doc
