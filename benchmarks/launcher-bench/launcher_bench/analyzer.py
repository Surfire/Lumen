"""Frame-level pixel-diff and Vision OCR analyzer for black-box launcher recordings."""

from __future__ import annotations

import json
import math
from pathlib import Path
import re
import subprocess
from typing import Any, Callable, Iterable, Iterator

import numpy as np

from .helper import VisionOCRSession
from .profiles import get_tool_profile
from .sync_bar import decode_sync_bar_rgb

OCRCallback = Callable[[np.ndarray, tuple[float, float, float, float] | None], list[dict[str, Any]]]


def percentile(sorted_values: list[float], q: float) -> float | None:
    """Compute exact nearest-rank percentile (matching scripts/benchmark.py)."""
    if not sorted_values:
        return None
    idx = max(0, min(len(sorted_values) - 1, math.ceil(q * len(sorted_values)) - 1))
    return round(float(sorted_values[idx]), 2)


def summarize_latencies(values: list[float]) -> dict[str, Any]:
    """Compute p50/p95/p99/min/max summary over millisecond latency samples."""
    if not values:
        return {
            "samples": 0,
            "p50_ms": None,
            "p95_ms": None,
            "p99_ms": None,
            "min_ms": None,
            "max_ms": None,
        }
    ordered = sorted(float(v) for v in values)
    mid = len(ordered) // 2
    p50 = ordered[mid] if len(ordered) % 2 == 1 else (ordered[mid - 1] + ordered[mid]) * 0.5
    return {
        "samples": len(ordered),
        "p50_ms": round(p50, 2),
        "p95_ms": percentile(ordered, 0.95),
        "p99_ms": percentile(ordered, 0.99),
        "min_ms": round(ordered[0], 2),
        "max_ms": round(ordered[-1], 2),
    }


def _normalize_text(text: str) -> str:
    return re.sub(r"\s+", " ", text.strip().lower())


def match_expected_in_top5(
    ocr_lines: list[dict[str, Any] | str],
    expected_filename: str,
    query: str,
    prefix: str = "",
    top_k: int = 5,
    strip_input_echo: bool = True,
) -> tuple[bool, list[str]]:
    """Check whether expected_filename (or its unique stem) appears in Top-K result lines."""
    entries: list[tuple[str, list[float] | None]] = []
    for item in ocr_lines:
        if isinstance(item, str):
            txt = item.strip()
            bbox = None
        else:
            txt = str(item.get("text", "")).strip()
            bbox = item.get("bbox")
        if txt:
            entries.append((txt, bbox))

    if strip_input_echo and entries:
        typed = _normalize_text(f"{prefix}{query}")
        first_norm = _normalize_text(entries[0][0])
        first_bbox = entries[0][1]
        in_top_band = True if not (isinstance(first_bbox, list) and len(first_bbox) >= 2) else float(first_bbox[1]) < 0.25
        looks_like_echo = bool(typed) and in_top_band and (
            first_norm == typed or (typed in first_norm and len(first_norm) <= len(typed) + 4)
        )
        if looks_like_echo:
            entries = entries[1:]

    top_texts = [text for text, _ in entries[:top_k]]
    expected_low = expected_filename.lower()
    stem_low = Path(expected_filename).stem.lower()
    for line in top_texts:
        low = line.lower()
        if expected_low in low or (stem_low and stem_low in low):
            return True, top_texts
    return False, top_texts


def _read_ppm_rgb(path: Path) -> tuple[int, int, bytes]:
    """Read a binary P6 PPM image in pure Python."""
    data = path.read_bytes()
    if not data.startswith(b"P6"):
        raise ValueError(f"Unsupported PPM format (expected P6): {path}")

    pos = 2
    tokens: list[bytes] = []
    n = len(data)
    while len(tokens) < 3 and pos < n:
        while pos < n and data[pos] in b" \t\r\n":
            pos += 1
        if pos < n and data[pos] == ord("#"):
            while pos < n and data[pos] not in b"\r\n":
                pos += 1
            continue
        start = pos
        while pos < n and data[pos] not in b" \t\r\n#":
            pos += 1
        if pos > start:
            tokens.append(data[start:pos])

    if len(tokens) != 3:
        raise ValueError(f"Malformed PPM header: {path}")
    width, height, maxval = int(tokens[0]), int(tokens[1]), int(tokens[2])
    if maxval != 255:
        raise ValueError(f"Unsupported PPM maxval={maxval} (expected 255): {path}")
    # Exactly one whitespace byte separates maxval from raw pixel data.
    if pos < n and data[pos] in b" \t\r\n":
        pos += 1
    expected_bytes = width * height * 3
    payload = data[pos : pos + expected_bytes]
    if len(payload) < expected_bytes:
        raise ValueError(f"Truncated PPM pixel payload in {path}: got {len(payload)} < {expected_bytes}")
    return width, height, payload


def _decode_png_via_ffmpeg(path: Path) -> tuple[int, int, bytes]:
    probe = subprocess.run(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "json",
            str(path),
        ],
        capture_output=True,
        text=True,
        timeout=10,
        check=True,
    )
    info = json.loads(probe.stdout)["streams"][0]
    width, height = int(info["width"]), int(info["height"])
    raw = subprocess.check_output(
        ["ffmpeg", "-v", "error", "-i", str(path), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"],
        timeout=15,
    )
    return width, height, raw[: width * height * 3]


def iter_frames_from_dir(
    frames_dir: Path,
    default_fps: float = 60.0,
) -> Iterator[tuple[int, float, int, int, bytes]]:
    """Yield (frame_index, pts_ms, width, height, rgb_bytes) from .ppm/.png files in a directory."""
    frames_dir = frames_dir.resolve()
    meta_path = frames_dir / "frames_meta.json"
    pts_by_name: dict[str, float] = {}
    if meta_path.is_file():
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        for entry in meta.get("frames", []):
            pts_by_name[str(entry["filename"])] = float(entry["pts_ms"])

    candidates = sorted(
        p for p in frames_dir.iterdir() if p.is_file() and p.suffix.lower() in {".ppm", ".png"}
    )
    for idx, fpath in enumerate(candidates):
        if fpath.suffix.lower() == ".ppm":
            width, height, rgb = _read_ppm_rgb(fpath)
        else:
            width, height, rgb = _decode_png_via_ffmpeg(fpath)
        pts_ms = pts_by_name.get(fpath.name, idx * (1000.0 / default_fps))
        yield idx, pts_ms, width, height, rgb


def iter_frames_from_video(video_path: Path) -> Iterator[tuple[int, float, int, int, bytes]]:
    """Stream RGB24 frames from an .mp4 video alongside ffprobe PTS timestamps."""
    video_path = video_path.resolve()
    if not video_path.is_file():
        raise FileNotFoundError(f"Video file not found: {video_path}")

    stream_probe = subprocess.run(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate",
            "-of",
            "json",
            str(video_path),
        ],
        capture_output=True,
        text=True,
        timeout=30,
        check=True,
    )
    stream_info = json.loads(stream_probe.stdout)["streams"][0]
    width = int(stream_info["width"])
    height = int(stream_info["height"])

    pts_probe = subprocess.run(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "frame=best_effort_timestamp_time,pts_time",
            "-of",
            "json",
            str(video_path),
        ],
        capture_output=True,
        text=True,
        timeout=60,
        check=True,
    )
    pts_frames = json.loads(pts_probe.stdout).get("frames", [])
    pts_list: list[float] = []
    for item in pts_frames:
        raw_t = item.get("pts_time") or item.get("best_effort_timestamp_time")
        if raw_t is not None:
            pts_list.append(float(raw_t) * 1000.0)

    frame_bytes = width * height * 3
    proc = subprocess.Popen(
        [
            "ffmpeg",
            "-v",
            "error",
            "-i",
            str(video_path),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-",
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    try:
        idx = 0
        assert proc.stdout is not None
        while True:
            chunk = proc.stdout.read(frame_bytes)
            if not chunk or len(chunk) < frame_bytes:
                break
            pts_ms = pts_list[idx] if idx < len(pts_list) else idx * (1000.0 / 60.0)
            yield idx, pts_ms, width, height, chunk
            idx += 1
    finally:
        if proc.stdout:
            proc.stdout.close()
        stderr_data = proc.stderr.read().decode("utf-8", errors="replace") if proc.stderr else ""
        if proc.stderr:
            proc.stderr.close()
        rc = proc.wait(timeout=10)
        if rc != 0:
            raise RuntimeError(f"ffmpeg failed decoding {video_path}: {stderr_data.strip()}")


def _crop_roi(rgb_arr: np.ndarray, roi_norm: tuple[float, float, float, float]) -> np.ndarray:
    height, width, _ = rgb_arr.shape
    rx, ry, rw, rh = roi_norm
    x0 = max(0, min(width - 1, int(rx * width)))
    y0 = max(0, min(height - 1, int(ry * height)))
    x1 = max(x0 + 1, min(width, int((rx + rw) * width)))
    y1 = max(y0 + 1, min(height, int((ry + rh) * height)))
    return rgb_arr[y0:y1, x0:x1]


def _mean_abs_diff(a: np.ndarray, b: np.ndarray) -> float:
    if a.shape != b.shape:
        return 255.0
    return float(np.mean(np.abs(a.astype(np.int16) - b.astype(np.int16))))


def analyze_frame_stream(
    frames: Iterable[tuple[int, float, int, int, bytes]],
    events_doc: dict[str, Any],
    tool_id: str,
    ocr_fn: OCRCallback,
    roi_norm: tuple[float, float, float, float] | None = None,
    wake_diff_threshold: float = 6.0,
    results_diff_threshold: float = 1.5,
    strip_input_echo: bool = True,
) -> dict[str, Any]:
    """Analyze a sequential stream of RGB frames against trial event timestamps."""
    profile = get_tool_profile(tool_id)
    active_roi = roi_norm or profile.default_roi_norm
    prefix = str(events_doc.get("prefix", profile.query_prefix))
    raw_events = sorted(events_doc.get("events", []), key=lambda e: int(e["t0_hotkey_ms"]))

    if not raw_events:
        raise ValueError("Events file contains zero scheduled trial events")

    trial_states: list[dict[str, Any]] = []
    for ev in raw_events:
        trial_states.append(
            {
                "trial_index": int(ev["trial_index"]),
                "round": int(ev.get("round", 1)),
                "query_id": str(ev["query_id"]),
                "category": str(ev["category"]),
                "query": str(ev["query"]),
                "expected_filename": str(ev["expected_filename"]),
                "capability_check": bool(ev.get("capability_check", False)),
                "t0_hotkey_ms": float(ev["t0_hotkey_ms"]),
                "t2_last_key_ms": float(ev["t2_last_key_ms"]),
                "t_dismiss_ms": float(ev["t_dismiss_ms"]),
                "t1_wake_ms": None,
                "t3_hit_ms": None,
                "wake_ms": None,
                "search_ms": None,
                "hit": False,
                "top5_lines": [],
                "_baseline_roi": None,
                "_last_ocr_roi": None,
            }
        )

    sync_offset_ms: float | None = None
    sync_decoded_frames = 0
    total_frames = 0
    trial_cursor = 0
    n_trials = len(trial_states)

    for _frame_idx, pts_ms, width, height, rgb_bytes in frames:
        total_frames += 1
        decoded_ms = decode_sync_bar_rgb(rgb_bytes, width, height)
        if decoded_ms is not None:
            sync_decoded_frames += 1
            sync_offset_ms = float(decoded_ms) - pts_ms
            frame_t_ms = float(decoded_ms)
        elif sync_offset_ms is not None:
            frame_t_ms = pts_ms + sync_offset_ms
        else:
            frame_t_ms = pts_ms

        while trial_cursor < n_trials and frame_t_ms > trial_states[trial_cursor]["t_dismiss_ms"] + 150.0:
            trial_states[trial_cursor].pop("_baseline_roi", None)
            trial_states[trial_cursor].pop("_last_ocr_roi", None)
            trial_cursor += 1

        if trial_cursor >= n_trials:
            continue

        state = trial_states[trial_cursor]
        t0 = state["t0_hotkey_ms"]
        t2 = state["t2_last_key_ms"]
        td = state["t_dismiss_ms"]

        rgb_arr = np.frombuffer(rgb_bytes, dtype=np.uint8).reshape((height, width, 3))
        roi_arr = _crop_roi(rgb_arr, active_roi)

        if frame_t_ms <= t0:
            state["_baseline_roi"] = roi_arr.copy()
            continue

        if t0 < frame_t_ms <= t2:
            if state["t1_wake_ms"] is None and state["_baseline_roi"] is not None:
                if _mean_abs_diff(roi_arr, state["_baseline_roi"]) >= wake_diff_threshold:
                    state["t1_wake_ms"] = round(frame_t_ms, 2)
                    state["wake_ms"] = round(frame_t_ms - t0, 2)
            continue

        if t2 <= frame_t_ms <= td + 150.0 and state["t3_hit_ms"] is None:
            last_ocr_roi = state["_last_ocr_roi"]
            should_ocr = last_ocr_roi is None or _mean_abs_diff(roi_arr, last_ocr_roi) >= results_diff_threshold
            if should_ocr:
                state["_last_ocr_roi"] = roi_arr.copy()
                # Note: pass full RGB array if OCR expects normalized full-frame ROI, OR cropped ROI directly.
                # When passing cropped roi_arr, pass roi_norm=None so OCR runs cleanly on just the cropped region!
                ocr_lines = ocr_fn(roi_arr, None)
                hit, top5 = match_expected_in_top5(
                    ocr_lines,
                    expected_filename=state["expected_filename"],
                    query=state["query"],
                    prefix=prefix,
                    top_k=5,
                    strip_input_echo=strip_input_echo,
                )
                state["top5_lines"] = top5
                if hit:
                    state["t3_hit_ms"] = round(frame_t_ms, 2)
                    state["search_ms"] = round(frame_t_ms - t2, 2)
                    state["hit"] = True

    for state in trial_states:
        state.pop("_baseline_roi", None)
        state.pop("_last_ocr_roi", None)

    return _aggregate_trial_results(
        tool_id=tool_id,
        trial_states=trial_states,
        total_frames=total_frames,
        sync_decoded_frames=sync_decoded_frames,
        roi_norm=active_roi,
    )


def _aggregate_trial_results(
    tool_id: str,
    trial_states: list[dict[str, Any]],
    total_frames: int,
    sync_decoded_frames: int,
    roi_norm: tuple[float, float, float, float],
) -> dict[str, Any]:
    by_category: dict[str, list[dict[str, Any]]] = {}
    for t in trial_states:
        by_category.setdefault(t["category"], []).append(t)

    categories_out: dict[str, Any] = {}
    for cat, items in by_category.items():
        cap_check = any(item["capability_check"] for item in items)
        wake_vals = [item["wake_ms"] for item in items if item["wake_ms"] is not None]
        hit_vals = [item["search_ms"] for item in items if item["hit"] and item["search_ms"] is not None]
        hits = sum(1 for item in items if item["hit"])
        samples = len(items)
        hit_rate = round(hits / samples, 4) if samples else 0.0
        is_cap_gap = cap_check and hits == 0
        categories_out[cat] = {
            "samples": samples,
            "hits": hits,
            "misses": samples - hits,
            "top5_hit_rate": hit_rate,
            "capability_check": cap_check,
            "status": "capability_gap" if is_cap_gap else "ok",
            "wake_latency_ms": summarize_latencies(wake_vals),
            "search_to_screen_ms": (
                {
                    "samples": 0,
                    "p50_ms": None,
                    "p95_ms": None,
                    "p99_ms": None,
                    "min_ms": None,
                    "max_ms": None,
                }
                if is_cap_gap
                else summarize_latencies(hit_vals)
            ),
        }

    standard_trials = [t for t in trial_states if not t["capability_check"]]
    std_wake = [t["wake_ms"] for t in standard_trials if t["wake_ms"] is not None]
    std_hits = [t["search_ms"] for t in standard_trials if t["hit"] and t["search_ms"] is not None]
    std_hit_count = sum(1 for t in standard_trials if t["hit"])
    std_samples = len(standard_trials)

    return {
        "tool": tool_id,
        "total_frames_analyzed": total_frames,
        "sync_bar_decoded_frames": sync_decoded_frames,
        "roi_norm": list(roi_norm),
        "overall_excluding_capability_checks": {
            "samples": std_samples,
            "hits": std_hit_count,
            "misses": std_samples - std_hit_count,
            "top5_hit_rate": round(std_hit_count / std_samples, 4) if std_samples else 0.0,
            "wake_latency_ms": summarize_latencies(std_wake),
            "search_to_screen_ms": summarize_latencies(std_hits),
        },
        "categories": categories_out,
        "trials": trial_states,
    }


def analyze_recording(
    events_path: Path,
    tool_id: str,
    video_path: Path | None = None,
    frames_dir: Path | None = None,
    roi_norm: tuple[float, float, float, float] | None = None,
    ocr_fn: OCRCallback | None = None,
    strip_input_echo: bool = True,
) -> dict[str, Any]:
    """Analyze either a recorded .mp4 video or a directory of frames alongside events.json."""
    if (video_path is None) == (frames_dir is None):
        raise ValueError("Provide exactly one of video_path or frames_dir")

    events_doc = json.loads(Path(events_path).read_text(encoding="utf-8"))
    default_fps = float(events_doc.get("fps", 60.0))

    if frames_dir is not None:
        frame_iter = iter_frames_from_dir(frames_dir, default_fps=default_fps)
    else:
        assert video_path is not None
        frame_iter = iter_frames_from_video(video_path)

    if ocr_fn is not None:
        return analyze_frame_stream(
            frame_iter,
            events_doc=events_doc,
            tool_id=tool_id,
            ocr_fn=ocr_fn,
            roi_norm=roi_norm,
            strip_input_echo=strip_input_echo,
        )

    with VisionOCRSession() as session:
        return analyze_frame_stream(
            frame_iter,
            events_doc=events_doc,
            tool_id=tool_id,
            ocr_fn=session.recognize_rgb,
            roi_norm=roi_norm,
            strip_input_echo=strip_input_echo,
        )
