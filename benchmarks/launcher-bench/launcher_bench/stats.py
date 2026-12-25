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


def _normalize_ocr_match_text(text: str) -> str:
    """Normalize OCR-introduced CJK inter-character spaces and fullwidth dash/dot punctuation."""
    out = _normalize_text(text)
    out = out.replace("．", ".").replace("·", "-").replace("–", "-").replace("—", "-")
    # Collapse spaces between CJK glyphs emitted by Windows zh-Hans-CN OCR (e.g. "财 务 报 告 - 5019").
    prev = None
    while prev != out:
        prev = out
        out = re.sub(r"([\u4e00-\u9fff])\s+([\u4e00-\u9fff])", r"\1\2", out)
    out = re.sub(r"([\u4e00-\u9fff])\s*-\s*([0-9a-zA-Z])", r"\1-\2", out)
    out = re.sub(r"([\u4e00-\u9fff])\s+([0-9a-zA-Z])", r"\1\2", out)
    out = re.sub(r"([\u4e00-\u9fff])一([0-9])", r"\1-\2", out)
    out = re.sub(r"\s*-\s*", "-", out)
    out = re.sub(r"\s*\.\s*", ".", out)
    return out


_WEB_FALLBACK_MARKERS = (
    "搜索 google",
    "search google",
    "搜索 bing",
    "search bing",
    "打开链接",
    "open link",
    "search the web",
    "search with",
    "在默认浏览器中打开",
    "在 microsoft edge 中搜索",
    "搜索 web",
    "open in default browser",
    "in finder",
    "search amazon",
    "search wikipedia",
    "ask ai",
    "search duckduckgo",
)


def _is_web_fallback_row(line_text: str, next_line_text: str = "") -> bool:
    """Return True if a result line or its subtitle represents a web-search/URL fallback."""
    cur_low = line_text.lower()
    nxt_low = next_line_text.lower()
    if "launcherbenchcorpus" in cur_low or "shard-" in cur_low or "launcherbenchcorpus" in nxt_low or "shard-" in nxt_low:
        return False
    cur_compact = re.sub(r"\s+", "", cur_low).replace("：", ":").replace("／", "/")
    nxt_compact = re.sub(r"\s+", "", nxt_low).replace("：", ":").replace("／", "/")
    if any(prefix in cur_compact for prefix in ("http://", "https://", "hps://", "htps://")):
        return True
    fallback_compact = (
        "在microsoftedge中",
        "microsoftedgeweb",
        "在默认浏览器中",
        "搜索google",
        "searchgoogle",
        "搜索bing",
        "searchbing",
        "搜索web",
        "打开链接",
        "openlink",
        "infinder",
        "searchamazon",
        "searchwikipedia",
    )
    if any(marker in cur_compact or marker in nxt_compact for marker in fallback_compact):
        return True
    return any(marker in cur_low for marker in _WEB_FALLBACK_MARKERS) or any(
        marker in nxt_low for marker in _WEB_FALLBACK_MARKERS
    )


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

    expected_low = expected_filename.lower()
    stem_low = Path(expected_filename).stem.lower()
    expected_norm = _normalize_ocr_match_text(expected_low)
    stem_norm = _normalize_ocr_match_text(stem_low)

    if strip_input_echo and entries:
        typed = _normalize_text(f"{prefix}{query}")
        typed_norm = _normalize_ocr_match_text(typed)
        query_only_norm = _normalize_ocr_match_text(query) if prefix else ""
        typed_prefix = typed_norm[:-1] if len(typed_norm) >= 6 else ""
        query_types_stem = bool(stem_norm and len(stem_norm) >= 5 and stem_norm in typed_norm)
        stripped_input_bar = False
        # 1. Strip any top input-bar band line (bbox[1] < 0.095) carrying query/stem echo
        #    so stray leading chrome badges (e.g. "+4" at y=0.002) never shield the input bar.
        if typed_norm:
            filtered_entries: list[tuple[str, list[float] | None]] = []
            for txt, bbox in entries:
                has_bbox = isinstance(bbox, list) and len(bbox) >= 2
                if has_bbox and float(bbox[1]) < 0.095:
                    ocr_norm = _normalize_ocr_match_text(txt)
                    if (
                        typed_norm in ocr_norm
                        or (query_only_norm and query_only_norm in ocr_norm)
                        or (typed_prefix and typed_prefix in ocr_norm)
                        or (query_types_stem and stem_norm in ocr_norm)
                    ):
                        stripped_input_bar = True
                        continue
                filtered_entries.append((txt, bbox))
            entries = filtered_entries
        # 2. Only run legacy leading-entry echo check when no y < 0.095 input bar was stripped,
        #    never strip a line containing an untyped full filename extension (e.g. ".txt"),
        #    and tighten near-echo slack to +2 when a bbox places the row in 0.095 <= y < 0.25.
        while entries and not stripped_input_bar:
            head_text, head_bbox = entries[0]
            head_norm = _normalize_text(head_text)
            head_ocr_norm = _normalize_ocr_match_text(head_text)
            if expected_low != typed and expected_low in head_norm:
                break
            has_bbox = isinstance(head_bbox, list) and len(head_bbox) >= 2
            bbox_y = float(head_bbox[1]) if has_bbox else 0.0
            in_input_band = has_bbox and bbox_y < 0.095
            in_top_band = True if not has_bbox else bbox_y < 0.25
            near_slack = 2 if (has_bbox and bbox_y >= 0.095) else 4
            exact_or_near_echo = bool(typed) and in_top_band and (
                head_norm == typed or (typed in head_norm and len(head_norm) <= len(typed) + near_slack)
            )
            chrome_echo = bool(typed_norm) and in_input_band and (
                typed_norm in head_ocr_norm or (typed_prefix and typed_prefix in head_ocr_norm)
            )
            if exact_or_near_echo or chrome_echo:
                entries = entries[1:]
                if not in_input_band:
                    break
            else:
                break

    top_texts = [text for text, _ in entries[:top_k]]
    for idx, line in enumerate(top_texts):
        next_line = top_texts[idx + 1] if idx + 1 < len(top_texts) else ""
        if _is_web_fallback_row(line, next_line):
            continue
        low = line.lower()
        norm = _normalize_ocr_match_text(line)
        if expected_low in low or (stem_low and stem_low in low):
            return True, top_texts
        if expected_norm in norm or (stem_norm and stem_norm in norm):
            return True, top_texts
    return False, top_texts


def aggregate_trial_results(
    tool_id: str,
    trial_states: list[dict[str, Any]],
    total_frames: int,
    sync_decoded_frames: int,
    roi_norm: tuple[float, float, float, float],
    sync_offset_ms: float | None = None,
    detected_roi_norm: tuple[float, float, float, float] | list[float] | None = None,
    roi_clipped: bool | None = None,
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

    state_desync_count = sum(1 for t in trial_states if bool(t.get("state_desync", False)))
    out: dict[str, Any] = {
        "tool": tool_id,
        "total_frames_analyzed": total_frames,
        "sync_bar_decoded_frames": sync_decoded_frames,
        "roi_norm": list(roi_norm),
        "state_desync_count": state_desync_count,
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
    if sync_offset_ms is not None:
        out["sync_offset_ms"] = round(float(sync_offset_ms), 3)
    if detected_roi_norm is not None:
        out["detected_roi_norm"] = [float(v) for v in detected_roi_norm]
    if roi_clipped is not None:
        out["roi_clipped"] = bool(roi_clipped)
    return out
