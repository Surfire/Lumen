"""Pure-stdlib latency statistics, Top-5 matching, and trial aggregation helpers."""

from __future__ import annotations

import math
from pathlib import Path
import re
from typing import Any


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
        in_top_band = (
            True
            if not (isinstance(first_bbox, list) and len(first_bbox) >= 2)
            else float(first_bbox[1]) < 0.25
        )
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


def aggregate_trial_results(
    tool_id: str,
    trial_states: list[dict[str, Any]],
    total_frames: int,
    sync_decoded_frames: int,
    roi_norm: tuple[float, float, float, float],
) -> dict[str, Any]:
    """Aggregate per-trial wake/search latencies and enforce Pinyin capability_gap rules."""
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
