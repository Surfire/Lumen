"""Frame-level pixel-diff and Vision OCR analyzer for black-box launcher recordings."""

from __future__ import annotations

import json
from pathlib import Path
import subprocess
from typing import Any, Callable, Iterable, Iterator

import numpy as np

from .helper import VisionOCRSession
from .profiles import get_tool_profile
from .stats import (
    aggregate_trial_results,
    match_expected_in_top5,
    percentile,
    summarize_latencies,
)
from .sync_bar import decode_sync_bar_rgb

OCRCallback = Callable[[np.ndarray, tuple[float, float, float, float] | None], list[dict[str, Any]]]
_aggregate_trial_results = aggregate_trial_results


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
    raw_rate = str(stream_info.get("r_frame_rate") or "60/1")
    try:
        num_s, den_s = raw_rate.split("/", 1)
        fallback_fps = max(1.0, float(num_s) / max(1.0, float(den_s)))
    except Exception:
        fallback_fps = 60.0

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
        timeout=240,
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
            pts_ms = pts_list[idx] if idx < len(pts_list) else idx * (1000.0 / fallback_fps)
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
    if a.shape[0] >= 32 and a.shape[1] >= 32:
        a = a[::4, ::4]
        b = b[::4, ::4]
    return float(np.mean(np.abs(a.astype(np.int16) - b.astype(np.int16))))


def _resolve_active_roi(
    events_doc: dict[str, Any],
    tool_id: str,
    roi_norm: tuple[float, float, float, float] | None,
    roi_auto: bool = False,
    fallback_roi: tuple[float, float, float, float] | None = None,
) -> tuple[float, float, float, float]:
    detected = events_doc.get("detected_roi_norm")
    detected_tuple: tuple[float, float, float, float] | None = None
    if isinstance(detected, (list, tuple)) and len(detected) == 4:
        vals = tuple(float(v) for v in detected)
        if vals[2] > 0 and vals[3] > 0:
            detected_tuple = vals  # type: ignore[assignment]
    if roi_auto and detected_tuple is not None:
        return detected_tuple
    if not roi_auto and roi_norm is not None:
        return roi_norm
    if detected_tuple is not None:
        return detected_tuple
    if fallback_roi is not None:
        return fallback_roi
    return get_tool_profile(tool_id).default_roi_norm


def analyze_frame_stream(
    frames: Iterable[tuple[int, float, int, int, bytes]],
    events_doc: dict[str, Any],
    tool_id: str,
    ocr_fn: OCRCallback,
    roi_norm: tuple[float, float, float, float] | None = None,
    wake_diff_threshold: float = 6.0,
    results_diff_threshold: float = 1.5,
    strip_input_echo: bool = True,
    default_prefix: str | None = None,
    roi_auto: bool = False,
) -> dict[str, Any]:
    """Analyze a sequential stream of RGB frames against trial event timestamps."""
    if roi_norm is not None and default_prefix is not None and not roi_auto:
        active_roi = _resolve_active_roi(events_doc, tool_id, roi_norm, roi_auto=False)
        fallback_prefix = default_prefix
    else:
        profile = get_tool_profile(tool_id)
        active_roi = _resolve_active_roi(
            events_doc, tool_id, roi_norm, roi_auto=roi_auto, fallback_roi=profile.default_roi_norm
        )
        fallback_prefix = profile.query_prefix if default_prefix is None else default_prefix
    prefix = str(events_doc.get("prefix", fallback_prefix))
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
                "state_desync": bool(ev.get("state_desync", False)),
                "top5_lines": [],
                "_baseline_roi": None,
                "_last_ocr_roi": None,
            }
        )

    sync_offset_ms: float | None = None
    first_sync_offset_ms: float | None = None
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
            if first_sync_offset_ms is None:
                first_sync_offset_ms = sync_offset_ms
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
                strip_h = max(1, roi_arr.shape[0] // 5)
                wake_diff = max(
                    _mean_abs_diff(roi_arr, state["_baseline_roi"]),
                    _mean_abs_diff(roi_arr[:strip_h], state["_baseline_roi"][:strip_h]),
                )
                if wake_diff >= wake_diff_threshold:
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
                    top_k=10,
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

    detected_roi_raw = events_doc.get("detected_roi_norm")
    roi_clipped_raw = events_doc.get("roi_clipped")
    return aggregate_trial_results(
        tool_id=tool_id,
        trial_states=trial_states,
        total_frames=total_frames,
        sync_decoded_frames=sync_decoded_frames,
        roi_norm=active_roi,
        sync_offset_ms=first_sync_offset_ms if first_sync_offset_ms is not None else sync_offset_ms,
        detected_roi_norm=detected_roi_raw if isinstance(detected_roi_raw, list) and len(detected_roi_raw) == 4 else None,
        roi_clipped=bool(roi_clipped_raw) if roi_clipped_raw is not None else None,
    )


def analyze_recording(
    events_path: Path,
    tool_id: str,
    video_path: Path | None = None,
    frames_dir: Path | None = None,
    roi_norm: tuple[float, float, float, float] | None = None,
    ocr_fn: OCRCallback | None = None,
    strip_input_echo: bool = True,
    default_prefix: str | None = None,
    roi_auto: bool = False,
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
            default_prefix=default_prefix,
            roi_auto=roi_auto,
        )

    with VisionOCRSession() as session:
        return analyze_frame_stream(
            frame_iter,
            events_doc=events_doc,
            tool_id=tool_id,
            ocr_fn=session.recognize_rgb,
            roi_norm=roi_norm,
            strip_input_echo=strip_input_echo,
            default_prefix=default_prefix,
            roi_auto=roi_auto,
        )
