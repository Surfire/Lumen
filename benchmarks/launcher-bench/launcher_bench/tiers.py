"""Run tier selection, runtime defaults, and fail-fast smoke diagnostics."""

from __future__ import annotations

from typing import Any

RUN_TIERS: tuple[str, ...] = ("smoke", "quick", "full")

SMOKE_QUOTAS: tuple[tuple[str, int], ...] = (
    ("exact_ascii", 2),
    ("multiword_camelcase", 1),
    ("cjk_fullname", 1),
    ("pinyin_initials", 1),
)

QUICK_PER_CATEGORY = 5
QUICK_CATEGORY_ORDER: tuple[str, ...] = (
    "exact_ascii",
    "multiword_camelcase",
    "cjk_fullname",
    "pinyin_initials",
)


def resolve_tier_runtime_options(
    tier: str,
    tts_count: int | None = None,
    idle_seconds: float | None = None,
    cooldown_seconds: float | None = None,
) -> tuple[int, float, float]:
    """Resolve effective (tts_count, idle_seconds, cooldown_seconds) for a run tier."""
    if tier not in RUN_TIERS:
        raise ValueError(f"Unsupported run tier {tier!r}; expected one of {', '.join(RUN_TIERS)}")
    if tier == "smoke":
        # Smoke mode must finish fast and fail fast; always disable TTS/idle/cooldown waits.
        return 0, 0.0, 0.0
    if tier == "quick":
        eff_tts = 5 if tts_count is None else int(tts_count)
        eff_idle = 15.0 if idle_seconds is None else float(idle_seconds)
        eff_cooldown = 5.0 if cooldown_seconds is None else float(cooldown_seconds)
        return eff_tts, eff_idle, eff_cooldown
    # full
    eff_tts = 20 if tts_count is None else int(tts_count)
    eff_idle = 60.0 if idle_seconds is None else float(idle_seconds)
    eff_cooldown = 10.0 if cooldown_seconds is None else float(cooldown_seconds)
    return eff_tts, eff_idle, eff_cooldown


def _first_round_items(schedule: list[dict[str, Any]]) -> list[dict[str, Any]]:
    if not schedule:
        return []
    rounds = sorted({int(item.get("round", 1)) for item in schedule})
    first_round = rounds[0]
    return [item for item in schedule if int(item.get("round", 1)) == first_round]


def _reindex_trials(items: list[dict[str, Any]]) -> list[dict[str, Any]]:
    out: list[dict[str, Any]] = []
    for idx, item in enumerate(items, start=1):
        copy = dict(item)
        copy["trial_index"] = idx
        copy["round"] = 1
        out.append(copy)
    return out


def select_schedule_for_tier(
    schedule: list[dict[str, Any]],
    tier: str,
) -> list[dict[str, Any]]:
    """Select a deterministic subset of scheduled trials for smoke/quick/full tiers."""
    if tier not in RUN_TIERS:
        raise ValueError(f"Unsupported run tier {tier!r}; expected one of {', '.join(RUN_TIERS)}")
    if tier == "full":
        return [dict(item) for item in schedule]

    pool = _first_round_items(schedule)
    by_cat: dict[str, list[dict[str, Any]]] = {}
    for item in pool:
        by_cat.setdefault(str(item.get("category", "")), []).append(item)
    # Deterministic order within each category by query_id so runs are reproducible.
    for cat in by_cat:
        by_cat[cat].sort(key=lambda it: str(it.get("query_id", "")))

    selected: list[dict[str, Any]] = []
    if tier == "smoke":
        for cat, quota in SMOKE_QUOTAS:
            selected.extend(by_cat.get(cat, [])[:quota])
        if not selected and pool:
            selected = pool[:5]
        return _reindex_trials(selected)

    # quick: 5 deterministic queries per category x 1 round (20 trials for standard 4 categories).
    for cat in QUICK_CATEGORY_ORDER:
        selected.extend(by_cat.get(cat, [])[:QUICK_PER_CATEGORY])
    for cat in sorted(by_cat.keys()):
        if cat not in QUICK_CATEGORY_ORDER:
            selected.extend(by_cat[cat][:QUICK_PER_CATEGORY])
    return _reindex_trials(selected)


def _is_roi_clipped(roi: Any) -> bool:
    if not isinstance(roi, (list, tuple)) or len(roi) != 4:
        return False
    rx, ry, rw, rh = (float(v) for v in roi)
    if rx < -0.001 or ry < -0.001 or rx + rw > 1.001 or ry + rh > 1.001:
        return True
    if rw < 0.12 or rh < 0.08:
        return True
    return False


def evaluate_smoke_diagnostics(
    latency_analysis: dict[str, Any],
    events_doc: dict[str, Any] | None = None,
    require_sync_bar: bool = True,
) -> dict[str, Any]:
    """Evaluate fail-fast diagnostics for a smoke run.

    Diagnostic codes:
      - hotkey_not_triggering
      - sync_bar_unreadable
      - roi_clipped
      - state_desync
      - low_hit_rate
    """
    trials = list(latency_analysis.get("trials") or [])
    overall = latency_analysis.get("overall_excluding_capability_checks") or {}
    sync_decoded_frames = int(latency_analysis.get("sync_bar_decoded_frames", 0) or 0)

    wake_hits = sum(1 for t in trials if t.get("wake_ms") is not None)
    wake_rate = (wake_hits / len(trials)) if trials else 0.0
    hit_rate = float(overall.get("top5_hit_rate", 0.0) or 0.0)

    ev_list = list((events_doc or {}).get("events") or [])
    state_desync_count = sum(1 for t in trials if bool(t.get("state_desync", False)))
    if state_desync_count == 0 and ev_list:
        state_desync_count = sum(1 for e in ev_list if bool(e.get("state_desync", False)))

    roi_clipped = bool(latency_analysis.get("roi_clipped", False)) or bool(
        (events_doc or {}).get("roi_clipped", False)
    )
    detected_roi = (events_doc or {}).get("detected_roi_norm") or latency_analysis.get("detected_roi_norm")
    if not roi_clipped and detected_roi is not None:
        roi_clipped = _is_roi_clipped(detected_roi)
    if not roi_clipped and latency_analysis.get("roi_norm") is not None:
        roi_clipped = _is_roi_clipped(latency_analysis.get("roi_norm"))

    codes: list[str] = []
    details: dict[str, str] = {}

    if require_sync_bar and sync_decoded_frames == 0:
        codes.append("sync_bar_unreadable")
        details["sync_bar_unreadable"] = "Decoded 0 optical sync-bar frames from recording."
    if wake_rate < 1.0:
        codes.append("hotkey_not_triggering")
        details["hotkey_not_triggering"] = (
            f"Wake rate {wake_rate:.2%} ({wake_hits}/{len(trials)}) is below 100%."
        )
    if roi_clipped:
        codes.append("roi_clipped")
        details["roi_clipped"] = "Detected or configured launcher ROI appears clipped or too small."
    if state_desync_count > 0:
        codes.append("state_desync")
        details["state_desync"] = (
            f"{state_desync_count} trial(s) failed closed-loop pre-trial window dismissal."
        )
    if hit_rate < 0.8:
        codes.append("low_hit_rate")
        details["low_hit_rate"] = (
            f"Non-capability-check Top-5 hit rate {hit_rate:.2%} is below 80% threshold."
        )

    return {
        "ok": len(codes) == 0,
        "codes": codes,
        "metrics": {
            "sync_decoded_frames": sync_decoded_frames,
            "wake_rate": round(wake_rate, 4),
            "hit_rate_excluding_capability_checks": round(hit_rate, 4),
            "state_desync_count": state_desync_count,
            "trials_count": len(trials),
            "roi_clipped": roi_clipped,
        },
        "details": details,
    }
