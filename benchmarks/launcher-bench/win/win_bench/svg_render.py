"""Surfire Shared Spec v1 dark/light SVG generator for Windows launcher-bench results."""

from __future__ import annotations

from typing import Any
from xml.sax.saxutils import escape

from launcher_bench.svg_render import THEMES, _bar_width, _render_bar_card, _truncate


def _choose_win_bar_fill(
    row: dict[str, Any],
    winner_tool: str | None,
    palette: dict[str, str],
) -> tuple[str, str]:
    """Highlight winner in green and lumen-win in accent (never hides competitor wins)."""
    if winner_tool is not None and row["tool"] == winner_tool:
        return palette["winner"], palette["winner"]
    if row["tool"] == "lumen-win":
        return palette["accent"], palette["accent"]
    return palette["muted_bar"], palette["text_primary"]


def _render_win_bar_card(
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
    # Temporarily map lumen-win styling via shared helper where convenient;
    # draw directly when lumen-win accent differs from macOS tool id "lumen".
    if all(r["tool"] != "lumen-win" for r in rows):
        _render_bar_card(
            lines,
            card_x=card_x,
            card_y=card_y,
            card_w=card_w,
            card_h=card_h,
            title=title,
            subtitle=subtitle,
            rows=rows,
            value_getter=value_getter,
            text_getter=text_getter,
            winner_tool=winner_tool,
            callout_text=callout_text,
            callout_color=callout_color,
            palette=palette,
        )
        return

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
    row_pitch = 44

    for idx, row in enumerate(rows):
        ry = row_start_y + idx * row_pitch
        val = value_getter(row)
        val_text = text_getter(row)
        label = _truncate(str(row["label"]), 24)
        bar_fill, val_color = _choose_win_bar_fill(row, winner_tool, palette)
        if val is None:
            val_color = palette["text_muted"]

        label_weight = "600" if row["tool"] == "lumen-win" else "400"
        label_color = palette["text_primary"] if row["tool"] == "lumen-win" else palette["text_muted"]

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
        f'font-size="10" text-anchor="middle" class="mono">{escape(_truncate(callout_text, 62))}</text>'
    )


def _render_win_status_card(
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
    row_pitch = 44
    pill_w = 88
    pill_h = 24
    pill_x = right_x - pill_w
    metrics_x = pill_x - 10

    for idx, row in enumerate(rows):
        ry = row_start_y + idx * row_pitch
        label = _truncate(str(row["label"]), 22)
        label_weight = "600" if row["tool"] == "lumen-win" else "400"
        label_color = palette["text_primary"] if row["tool"] == "lumen-win" else palette["text_muted"]

        idle_pct = row.get("idle_cpu_pct")
        inst_mb = row.get("installer_mb") if row.get("installer_mb") is not None else row.get("install_mb")
        cpu_part = f"{idle_pct:.2f}% CPU" if idle_pct is not None else "TBD CPU"
        pkg_part = f"{inst_mb:.1f} MB" if inst_mb is not None else "TBD MB"
        metric_txt = f"{cpu_part} · {pkg_part}"
        metric_color = (
            palette["accent"]
            if (idle_pct is not None and row["tool"] == "lumen-win")
            else (palette["text_primary"] if idle_pct is not None or inst_mb is not None else palette["text_muted"])
        )

        pinyin_raw = str(row.get("pinyin_status") or "TBD")
        if pinyin_raw == "Capability Gap":
            badge_text = "CAP. GAP"
            badge_color = palette["warn"]
        elif pinyin_raw == "TBD":
            badge_text = "TBD"
            badge_color = palette["text_muted"]
        else:
            badge_text = "PASS"
            badge_color = palette["winner"]

        lines.append(
            f'  <text x="{inner_x}" y="{ry}" fill="{label_color}" '
            f'font-size="12" font-weight="{label_weight}" class="sans">{escape(label)}</text>'
        )
        lines.append(
            f'  <text x="{metrics_x}" y="{ry}" fill="{metric_color}" '
            f'font-size="10.5" font-weight="600" text-anchor="end" class="mono">{escape(metric_txt)}</text>'
        )
        pill_y = ry - 16
        lines.append(
            f'  <rect x="{pill_x}" y="{pill_y}" width="{pill_w}" height="{pill_h}" rx="12" '
            f'fill="{palette["inset_bg"]}" stroke="{badge_color}" stroke-width="1"/>'
        )
        lines.append(
            f'  <text x="{pill_x + pill_w // 2}" y="{ry}" fill="{badge_color}" '
            f'font-size="10" font-weight="600" text-anchor="middle" class="mono">{escape(badge_text)}</text>'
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
        f'font-size="10" text-anchor="middle" class="mono">{escape(_truncate(callout_text, 62))}</text>'
    )


def render_win_shootout_svg(summary: dict[str, Any], theme: str = "dark") -> str:
    """Render Surfire Shared Spec v1 dark or light SVG for Windows-only launcher results."""
    if theme not in THEMES:
        raise ValueError(f"Unsupported SVG theme {theme!r}; expected 'dark' or 'light'")
    palette = THEMES[theme]
    rows: list[dict[str, Any]] = summary.get("rows", [])
    is_synthetic = bool(summary.get("synthetic_fixture", False))
    corpus_label = summary.get("corpus_label", "500K NTFS Files")

    n_rows = max(1, len(rows))
    card_w = 442
    card_h = 72 + n_rows * 44 + 48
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
    wake_winner = min_winner("wake_p95_ms")
    mem_winner = min_winner("total_private_ws_mib")

    search_idx_vals = [r["shared_windows_search_mib"] for r in rows if r.get("shared_windows_search_mib") is not None]
    if search_idx_vals:
        wsearch_callout = f"Shared SearchIndexer.exe (separate): {max(search_idx_vals):.1f} MiB"
    else:
        wsearch_callout = "Shared SearchIndexer.exe reported separately (TBD)"

    if is_synthetic:
        subtitle = f"SYNTHETIC FIXTURE (TEST OUTPUT ONLY) · {corpus_label} · Windows Black-Box"
        sub_color = palette["warn"]
        pill_text = "SYNTHETIC FIXTURE"
        pill_w = 170
        pill_border = palette["warn"]
        pill_text_color = palette["warn"]
    else:
        machine_summary = summary.get("machine_summary") or "Windows Same-Machine Black-Box Shootout"
        subtitle = f"{machine_summary} · {corpus_label} · Win32 SendInput + BitBlt"
        sub_color = palette["text_muted"]
        pill_text = "MIT · Windows"
        pill_w = 152
        pill_border = palette["border"]
        pill_text_color = palette["accent"]

    aria_label = f"Windows Launcher Black-Box Shootout ({theme.title()} Theme)"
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
        f'font-size="20" font-weight="700" class="sans">Windows Launcher Black-Box Shootout (Same-Layer GUI)</text>',
        f'  <text x="{margin_x}" y="62" fill="{sub_color}" '
        f'font-size="11.5" font-weight="600" class="sans">{escape(subtitle)}</text>',
        f'  <rect x="{canvas_w - margin_x - pill_w}" y="22" width="{pill_w}" height="28" rx="14" '
        f'fill="{palette["pill_bg"]}" stroke="{pill_border}" stroke-width="1"/>',
        f'  <text x="{canvas_w - margin_x - pill_w // 2}" y="40" fill="{pill_text_color}" '
        f'font-size="11.5" font-weight="600" text-anchor="middle" class="mono">{escape(pill_text)}</text>',
    ]

    # Card 1: Query-to-Top5 Latency p95
    _render_win_bar_card(
        lines,
        card_x=margin_x,
        card_y=top_y,
        card_w=card_w,
        card_h=card_h,
        title="1. End-to-End File Hit p95 (ms, lower is better)",
        subtitle="T2->T3 last key -> Top-5 rendered (excludes Pinyin gap)",
        rows=rows,
        value_getter=lambda r: r.get("search_p95_ms"),
        text_getter=lambda r: (
            f"{r['search_p95_ms']:.1f} ms · {round((r.get('hit_rate') or 0) * 100)}%"
            if r.get("search_p95_ms") is not None
            else "TBD"
        ),
        winner_tool=hit_winner,
        callout_text="Pinyin initials: capability_gap excluded from speedup",
        callout_color=palette["accent"],
        palette=palette,
    )

    # Card 2: GUI Wake Latency p95
    _render_win_bar_card(
        lines,
        card_x=margin_x + card_w + gap,
        card_y=top_y,
        card_w=card_w,
        card_h=card_h,
        title="2. GUI Wake Latency p95 (ms, lower is better)",
        subtitle="T0->T1 Win32 SendInput hotkey -> visible launcher frame",
        rows=rows,
        value_getter=lambda r: r.get("wake_p95_ms"),
        text_getter=lambda r: (
            f"{r['wake_p95_ms']:.1f} ms" if r.get("wake_p95_ms") is not None else "TBD"
        ),
        winner_tool=wake_winner,
        callout_text="Optical 34-bit sync bar verifies frame timestamps",
        callout_color=palette["text_muted"],
        palette=palette,
    )

    # Card 3: Total Private Working Set RAM
    _render_win_bar_card(
        lines,
        card_x=margin_x,
        card_y=row2_y,
        card_w=card_w,
        card_h=card_h,
        title="3. Total Private Working Set RAM (MiB, lower is better)",
        subtitle="Main + child helpers summed transparently (WebView2/Svc/Host)",
        rows=rows,
        value_getter=lambda r: r.get("total_private_ws_mib"),
        text_getter=lambda r: (
            (
                f"{r['total_private_ws_mib']:.1f} MiB ({int(r['process_count'])}p)"
                if int(r.get("process_count") or 0) > 1
                else f"{r['total_private_ws_mib']:.1f} MiB"
            )
            if r.get("total_private_ws_mib") is not None
            else "TBD"
        ),
        winner_tool=mem_winner,
        callout_text=wsearch_callout,
        callout_color=palette["accent"],
        palette=palette,
    )

    # Card 4: Steady Idle CPU%, Installer Size & Pinyin Check
    _render_win_status_card(
        lines,
        card_x=margin_x + card_w + gap,
        card_y=row2_y,
        card_w=card_w,
        card_h=card_h,
        title="4. Steady Idle CPU%, Installer & Pinyin Check",
        subtitle="60s idle CPU% · installer/dir MB · pinyin_initials capability",
        rows=rows,
        callout_text="Everything = NTFS filename ref only (no launcher/AI/preview)",
        palette=palette,
    )

    footer_1_parts = [
        "Windows results only (never mixed with macOS runs). Same seed-42 500K corpus & 40 blind queries."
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
            "Reproduce: launcher-bench-win.ps1 prepare -> preflight -> run --launcher <name> -> compare "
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
