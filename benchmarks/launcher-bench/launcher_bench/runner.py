"""Black-box macOS runner orchestrating preflight, GUI capture, TTS, footprint, and audits."""

from __future__ import annotations

import json
import os
from datetime import datetime, timezone
from pathlib import Path
import platform
import shutil
import subprocess
import time
from typing import Any

from . import SCHEMA_VERSION
from .analyzer import analyze_recording, summarize_latencies
from .corpus import load_corpus_metadata
from .evidence import collect_environment, sanitize_obj, sanitize_text, write_sha256sums
from .helper import ensure_helper_compiled, run_preflight_helper
from .icloud import evaluate_hydration_audit, snapshot_icloud_dir
from .metrics import (
    find_matching_processes,
    measure_idle_cpu,
    measure_package_sizes,
    measure_process_group_footprint,
)
from .profiles import get_tool_profile, read_app_metadata, resolve_installed_app
from .tiers import (
    evaluate_smoke_diagnostics,
    resolve_tier_runtime_options,
    select_schedule_for_tier,
)


def _check_spotlight_readiness(corpus_dir: Path, probe_filename: str | None = None) -> dict[str, Any]:
    """Check `mdutil -s` indexing status and optional `mdfind` probe readiness."""
    if platform.system() != "Darwin":
        return {"supported": False, "indexing_enabled": None, "mdutil_output": None, "probe_indexed": None}

    res = subprocess.run(
        ["mdutil", "-s", str(corpus_dir)],
        capture_output=True,
        text=True,
        timeout=10,
        check=False,
    )
    out = (res.stdout + "\n" + res.stderr).strip()
    lower = out.lower()
    if "unknown indexing state" in lower:
        # On macOS 27 APFS SSV, `mdutil -s <subdir>` reports unknown state even when
        # the backing data volume is enabled; fall back to the authoritative volume mount.
        vol_path = Path("/")
        if Path("/System/Volumes/Data").exists() and not str(corpus_dir).startswith("/Volumes/"):
            vol_path = Path("/System/Volumes/Data")
        else:
            cand = corpus_dir
            while cand != cand.parent:
                if os.path.ismount(cand):
                    vol_path = cand
                    break
                cand = cand.parent
        vol_res = subprocess.run(
            ["mdutil", "-s", str(vol_path)],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        vol_out = (vol_res.stdout + "\n" + vol_res.stderr).strip()
        vol_lower = vol_out.lower()
        indexing_enabled = "indexing enabled" in vol_lower and "indexing disabled" not in vol_lower
        out = f"{out}\n{vol_out}".strip()
    else:
        indexing_enabled = "indexing enabled" in lower and "indexing disabled" not in lower

    probe_indexed: bool | None = None
    if probe_filename and indexing_enabled:
        try:
            md_res = subprocess.run(
                ["mdfind", "-onlyin", str(corpus_dir), f"kMDItemFSName == '{probe_filename}'"],
                capture_output=True,
                text=True,
                timeout=10,
                check=False,
            )
            probe_indexed = probe_filename in md_res.stdout
        except Exception:
            probe_indexed = None

    return {
        "supported": True,
        "indexing_enabled": indexing_enabled,
        "mdutil_output": sanitize_text(out),
        "probe_indexed": probe_indexed,
    }


def run_preflight(
    tool_id: str,
    corpus_dir: Path,
    app_path_override: Path | None = None,
    dry_run: bool = False,
) -> dict[str, Any]:
    """Verify tool presence, corpus readiness, Spotlight indexing, and macOS permissions."""
    profile = get_tool_profile(tool_id)
    corpus_dir = corpus_dir.resolve()
    manifest, queries_doc = load_corpus_metadata(corpus_dir)

    app_path = resolve_installed_app(profile, explicit_app_path=app_path_override)
    app_meta = read_app_metadata(app_path)
    first_query = queries_doc["queries"][0] if queries_doc.get("queries") else None
    probe_name = first_query["expected_filename"] if first_query else None

    spotlight_info = _check_spotlight_readiness(corpus_dir, probe_filename=probe_name)
    helper_preflight: dict[str, Any] = {}
    helper_error: str | None = None

    if platform.system() == "Darwin":
        try:
            helper_preflight = run_preflight_helper()
        except Exception as exc:
            helper_error = str(exc)

    blockers: list[str] = []
    warnings: list[str] = []

    if app_path is None:
        blockers.append(
            f"Target app not found for {tool_id!r} (checked: {', '.join(profile.app_paths)}). "
            f"Install it or pass --app-path."
        )
    if profile.uses_spotlight_mds:
        if not manifest.get("spotlight_indexable_hint", True):
            msg = (
                f"Corpus {corpus_dir} appears excluded from Spotlight (e.g. under /tmp). "
                "Place corpus under ~/LauncherBenchCorpus for Spotlight/Raycast/Alfred/Ueli indexing."
            )
            if dry_run:
                warnings.append(msg)
            else:
                blockers.append(msg)
        elif spotlight_info.get("supported") and not spotlight_info.get("indexing_enabled"):
            blockers.append(f"Spotlight indexing is not enabled for {corpus_dir}: {spotlight_info.get('mdutil_output')}")
        elif spotlight_info.get("probe_indexed") is False:
            warnings.append(
                f"Spotlight probe file {probe_name!r} was not yet returned by `mdfind -onlyin`; "
                "ensure mds/mds_stores has finished indexing before trusting real results."
            )

    running_procs = find_matching_processes(
        profile.process_names,
        helper_process_prefixes=profile.helper_process_prefixes,
    )
    running_summary = {
        "total": len(running_procs),
        "main": sum(1 for p in running_procs if p.get("role", "main") == "main"),
        "helpers": sum(1 for p in running_procs if p.get("role") == "helper"),
        "rss_mib": round(sum(p["rss_kib"] for p in running_procs) / 1024.0, 2),
    }
    if running_summary["total"] == 0:
        if tool_id == "ueli":
            warnings.append(
                "Ueli is not currently running. Launch Ueli 9, enable its File Search extension "
                "(Spotlight/mdfind backend), and verify its global hotkey before running."
            )
        else:
            warnings.append(f"{profile.display_name} is not currently running; launch it and verify its hotkey before running.")

    if platform.system() == "Darwin":
        if helper_error:
            blockers.append(f"Swift helper error: {helper_error}")
        else:
            if not helper_preflight.get("screen_recording_granted"):
                blockers.append(
                    "macOS Screen Recording permission missing. Enable it in "
                    "System Settings -> Privacy & Security -> Screen & System Audio Recording."
                )
            if not helper_preflight.get("accessibility_granted"):
                blockers.append(
                    "macOS Accessibility permission missing. Enable it in "
                    "System Settings -> Privacy & Security -> Accessibility."
                )

    return sanitize_obj(
        {
            "tool": tool_id,
            "display_name": profile.display_name,
            "app_path": str(app_path) if app_path else None,
            "app_metadata": app_meta,
            "corpus_entries": manifest.get("entries"),
            "corpus_seed": manifest.get("seed"),
            "corpus_paths_sha256": manifest.get("corpus_paths_sha256"),
            "spotlight": spotlight_info,
            "running_processes": running_summary,
            "permissions": helper_preflight,
            "warnings": warnings,
            "blockers": blockers,
            "ready": len(blockers) == 0,
        }
    )


def measure_time_to_searchable(
    helper_bin: Path,
    corpus_dir: Path,
    hotkey: str,
    mode_switch: str | None,
    prefix: str,
    roi_norm: tuple[float, float, float, float],
    count: int = 20,
    spacing_s: float = 2.0,
    poll_ms: int = 200,
    timeout_s: float = 30.0,
    keep_probes: bool = False,
    process_names: tuple[str, ...] = (),
) -> dict[str, Any]:
    """Create `count` unique files spaced by `spacing_s` and measure GUI discovery latency."""
    probe_dir = corpus_dir / "tts-probe"
    probe_dir.mkdir(parents=True, exist_ok=True)
    roi_str = ",".join(str(v) for v in roi_norm)

    run_nonce = int(time.time()) % 100000
    trials: list[dict[str, Any]] = []
    created_paths: list[Path] = []
    try:
        for i in range(count):
            filename = f"tts-probe-{run_nonce:05d}-{i + 1:02d}.txt"
            target = probe_dir / filename
            fd = os.open(target, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o644)
            os.close(fd)
            created_paths.append(target)

            cmd = [
                str(helper_bin),
                "poll-new-file",
                "--hotkey",
                hotkey,
                "--query",
                filename,
                "--expected",
                filename,
                "--timeout-s",
                str(timeout_s),
                "--poll-ms",
                str(poll_ms),
                "--roi",
                roi_str,
            ]
            if mode_switch:
                cmd.extend(["--mode-switch", mode_switch])
            if prefix:
                cmd.extend(["--prefix", prefix])
            if process_names:
                cmd.extend(["--process-names", ",".join(process_names)])

            res = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout_s + 15, check=True)
            parsed = json.loads(res.stdout)
            trials.append({"probe_index": i + 1, **parsed})

            if i + 1 < count and spacing_s > 0:
                time.sleep(spacing_s)
    finally:
        if not keep_probes:
            for p in created_paths:
                p.unlink(missing_ok=True)
            if probe_dir.exists() and not any(probe_dir.iterdir()):
                shutil.rmtree(probe_dir, ignore_errors=True)

    discovered_ms = [float(t["discovered_ms"]) for t in trials if t.get("found") and t.get("discovered_ms") is not None]
    discovered_s = [round(v / 1000.0, 3) for v in discovered_ms]
    timeouts = sum(1 for t in trials if t.get("timed_out"))
    summary = summarize_latencies(discovered_ms)
    return {
        "samples": len(trials),
        "found_count": len(discovered_ms),
        "timeouts": timeouts,
        "timeout_pct": round((timeouts / len(trials)) * 100.0, 2) if trials else 0.0,
        "spacing_s": spacing_s,
        "poll_ms": poll_ms,
        "timeout_cap_s": timeout_s,
        "p50_ms": summary["p50_ms"],
        "p95_ms": summary["p95_ms"],
        "p99_ms": summary["p99_ms"],
        "p50_s": round(summary["p50_ms"] / 1000.0, 3) if summary["p50_ms"] is not None else None,
        "p95_s": round(summary["p95_ms"] / 1000.0, 3) if summary["p95_ms"] is not None else None,
        "samples_s": discovered_s,
        "trials": trials,
    }


def run_benchmark(
    tool_id: str,
    corpus_dir: Path,
    out_dir: Path,
    dry_run: bool = False,
    fps: int = 60,
    hotkey_override: str | None = None,
    prefix_override: str | None = None,
    roi_norm: tuple[float, float, float, float] | None = None,
    roi_auto: bool = False,
    app_path_override: Path | None = None,
    dmg_path: Path | None = None,
    icloud_dir: Path | None = None,
    tts_count: int | None = None,
    tts_spacing_s: float = 2.0,
    idle_seconds: float | None = None,
    cooldown_before_footprint_s: float | None = None,
    keep_probes: bool = False,
    run_tier: str = "full",
) -> dict[str, Any]:
    """Execute either a dry-run preflight plan or the black-box macOS benchmark."""
    eff_tts_count, eff_idle_seconds, eff_cooldown_s = resolve_tier_runtime_options(
        run_tier,
        tts_count=tts_count,
        idle_seconds=idle_seconds,
        cooldown_seconds=cooldown_before_footprint_s,
    )

    profile = get_tool_profile(tool_id)
    corpus_dir = corpus_dir.resolve()
    out_dir = out_dir.resolve()
    out_dir.mkdir(parents=True, exist_ok=True)
    results_dir = out_dir / "results"
    raw_dir = out_dir / "raw"
    results_dir.mkdir(parents=True, exist_ok=True)
    raw_dir.mkdir(parents=True, exist_ok=True)

    manifest, queries_doc = load_corpus_metadata(corpus_dir)
    selected_schedule = select_schedule_for_tier(queries_doc.get("schedule", []), run_tier)
    preflight = run_preflight(
        tool_id=tool_id,
        corpus_dir=corpus_dir,
        app_path_override=app_path_override,
        dry_run=dry_run,
    )

    hotkey = hotkey_override or profile.default_hotkey
    prefix = profile.query_prefix if prefix_override is None else prefix_override
    active_roi = roi_norm or profile.default_roi_norm
    preflight_meta = preflight.get("app_metadata") or {}
    if tool_id == "alfred" and str(preflight_meta.get("version") or "").startswith("6."):
        display_name = "Alfred 6"
        short_label = "Alfred 6"
    else:
        display_name = profile.display_name
        short_label = profile.short_label
    app_overrides = {tool_id: app_path_override} if app_path_override else None
    env_doc = collect_environment(app_overrides=app_overrides, repo_root=Path(__file__).resolve().parent.parent)
    env_path = out_dir / "environment.json"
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
                "platform": "macos",
                "status": "dry_run",
                "run_tier": run_tier,
                "synthetic_fixture": False,
                "tool": tool_id,
                "display_name": display_name,
                "hotkey": hotkey,
                "mode_switch_command": profile.mode_switch_command,
                "query_prefix": prefix,
                "roi_mode": "auto" if roi_auto else "manual",
                "roi_norm": list(active_roi),
                "fps": fps,
                "tts_count": eff_tts_count,
                "idle_seconds": eff_idle_seconds,
                "cooldown_seconds": eff_cooldown_s,
                "corpus_entries": manifest.get("entries"),
                "corpus_paths_sha256": manifest.get("corpus_paths_sha256"),
                "queries_sha256": queries_sha256,
                "scheduled_trials": len(selected_schedule),
                "machine": machine_info,
                "preflight": preflight,
                "metrics": None,
                "note": "Dry run only. Real latency/footprint numbers remain unpopulated until live macOS run.",
            }
        )
        dry_path = out_dir / f"dry_run_{tool_id}.json"
        dry_path.write_text(json.dumps(dry_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
        write_sha256sums(out_dir, [env_path, dry_path], out_dir / "SHA256SUMS.txt")
        return dry_doc

    if not preflight["ready"]:
        raise RuntimeError("Preflight checks failed:\n- " + "\n- ".join(preflight["blockers"]))

    helper_bin = ensure_helper_compiled()
    icloud_before = snapshot_icloud_dir(icloud_dir) if icloud_dir is not None else []

    video_path = raw_dir / f"macos_{tool_id}.mp4"
    events_path = raw_dir / f"macos_{tool_id}_events.json"

    events_in_path = corpus_dir / "queries.json"
    if run_tier != "full":
        events_in_path = raw_dir / f"macos_{tool_id}_schedule_{run_tier}.json"
        events_in_path.write_text(
            json.dumps({**queries_doc, "schedule": selected_schedule}, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )

    record_cmd = [
        str(helper_bin),
        "record-and-drive",
        "--events-in",
        str(events_in_path),
        "--video-out",
        str(video_path),
        "--events-out",
        str(events_path),
        "--fps",
        str(fps),
        "--hotkey",
        hotkey,
        "--prefix",
        prefix,
        "--process-names",
        ",".join(profile.process_names),
        "--roi-mode",
        "auto" if roi_auto else "manual",
    ]
    if profile.mode_switch_command:
        record_cmd.extend(["--mode-switch", profile.mode_switch_command, "--dismiss-escapes", "3"])

    subprocess.run(record_cmd, check=True)

    events_doc = json.loads(events_path.read_text(encoding="utf-8"))
    latency_analysis = analyze_recording(
        events_path=events_path,
        tool_id=tool_id,
        video_path=video_path,
        roi_norm=None if roi_auto else active_roi,
        roi_auto=roi_auto,
    )
    effective_roi = tuple(float(v) for v in latency_analysis.get("roi_norm", active_roi))

    if eff_tts_count > 0:
        tts_result = measure_time_to_searchable(
            helper_bin=helper_bin,
            corpus_dir=corpus_dir,
            hotkey=hotkey,
            mode_switch=profile.mode_switch_command,
            prefix=prefix,
            roi_norm=effective_roi,  # type: ignore[arg-type]
            count=eff_tts_count,
            spacing_s=tts_spacing_s,
            keep_probes=keep_probes,
            process_names=profile.process_names,
        )
    else:
        tts_result = {
            "samples": 0,
            "found_count": 0,
            "timeouts": 0,
            "timeout_pct": 0.0,
            "skipped": True,
            "p50_ms": None,
            "p95_ms": None,
            "p99_ms": None,
            "p50_s": None,
            "p95_s": None,
            "samples_s": [],
            "trials": [],
        }

    if eff_cooldown_s > 0:
        time.sleep(eff_cooldown_s)

    resolved_app = resolve_installed_app(profile, explicit_app_path=app_path_override)
    footprint_info = measure_process_group_footprint(
        profile.process_names,
        helper_process_prefixes=profile.helper_process_prefixes,
    )
    package_info = measure_package_sizes(resolved_app, dmg_path=dmg_path)
    idle_cpu = measure_idle_cpu(
        profile.process_names,
        duration_s=eff_idle_seconds,
        helper_process_prefixes=profile.helper_process_prefixes,
    )

    if icloud_dir is not None:
        icloud_after = snapshot_icloud_dir(icloud_dir)
        icloud_audit = evaluate_hydration_audit(icloud_before, icloud_after)
    else:
        icloud_audit = {
            "status": "not_tested",
            "verdict": "NOT TESTED (no --icloud-dir passed)",
            "checked_dataless_count": 0,
            "hydrated_files": [],
        }

    app_meta = read_app_metadata(resolved_app)
    smoke_diagnostics: dict[str, Any] | None = None
    if run_tier == "smoke":
        smoke_diagnostics = evaluate_smoke_diagnostics(latency_analysis, events_doc=events_doc, require_sync_bar=True)

    measured_at = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    minimal_record = {
        "commit": env_doc.get("repo_commit"),
        "machine_os": f"{env_doc['platform'].get('os_version')} ({env_doc['platform'].get('arch')})",
        "benchmark_layer": "Black-Box GUI ScreenCaptureKit + CGEvent",
        "corpus_count": manifest.get("entries"),
        "query_classes": list(queries_doc.get("categories", {}).keys()),
        "valid_total": (
            f"{latency_analysis['overall_excluding_capability_checks']['hits']}/"
            f"{latency_analysis['overall_excluding_capability_checks']['samples']}"
        ),
        "p50_p95_p99_ms": latency_analysis["overall_excluding_capability_checks"]["search_to_screen_ms"],
        "state": "warm_gui",
        "tool_version": app_meta.get("version"),
        "notes": profile.notes,
    }

    result_doc = sanitize_obj(
        {
            "schema_version": SCHEMA_VERSION,
            "platform": "macos",
            "status": "measured",
            "run_tier": run_tier,
            "measured_at": measured_at,
            "synthetic_fixture": False,
            "tool": tool_id,
            "display_name": display_name,
            "short_label": short_label,
            "tool_metadata": app_meta,
            "machine": machine_info,
            "config": {
                "hotkey": hotkey,
                "mode_switch_command": profile.mode_switch_command,
                "query_prefix": prefix,
                "roi_mode": "auto" if roi_auto else "manual",
                "roi_norm": list(effective_roi),
                "detected_roi_norm": events_doc.get("detected_roi_norm"),
                "fps": fps,
                "tts_count": eff_tts_count,
                "idle_seconds": eff_idle_seconds,
                "uses_spotlight_mds": profile.uses_spotlight_mds,
            },
            "corpus": {
                "entries": manifest.get("entries"),
                "seed": manifest.get("seed"),
                "corpus_paths_sha256": manifest.get("corpus_paths_sha256"),
                "queries_sha256": queries_sha256,
            },
            "latency": latency_analysis,
            "time_to_searchable": tts_result,
            "memory_and_size": {**footprint_info, **package_info},
            "idle_cpu": idle_cpu,
            "icloud_zero_pull": icloud_audit,
            "artifacts": {
                "video": f"raw/{video_path.name}",
                "events": f"raw/{events_path.name}",
            },
            "minimal_record": minimal_record,
        }
    )
    if smoke_diagnostics is not None:
        result_doc["smoke_diagnostics"] = smoke_diagnostics

    result_path = results_dir / f"{tool_id}.json"
    result_path.write_text(json.dumps(result_doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    # Hash all raw recordings, events, results, and environment.json.
    evidence_files = [env_path, *sorted(raw_dir.glob("*")), *sorted(results_dir.glob("*.json"))]
    write_sha256sums(out_dir, evidence_files, out_dir / "SHA256SUMS.txt")
    return result_doc
