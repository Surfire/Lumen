"""Surfire Shared Spec v1 dark/light SVG generator for launcher-bench results."""

from __future__ import annotations

from typing import Any
from xml.sax.saxutils import escape

THEMES: dict[str, dict[str, str]] = {
    "dark": {
        "canvas_bg": "#0D1117",
        "card_bg": "#161B22",
        "inset_bg": "#0D1117",
        "border": "#30363D",
        "track_bg": "#21262D",
        "muted_bar": "#484F58",
        "text_primary": "#E6EDF3",
        "text_muted": "#8B949E",
        "accent": "#38BDF8",
        "winner": "#22C55E",
        "fail": "#F85149",
        "warn": "#D29922",
        "pill_bg": "#161B22",
    },
    "light": {
        "canvas_bg": "#FFFFFF",
        "card_bg": "#F6F8FA",
        "inset_bg": "#FFFFFF",
        "border": "#D0D7DE",
        "track_bg": "#EAEEF2",
        "muted_bar": "#8C959F",
        "text_primary": "#1F2328",
        "text_muted": "#656D76",
        "accent": "#0284C7",
        "winner": "#16A34A",
        "fail": "#CF222E",
        "warn": "#9A6700",
        "pill_bg": "#F6F8FA",
    },
}


def _bar_width(value: float | None, max_value: float, max_bar_px: int) -> int:
    if value is None or max_value <= 0:
        return 0
    ratio = max(0.0, min(1.0, float(value) / float(max_value)))
    return max(10, round(ratio * max_bar_px))


def _truncate(text: str, max_chars: int) -> str:
    if len(text) <= max_chars:
        return text
    return text[: max_chars - 1] + "…"


def _choose_bar_fill(
    row: dict[str, Any],
    winner_tool: str | None,
    theme_palette: dict[str, str],
) -> tuple[str, str]:
    """Return (bar_fill_hex, value_text_hex) following Surfire Shared Spec v1."""
    if winner_tool is not None and row["tool"] == winner_tool:
        return theme_palette["winner"], theme_palette["winner"]
    if row["tool"] == "lumen":
        return theme_palette["accent"], theme_palette["accent"]
    return theme_palette["muted_bar"], theme_palette["text_primary"]


def _render_bar_card(
    lines: list[str],
    card_x: int,
    card_y: int,
    card_w: int,
    card_h: int,
    title: str,
    subtitle: str,
    rows: list[dict[str, Any]],
    value_getter: Any,
    text_getter: Any,
    winner_tool: str | None,
    callout_text: str,
    callout_color: str,
    palette: dict[str, str],
) -> None:
    inner_x = card_x + 18
    inner_w = card_w - 36
    right_x = card_x + card_w - 18

    lines.append(
        f'  <rect x="{card_x}" y="{card_y}" width="{card_w}" height="{card_h}" '
        f'rx="10" fill="{palette["card_bg"]}" stroke="{palette["border"]}" stroke-width="1"/>'
    )
    lines.append(
        f'  <text x="{inner_x}" y="{card_y + 26}" fill="{palette["text_primary"]}" '
        f'font-size="14" font-weight="700" class="sans">{escape(title)}</text>'
    )
    lines.append(
        f'  <text x="{inner_x}" y="{card_y + 44}" fill="{palette["text_muted"]}" '
        f'font-size="11" class="sans">{escape(subtitle)}</text>'
    )

    numeric_vals = [float(v) for v in (value_getter(r) for r in rows) if v is not None]
    max_val = max(numeric_vals) if numeric_vals else 1.0
    if max_val <= 0:
        max_val = 1.0

    row_start_y = card_y + 72
    row_pitch = 42

    for idx, row in enumerate(rows):
        ry = row_start_y + idx * row_pitch
        val = value_getter(row)
        val_text = text_getter(row)
        label = _truncate(str(row["label"]), 22)
        bar_fill, val_color = _choose_bar_fill(row, winner_tool, palette)
        if val is None:
            val_color = palette["text_muted"]

        label_weight = "600" if row["tool"] == "lumen" else "400"
        label_color = palette["text_primary"] if row["tool"] == "lumen" else palette["text_muted"]

        lines.append(
            f'  <text x="{inner_x}" y="{ry}" fill="{label_color}" '
            f'font-size="12" font-weight="{label_weight}" class="sans">{escape(label)}</text>'
        )
        lines.append(
            f'  <text x="{right_x}" y="{ry}" fill="{val_color}" '
            f'font-size="11.5" font-weight="600" text-anchor="end" class="mono">{escape(val_text)}</text>'
        )
        bar_y = ry + 8
        lines.append(
            f'  <rect x="{inner_x}" y="{bar_y}" width="{inner_w}" height="12" rx="4" fill="{palette["track_bg"]}"/>'
        )
        bw = _bar_width(val, max_val, inner_w)
        if bw > 0:
            lines.append(
                f'  <rect x="{inner_x}" y="{bar_y}" width="{bw}" height="12" rx="4" fill="{bar_fill}"/>'
            )

    callout_y = row_start_y + len(rows) * row_pitch + 4
    lines.append(
        f'  <rect x="{inner_x}" y="{callout_y}" width="{inner_w}" height="28" rx="6" '
        f'fill="{palette["inset_bg"]}" stroke="{palette["border"]}" stroke-width="1"/>'
    )
    lines.append(
        f'  <text x="{inner_x + inner_w // 2}" y="{callout_y + 18}" fill="{callout_color}" '
        f'font-size="10" text-anchor="middle" class="mono">{escape(_truncate(callout_text, 56))}</text>'
    )


def _render_status_card(
    lines: list[str],
    card_x: int,
    card_y: int,
    card_w: int,
    card_h: int,
    title: str,
    subtitle: str,
    rows: list[dict[str, Any]],
    callout_text: str,
    palette: dict[str, str],
) -> None:
    inner_x = card_x + 18
    inner_w = card_w - 36
    right_x = card_x + card_w - 18

    lines.append(
        f'  <rect x="{card_x}" y="{card_y}" width="{card_w}" height="{card_h}" '
        f'rx="10" fill="{palette["card_bg"]}" stroke="{palette["border"]}" stroke-width="1"/>'
    )
    lines.append(
        f'  <text x="{inner_x}" y="{card_y + 26}" fill="{palette["text_primary"]}" '
        f'font-size="14" font-weight="700" class="sans">{escape(title)}</text>'
    )
    lines.append(
        f'  <text x="{inner_x}" y="{card_y + 44}" fill="{palette["text_muted"]}" '
        f'font-size="11" class="sans">{escape(subtitle)}</text>'
    )

    row_start_y = card_y + 78
    row_pitch = 42
    pill_w = 114
    pill_h = 24
    pill_x = right_x - pill_w
    cpu_x = pill_x - 12

    for idx, row in enumerate(rows):
        ry = row_start_y + idx * row_pitch
        label = _truncate(str(row["label"]), 24)
        label_weight = "600" if row["tool"] == "lumen" else "400"
        label_color = palette["text_primary"] if row["tool"] == "lumen" else palette["text_muted"]

        idle_pct = row.get("idle_cpu_pct")
        cpu_txt = f"{idle_pct:.2f}% CPU" if idle_pct is not None else "TBD CPU"
        cpu_color = palette["accent"] if (idle_pct is not None and row["tool"] == "lumen") else palette["text_primary"]
        if idle_pct is None:
            cpu_color = palette["text_muted"]

        icloud_status = str(row.get("icloud_status") or "tbd")
        if icloud_status == "PASS":
            badge_text = "PASS"
            badge_color = palette["winner"]
        elif icloud_status == "FAIL":
            badge_text = "FAIL (Hydrated)"
            badge_color = palette["fail"]
        elif icloud_status == "not_tested":
            badge_text = "NOT TESTED"
            badge_color = palette["text_muted"]
        else:
            badge_text = "TBD"
            badge_color = palette["text_muted"]

        lines.append(
            f'  <text x="{inner_x}" y="{ry}" fill="{label_color}" '
            f'font-size="12" font-weight="{label_weight}" class="sans">{escape(label)}</text>'
        )
        lines.append(
            f'  <text x="{cpu_x}" y="{ry}" fill="{cpu_color}" '
            f'font-size="11.5" font-weight="600" text-anchor="end" class="mono">{escape(cpu_txt)}</text>'
        )
        pill_y = ry - 16
        lines.append(
            f'  <rect x="{pill_x}" y="{pill_y}" width="{pill_w}" height="{pill_h}" rx="12" '
            f'fill="{palette["inset_bg"]}" stroke="{badge_color}" stroke-width="1"/>'
        )
        lines.append(
            f'  <text x="{pill_x + pill_w // 2}" y="{ry}" fill="{badge_color}" '
            f'font-size="10.5" font-weight="600" text-anchor="middle" class="mono">{escape(badge_text)}</text>'
        )
        if idx + 1 < len(rows):
            sep_y = ry + 16
            lines.append(
                f'  <line x1="{inner_x}" y1="{sep_y}" x2="{right_x}" y2="{sep_y}" '
                f'stroke="{palette["border"]}" stroke-width="0.6" opacity="0.6"/>'
            )

    callout_y = card_y + 72 + len(rows) * row_pitch + 4
    lines.append(
        f'  <rect x="{inner_x}" y="{callout_y}" width="{inner_w}" height="28" rx="6" '
        f'fill="{palette["inset_bg"]}" stroke="{palette["border"]}" stroke-width="1"/>'
    )
    lines.append(
        f'  <text x="{inner_x + inner_w // 2}" y="{callout_y + 18}" fill="{palette["text_muted"]}" '
        f'font-size="10" text-anchor="middle" class="mono">{escape(_truncate(callout_text, 56))}</text>'
    )


def render_shootout_svg(summary: dict[str, Any], theme: str = "dark") -> str:
    """Render Surfire Shared Spec v1 dark or light SVG for the 4-axis shootout."""
    if theme not in THEMES:
        raise ValueError(f"Unsupported SVG theme {theme!r}; expected 'dark' or 'light'")
    palette = THEMES[theme]
    rows: list[dict[str, Any]] = summary.get("rows", [])
    is_synthetic = bool(summary.get("synthetic_fixture", False))
    corpus_label = summary.get("corpus_label", "500K APFS Files")

    n_rows = max(1, len(rows))
    card_w = 442
    card_h = 72 + n_rows * 42 + 48
    gap = 20
    margin_x = 28
    top_y = 84
    row2_y = top_y + card_h + 20
    footer_y1 = row2_y + card_h + 24
    footer_y2 = footer_y1 + 18
    canvas_w = 960
    canvas_h = footer_y2 + 18

    def min_winner(key: str, require_hit_rate: bool = False) -> str | None:
        candidates = []
        for r in rows:
            val = r.get(key)
            if val is None:
                continue
            if require_hit_rate and (r.get("hit_rate") or 0.0) < 0.90:
                continue
            candidates.append((float(val), r["tool"]))
        if not candidates:
            return None
        candidates.sort(key=lambda item: item[0])
        return candidates[0][1]

    hit_winner = min_winner("search_p95_ms", require_hit_rate=True)
    tts_winner = min_winner("tts_p95_s")
    mem_winner = min_winner("app_footprint_mib")

    wake_parts = [
        f"{r['short_label']} {r['wake_p95_ms']:.0f}ms"
        for r in rows
        if r.get("wake_p95_ms") is not None
    ]
    if wake_parts:
        wake_callout = "Wake p95: " + wake_parts[0]
        for part in wake_parts[1:]:
            candidate = f"{wake_callout} · {part}"
            if len(candidate) <= 54:
                wake_callout = candidate
            else:
                break
    else:
        wake_callout = "GUI Wake p95: TBD (pending local run)"

    mds_vals = [r["shared_mds_mib"] for r in rows if r.get("shared_mds_mib") is not None]
    if mds_vals:
        mds_callout = f"Shared macOS mds/mds_stores (separate): {max(mds_vals):.1f} MiB"
    else:
        mds_callout = "Shared macOS mds/mds_stores reported separately (TBD)"

    if is_synthetic:
        subtitle = f"SYNTHETIC FIXTURE (TEST OUTPUT ONLY) · {corpus_label} · Black-Box GUI Protocol"
        sub_color = palette["warn"]
        pill_text = "SYNTHETIC FIXTURE"
        pill_w = 170
        pill_border = palette["warn"]
        pill_text_color = palette["warn"]
    else:
        machine_summary = summary.get("machine_summary") or "macOS Same-Machine Black-Box Shootout"
        subtitle = f"{machine_summary} · {corpus_label} · Same-Layer GUI (docs/BENCHMARK.md)"
        sub_color = palette["text_muted"]
        pill_text = "MIT · Black-Box"
        pill_w = 152
        pill_border = palette["border"]
        pill_text_color = palette["accent"]

    aria_label = f"macOS Launcher Black-Box Shootout ({theme.title()} Theme)"
    lines = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{canvas_w}" height="{canvas_h}" '
        f'viewBox="0 0 {canvas_w} {canvas_h}" role="img" aria-label="{escape(aria_label)}">',
        "  <defs>",
        "    <style>",
        '      .sans { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; }',
        '      .mono { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }',
        "    </style>",
        "  </defs>",
        f'  <rect x="1" y="1" width="{canvas_w - 2}" height="{canvas_h - 2}" rx="14" '
        f'fill="{palette["canvas_bg"]}" stroke="{palette["border"]}" stroke-width="1.5"/>',
        f'  <text x="{margin_x}" y="40" fill="{palette["text_primary"]}" '
        f'font-size="20" font-weight="700" class="sans">macOS Launcher Black-Box Shootout (Same-Layer GUI)</text>',
        f'  <text x="{margin_x}" y="62" fill="{sub_color}" '
        f'font-size="11.5" font-weight="600" class="sans">{escape(subtitle)}</text>',
        f'  <rect x="{canvas_w - margin_x - pill_w}" y="22" width="{pill_w}" height="28" rx="14" '
        f'fill="{palette["pill_bg"]}" stroke="{pill_border}" stroke-width="1"/>',
        f'  <text x="{canvas_w - margin_x - pill_w // 2}" y="40" fill="{pill_text_color}" '
        f'font-size="11.5" font-weight="600" text-anchor="middle" class="mono">{escape(pill_text)}</text>',
    ]

    # Card 1: End-to-End File Hit p95
    _render_bar_card(
        lines,
        card_x=margin_x,
        card_y=top_y,
        card_w=card_w,
        card_h=card_h,
        title="1. End-to-End File Hit p95 (ms, lower is better)",
        subtitle="Last key -> target rendered in Top-5 (excludes capability_check)",
        rows=rows,
        value_getter=lambda r: r.get("search_p95_ms"),
        text_getter=lambda r: (
            f"{r['search_p95_ms']:.1f} ms · {round((r.get('hit_rate') or 0) * 100)}%"
            if r.get("search_p95_ms") is not None
            else "TBD"
        ),
        winner_tool=hit_winner,
        callout_text=wake_callout,
        callout_color=palette["accent"],
        palette=palette,
    )

    # Card 2: Time-to-Searchable p95
    _render_bar_card(
        lines,
        card_x=margin_x + card_w + gap,
        card_y=top_y,
        card_w=card_w,
        card_h=card_h,
        title="2. New-File Time-to-Searchable p95 (s, lower is better)",
        subtitle="20 uniquely named files · 2s spacing · 200ms poll · 30s cap",
        rows=rows,
        value_getter=lambda r: r.get("tts_p95_s"),
        text_getter=lambda r: (
            (f"{r['tts_p95_s']:.2f} s ({r['tts_timeout_pct']:.0f}% TO)"
             if (r.get("tts_timeout_pct") or 0) > 0
             else f"{r['tts_p95_s']:.2f} s")
            if r.get("tts_p95_s") is not None
            else "TBD"
        ),
        winner_tool=tts_winner,
        callout_text="Live file create -> GUI Top-5 hit (30s timeout cap)",
        callout_color=palette["text_muted"],
        palette=palette,
    )

    # Card 3: Process-Group Footprint
    _render_bar_card(
        lines,
        card_x=margin_x,
        card_y=row2_y,
        card_w=card_w,
        card_h=card_h,
        title="3. App Process-Group Footprint (MiB, lower is better)",
        subtitle="Main + helper/Electron physical footprint (shared mds excluded)",
        rows=rows,
        value_getter=lambda r: r.get("app_footprint_mib"),
        text_getter=lambda r: (
            (
                f"{r['app_footprint_mib']:.1f} MiB ({int(r['app_process_count'])}p)"
                if int(r.get("app_process_count") or 0) > 1
                else f"{r['app_footprint_mib']:.1f} MiB"
            )
            if r.get("app_footprint_mib") is not None
            else "TBD"
        ),
        winner_tool=mem_winner,
        callout_text=mds_callout,
        callout_color=palette["accent"],
        palette=palette,
    )

    # Card 4: Idle %CPU & iCloud SF_DATALESS Zero-Pull
    _render_status_card(
        lines,
        card_x=margin_x + card_w + gap,
        card_y=row2_y,
        card_w=card_w,
        card_h=card_h,
        title="4. 60s Idle CPU & iCloud SF_DATALESS Zero-Pull",
        subtitle="Steady-state idle %CPU and dataless/st_blocks hydration check",
        rows=rows,
        callout_text="Pinyin: capability_gap only (excluded from speedup)",
        palette=palette,
    )

    footer_1_parts = [
        "Out of Scope: Third-party SaaS extensions (Raycast Store / Alfred Workflows), system settings, cloud sync."
    ]
    merge_meta = summary.get("merge_meta") or {}
    if merge_meta.get("os_minor_drift"):
        vers = "/".join(merge_meta.get("os_versions") or [])
        footer_1_parts.append(f"OS minor drift: {vers}")
    footer_1 = " · ".join(footer_1_parts)

    stamp_parts = []
    for r in rows:
        if r.get("status") == "TBD":
            continue
        tok = r["short_label"]
        if r.get("version"):
            tok += f" {r['version']}"
        if r.get("build"):
            tok += f" (b{r['build']})"
        if r.get("measured_at"):
            tok += f" {str(r['measured_at'])[:10]}"
        stamp_parts.append(tok)
    if stamp_parts:
        footer_2 = _truncate("Measured: " + " · ".join(stamp_parts), 132)
    else:
        footer_2 = (
            "Reproduce: launcher-bench prepare --entries 500000 -> run --tool <name> -> compare "
            "(SHA256SUMS.txt verified)"
        )
    lines.append(
        f'  <text x="{margin_x}" y="{footer_y1}" fill="{palette["text_muted"]}" '
        f'font-size="10.5" class="sans">{escape(footer_1)}</text>'
    )
    lines.append(
        f'  <text x="{margin_x}" y="{footer_y2}" fill="{palette["text_muted"]}" '
        f'font-size="10.5" class="mono">{escape(footer_2)}</text>'
    )
    lines.append("</svg>\n")
    return "\n".join(lines)
