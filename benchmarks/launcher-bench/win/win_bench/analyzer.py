"""Pure-stdlib frame, optical sync bar, OCR, and UIA analyzer for Windows recordings."""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any, Callable, Iterable, Iterator

from launcher_bench.stats import (
    aggregate_trial_results,
    match_expected_in_top5,
    summarize_latencies,
)
from launcher_bench.sync_bar import decode_sync_bar_rgb

from .profiles import get_win_tool_profile

OCRBytesCallback = Callable[[bytes, int, int, tuple[float, float, float, float] | None], list[dict[str, Any] | str]]


def read_ppm_rgb(path: Path) -> tuple[int, int, bytes]:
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
    if pos < n and data[pos] in b" \t\r\n":
        pos += 1
    expected_bytes = width * height * 3
    payload = data[pos : pos + expected_bytes]
    if len(payload) < expected_bytes:
        raise ValueError(f"Truncated PPM pixel payload in {path}: got {len(payload)} < {expected_bytes}")
    return width, height, payload


def crop_rgb_bytes(
    rgb_bytes: bytes,
    width: int,
    height: int,
    roi_norm: tuple[float, float, float, float],
) -> tuple[bytes, int, int]:
    """Crop an RGB24 buffer to normalized top-left ROI coordinates without numpy."""
    rx, ry, rw, rh = roi_norm
    x0 = max(0, min(width - 1, int(rx * width)))
    y0 = max(0, min(height - 1, int(ry * height)))
    x1 = max(x0 + 1, min(width, int((rx + rw) * width)))
    y1 = max(y0 + 1, min(height, int((ry + rh) * height)))
    row_stride = width * 3
    crop_w = x1 - x0
    out = bytearray(crop_w * (y1 - y0) * 3)
    dst_stride = crop_w * 3
    for idx, y in enumerate(range(y0, y1)):
        src_start = y * row_stride + x0 * 3
        dst_start = idx * dst_stride
        out[dst_start : dst_start + dst_stride] = rgb_bytes[src_start : src_start + dst_stride]
    return bytes(out), crop_w, y1 - y0


def mean_abs_diff_bytes(a: bytes, b: bytes, stride: int = 1) -> float:
    """Compute mean absolute byte difference between two equal-sized RGB24 buffers."""
    if len(a) != len(b) or not a:
        return 255.0
    step = max(1, stride)
    if step == 1:
        total = sum(abs(x - y) for x, y in zip(a, b))
        return total / len(a)
    count = 0
    total = 0
    for idx in range(0, len(a), step):
        total += abs(a[idx] - b[idx])
        count += 1
    return total / count if count else 0.0


def iter_win_frames_from_dir(
    frames_dir: Path,
    default_fps: float = 60.0,
) -> Iterator[tuple[int, float, int, int, bytes, dict[str, Any]]]:
    """Yield (frame_index, pts_ms, width, height, rgb_bytes, meta) from .ppm frames."""
    frames_dir = frames_dir.resolve()
    meta_path = frames_dir / "frames_meta.json"
    meta_by_name: dict[str, dict[str, Any]] = {}
    if meta_path.is_file():
        meta_doc = json.loads(meta_path.read_text(encoding="utf-8-sig"))
        for entry in meta_doc.get("frames", []):
            fname = str(entry.get("filename", ""))
            if fname:
                meta_by_name[fname] = entry

    candidates = sorted(p for p in frames_dir.iterdir() if p.is_file() and p.suffix.lower() == ".ppm")
    for idx, fpath in enumerate(candidates):
        width, height, rgb = read_ppm_rgb(fpath)
        entry = meta_by_name.get(fpath.name, {})
        pts_ms = float(entry.get("pts_ms", idx * (1000.0 / default_fps)))
        yield idx, pts_ms, width, height, rgb, entry


def _extract_lines_from_meta(meta: dict[str, Any]) -> list[dict[str, Any] | str] | None:
    """Combine pre-extracted WinRT OCR and UIA text lines attached to a frame metadata entry."""
    ocr_lines = meta.get("ocr_lines")
    uia_lines = meta.get("uia_lines")
    if ocr_lines is None and uia_lines is None:
        return None
    combined: list[dict[str, Any] | str] = []
    if isinstance(ocr_lines, list):
        combined.extend(ocr_lines)
    if isinstance(uia_lines, list):
        # Preserve OCR order first so top-band input echo stripping stays deterministic.
        combined.extend(uia_lines)
    return combined


def _resolve_win_active_roi(
    events_doc: dict[str, Any],
    tool_id: str,
    roi_norm: tuple[float, float, float, float] | None,
    roi_auto: bool = False,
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
    return get_win_tool_profile(tool_id).default_roi_norm


def analyze_win_frame_stream(
    frames: Iterable[tuple[int, float, int, int, bytes, dict[str, Any]]],
    events_doc: dict[str, Any],
    tool_id: str,
    ocr_fn: OCRBytesCallback | None = None,
    roi_norm: tuple[float, float, float, float] | None = None,
    wake_diff_threshold: float = 6.0,
    results_diff_threshold: float = 1.5,
    strip_input_echo: bool = True,
    roi_auto: bool = False,
) -> dict[str, Any]:
    """Analyze Windows BitBlt PPM frames + optical sync bar + WinRT OCR/UIA observations."""
    profile = get_win_tool_profile(tool_id)
    active_roi = _resolve_win_active_roi(events_doc, tool_id, roi_norm, roi_auto=roi_auto)
    prefix = str(events_doc.get("prefix", profile.query_prefix))
    raw_events = sorted(events_doc.get("events", []), key=lambda e: float(e["t0_hotkey_ms"]))

    if not raw_events:
        raise ValueError("Windows events file contains zero scheduled trial events")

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
                "match_source": None,
                "_baseline_roi": None,
                "_last_ocr_roi": None,
            }
        )

    sync_offset_ms: float | None = None
    sync_decoded_frames = 0
    total_frames = 0
    trial_cursor = 0
    n_trials = len(trial_states)

    for _idx, pts_ms, width, height, rgb_bytes, meta in frames:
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

        roi_bytes, roi_w, roi_h = crop_rgb_bytes(rgb_bytes, width, height, active_roi)

        if frame_t_ms <= t0:
            state["_baseline_roi"] = roi_bytes
            continue

        if t0 < frame_t_ms <= t2:
            if state["t1_wake_ms"] is None and state["_baseline_roi"] is not None:
                if mean_abs_diff_bytes(roi_bytes, state["_baseline_roi"]) >= wake_diff_threshold:
                    state["t1_wake_ms"] = round(frame_t_ms, 2)
                    state["wake_ms"] = round(frame_t_ms - t0, 2)
            continue

        if t2 <= frame_t_ms <= td + 150.0 and state["t3_hit_ms"] is None:
            last_ocr_roi = state["_last_ocr_roi"]
            meta_lines = _extract_lines_from_meta(meta)
            should_check = (
                last_ocr_roi is None
                or mean_abs_diff_bytes(roi_bytes, last_ocr_roi) >= results_diff_threshold
                or bool(meta_lines)
            )
            if not should_check:
                continue

            state["_last_ocr_roi"] = roi_bytes
            lines: list[dict[str, Any] | str] = []
            match_source: str | None = None
            if ocr_fn is not None:
                lines = ocr_fn(roi_bytes, roi_w, roi_h, None)
                match_source = "ocr_callback"
            elif meta_lines is not None:
                lines = meta_lines
                has_ocr = bool(meta.get("ocr_lines"))
                has_uia = bool(meta.get("uia_lines"))
                if has_ocr and has_uia:
                    match_source = "winrt_ocr+uia"
                elif has_ocr:
                    match_source = "winrt_ocr"
                elif has_uia:
                    match_source = "uia"

            hit, top5 = match_expected_in_top5(
                lines,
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
                state["match_source"] = match_source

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
        sync_offset_ms=sync_offset_ms,
        detected_roi_norm=detected_roi_raw if isinstance(detected_roi_raw, list) and len(detected_roi_raw) == 4 else None,
        roi_clipped=bool(roi_clipped_raw) if roi_clipped_raw is not None else None,
    )


def analyze_win_observations(
    events_doc: dict[str, Any],
    tool_id: str,
    roi_norm: tuple[float, float, float, float] | None = None,
    strip_input_echo: bool = True,
    roi_auto: bool = False,
) -> dict[str, Any]:
    """Analyze pre-recorded Windows trial observations directly from events.json (no PPM frames)."""
    profile = get_win_tool_profile(tool_id)
    active_roi = _resolve_win_active_roi(events_doc, tool_id, roi_norm, roi_auto=roi_auto)
    prefix = str(events_doc.get("prefix", profile.query_prefix))
    raw_events = sorted(events_doc.get("events", []), key=lambda e: float(e["t0_hotkey_ms"]))
    if not raw_events:
        raise ValueError("Windows events file contains zero scheduled trial events")

    trial_states: list[dict[str, Any]] = []
    for ev in raw_events:
        t0 = float(ev["t0_hotkey_ms"])
        t2 = float(ev["t2_last_key_ms"])
        td = float(ev["t_dismiss_ms"])
        raw_t1 = ev.get("t1_wake_ms")
        t1 = float(raw_t1) if raw_t1 is not None else None
        wake_ms = round(t1 - t0, 2) if t1 is not None else None

        t3_hit: float | None = None
        search_ms: float | None = None
        hit = False
        top5: list[str] = []
        match_source: str | None = None

        for obs in sorted(ev.get("post_t2_observations", []), key=lambda o: float(o["t_ms"])):
            obs_t = float(obs["t_ms"])
            lines: list[dict[str, Any] | str] = []
            if isinstance(obs.get("ocr_lines"), list):
                lines.extend(obs["ocr_lines"])
            if isinstance(obs.get("uia_lines"), list):
                lines.extend(obs["uia_lines"])
            matched, candidate_top5 = match_expected_in_top5(
                lines,
                expected_filename=str(ev["expected_filename"]),
                query=str(ev["query"]),
                prefix=prefix,
                top_k=10,
                strip_input_echo=strip_input_echo,
            )
            top5 = candidate_top5
            if matched:
                t3_hit = round(obs_t, 2)
                search_ms = round(obs_t - t2, 2)
                hit = True
                match_source = str(obs.get("source") or "winrt_ocr+uia")
                break

        trial_states.append(
            {
                "trial_index": int(ev["trial_index"]),
                "round": int(ev.get("round", 1)),
                "query_id": str(ev["query_id"]),
                "category": str(ev["category"]),
                "query": str(ev["query"]),
                "expected_filename": str(ev["expected_filename"]),
                "capability_check": bool(ev.get("capability_check", False)),
                "t0_hotkey_ms": t0,
                "t2_last_key_ms": t2,
                "t_dismiss_ms": td,
                "t1_wake_ms": round(t1, 2) if t1 is not None else None,
                "t3_hit_ms": t3_hit,
                "wake_ms": wake_ms,
                "search_ms": search_ms,
                "hit": hit,
                "state_desync": bool(ev.get("state_desync", False)),
                "top5_lines": top5,
                "match_source": match_source,
            }
        )

    detected_roi_raw = events_doc.get("detected_roi_norm")
    roi_clipped_raw = events_doc.get("roi_clipped")
    return aggregate_trial_results(
        tool_id=tool_id,
        trial_states=trial_states,
        total_frames=int(events_doc.get("total_frames_captured", 0)),
        sync_decoded_frames=int(events_doc.get("sync_bar_decoded_frames", 0)),
        roi_norm=active_roi,
        detected_roi_norm=detected_roi_raw if isinstance(detected_roi_raw, list) and len(detected_roi_raw) == 4 else None,
        roi_clipped=bool(roi_clipped_raw) if roi_clipped_raw is not None else None,
    )


def analyze_win_recording(
    events_path: Path,
    tool_id: str,
    frames_dir: Path | None = None,
    roi_norm: tuple[float, float, float, float] | None = None,
    ocr_fn: OCRBytesCallback | None = None,
    strip_input_echo: bool = True,
    roi_auto: bool = False,
) -> dict[str, Any]:
    """Analyze a Windows recording directory (PPM keyframes + frames_meta.json) or events.json."""
    events_doc = json.loads(Path(events_path).read_text(encoding="utf-8-sig"))
    if frames_dir is not None and frames_dir.is_dir() and any(frames_dir.glob("*.ppm")):
        default_fps = float(events_doc.get("fps", 60.0))
        return analyze_win_frame_stream(
            iter_win_frames_from_dir(frames_dir, default_fps=default_fps),
            events_doc=events_doc,
            tool_id=tool_id,
            ocr_fn=ocr_fn,
            roi_norm=roi_norm,
            strip_input_echo=strip_input_echo,
            roi_auto=roi_auto,
        )
    return analyze_win_observations(
        events_doc=events_doc,
        tool_id=tool_id,
        roi_norm=roi_norm,
        strip_input_echo=strip_input_echo,
        roi_auto=roi_auto,
    )


__all__ = [
    "analyze_win_frame_stream",
    "analyze_win_observations",
    "analyze_win_recording",
    "crop_rgb_bytes",
    "iter_win_frames_from_dir",
    "mean_abs_diff_bytes",
    "read_ppm_rgb",
    "summarize_latencies",
]
