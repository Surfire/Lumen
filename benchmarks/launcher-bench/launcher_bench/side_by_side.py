"""TailRemote-style side-by-side comparison video/GIF exporter (ffmpeg)."""

from __future__ import annotations

from dataclasses import dataclass
import json
from pathlib import Path
import re
import shutil
import subprocess
from typing import Any, Sequence

from .profiles import TOOL_PROFILES

DEFAULT_ROI_NORM: tuple[float, float, float, float] = (0.20, 0.14, 0.60, 0.58)
_DEFAULT_FONT_CANDIDATES = (
    "/System/Library/Fonts/Supplemental/Arial.ttf",
    "/System/Library/Fonts/Menlo.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "C:/Windows/Fonts/segoeui.ttf",
    "C:/Windows/Fonts/consola.ttf",
)


@dataclass(frozen=True)
class ToolSource:
    tool_id: str
    display_name: str
    version: str | None
    video_path: Path
    events_path: Path
    events_doc: dict[str, Any]
    analysis_doc: dict[str, Any] | None
    default_roi_norm: tuple[float, float, float, float]


@dataclass(frozen=True)
class PaneAlignment:
    tool_id: str
    label: str
    query_id: str
    video_path: Path
    seek_s: float
    read_duration_s: float
    leading_pad_ms: float
    pre_ms: int
    post_ms: int
    t0_hotkey_ms: float
    t2_last_key_ms: float
    t3_hit_ms: float | None
    sync_offset_ms: float
    wake_ms: float | None
    search_ms: float | None
    hit: bool
    capability_check: bool
    status_text: str
    hit_out_s: float | None
    roi_norm: tuple[float, float, float, float]


def parse_raw_spec(spec: str) -> tuple[str, Path, Path]:
    """Parse `tool=video:events`, preserving Windows drive letters like `C:\\...`."""
    if "=" not in spec:
        raise ValueError(f"Invalid --raw-spec {spec!r}; expected tool=video:events")
    tool_id, rest = spec.split("=", 1)
    tool_id = tool_id.strip()
    if not tool_id or not rest.strip():
        raise ValueError(f"Invalid --raw-spec {spec!r}; expected tool=video:events")

    # Match `<video_path>:<events_path>` without breaking `C:\foo\bar.mp4:D:\baz\ev.json`.
    m = re.match(r"^(.*?\.(?:mp4|mov|mkv|webm|avi)):(.+)$", rest.strip(), flags=re.IGNORECASE)
    if m:
        video_raw, events_raw = m.group(1), m.group(2)
    else:
        parts = rest.rsplit(":", 1)
        if len(parts) != 2 or not parts[0] or not parts[1]:
            raise ValueError(f"Invalid --raw-spec {spec!r}; expected tool=video:events")
        video_raw, events_raw = parts[0], parts[1]
    return tool_id, Path(video_raw.strip()), Path(events_raw.strip())


def _extract_version_and_name(
    tool_id: str,
    analysis_doc: dict[str, Any] | None,
) -> tuple[str, str | None]:
    profile = TOOL_PROFILES.get(tool_id)
    display_name = profile.short_label if profile else tool_id
    version: str | None = None
    if analysis_doc:
        if analysis_doc.get("short_label"):
            display_name = str(analysis_doc["short_label"])
        elif analysis_doc.get("display_name"):
            display_name = str(analysis_doc["display_name"])
        meta = analysis_doc.get("tool_metadata") or {}
        raw_ver = meta.get("version") or analysis_doc.get("version")
        if raw_ver:
            version = str(raw_ver)
    return display_name, version


def _extract_trial_analysis_map(analysis_doc: dict[str, Any] | None) -> dict[str, dict[str, Any]]:
    if not analysis_doc:
        return {}
    latency = analysis_doc.get("latency") if isinstance(analysis_doc.get("latency"), dict) else analysis_doc
    trials = latency.get("trials") or []
    mapping: dict[str, dict[str, Any]] = {}
    for tr in trials:
        qid = str(tr.get("query_id", ""))
        if not qid:
            continue
        # Prefer round 1 if multiple rounds exist.
        if qid not in mapping or int(tr.get("round", 1)) < int(mapping[qid].get("round", 999)):
            mapping[qid] = tr
    return mapping


def _extract_sync_offset_ms(
    events_doc: dict[str, Any],
    analysis_doc: dict[str, Any] | None,
) -> float:
    if events_doc.get("sync_offset_ms") is not None:
        return float(events_doc["sync_offset_ms"])
    if analysis_doc:
        if analysis_doc.get("sync_offset_ms") is not None:
            return float(analysis_doc["sync_offset_ms"])
        latency = analysis_doc.get("latency")
        if isinstance(latency, dict) and latency.get("sync_offset_ms") is not None:
            return float(latency["sync_offset_ms"])
    return 0.0


def _extract_roi_norm(
    tool_id: str,
    events_doc: dict[str, Any],
    analysis_doc: dict[str, Any] | None,
) -> tuple[float, float, float, float]:
    for cand in (
        events_doc.get("detected_roi_norm"),
        (analysis_doc or {}).get("detected_roi_norm"),
        ((analysis_doc or {}).get("latency") or {}).get("detected_roi_norm")
        if isinstance((analysis_doc or {}).get("latency"), dict)
        else None,
        ((analysis_doc or {}).get("latency") or {}).get("roi_norm")
        if isinstance((analysis_doc or {}).get("latency"), dict)
        else None,
        (analysis_doc or {}).get("roi_norm"),
        ((analysis_doc or {}).get("config") or {}).get("roi_norm"),
    ):
        if isinstance(cand, (list, tuple)) and len(cand) == 4:
            vals = tuple(float(v) for v in cand)
            if vals[2] > 0 and vals[3] > 0:
                return vals  # type: ignore[return-value]
    profile = TOOL_PROFILES.get(tool_id)
    return profile.default_roi_norm if profile else DEFAULT_ROI_NORM


def _load_json_if_exists(path: Path) -> dict[str, Any] | None:
    if not path.is_file():
        return None
    return json.loads(path.read_text(encoding="utf-8-sig"))


def resolve_tool_sources(
    run_dir: Path | None = None,
    raw_specs: Sequence[str] = (),
    tools: Sequence[str] | None = None,
    platform_prefix: str = "macos",
) -> list[ToolSource]:
    """Resolve 2-4 tool video+events sources from --run-dir or explicit --raw-spec."""
    sources: list[ToolSource] = []

    if raw_specs:
        for spec in raw_specs:
            tool_id, video_path, events_path = parse_raw_spec(spec)
            if not video_path.is_file():
                raise FileNotFoundError(f"Video file not found for {tool_id!r}: {video_path}")
            if not events_path.is_file():
                raise FileNotFoundError(f"Events file not found for {tool_id!r}: {events_path}")
            events_doc = json.loads(events_path.read_text(encoding="utf-8-sig"))
            analysis_doc: dict[str, Any] | None = None
            # Check sibling results/<tool>.json if events live under raw/
            if events_path.parent.name == "raw":
                analysis_doc = _load_json_if_exists(events_path.parent.parent / "results" / f"{tool_id}.json")
            display_name, version = _extract_version_and_name(tool_id, analysis_doc)
            roi = _extract_roi_norm(tool_id, events_doc, analysis_doc)
            sources.append(
                ToolSource(
                    tool_id=tool_id,
                    display_name=display_name,
                    version=version,
                    video_path=video_path.resolve(),
                    events_path=events_path.resolve(),
                    events_doc=events_doc,
                    analysis_doc=analysis_doc,
                    default_roi_norm=roi,
                )
            )
    elif run_dir is not None:
        run_root = run_dir.resolve()
        if not run_root.is_dir():
            raise FileNotFoundError(f"Run directory does not exist: {run_root}")
        raw_dir = run_root / "raw"
        results_dir = run_root / "results"
        if not raw_dir.is_dir():
            raise FileNotFoundError(f"Missing raw/ directory under {run_root}")

        requested = [t.strip() for t in tools if t.strip()] if tools else []
        if not requested:
            for vid in sorted(raw_dir.glob(f"{platform_prefix}_*.mp4")):
                stem = vid.stem
                prefix = f"{platform_prefix}_"
                if stem.startswith(prefix):
                    requested.append(stem[len(prefix) :])

        for tool_id in requested:
            video_path = raw_dir / f"{platform_prefix}_{tool_id}.mp4"
            events_path = raw_dir / f"{platform_prefix}_{tool_id}_events.json"
            if not video_path.is_file():
                raise FileNotFoundError(f"Missing video for {tool_id!r}: {video_path}")
            if not events_path.is_file():
                raise FileNotFoundError(f"Missing events JSON for {tool_id!r}: {events_path}")
            events_doc = json.loads(events_path.read_text(encoding="utf-8-sig"))
            analysis_doc = _load_json_if_exists(results_dir / f"{tool_id}.json")
            display_name, version = _extract_version_and_name(tool_id, analysis_doc)
            roi = _extract_roi_norm(tool_id, events_doc, analysis_doc)
            sources.append(
                ToolSource(
                    tool_id=tool_id,
                    display_name=display_name,
                    version=version,
                    video_path=video_path.resolve(),
                    events_path=events_path.resolve(),
                    events_doc=events_doc,
                    analysis_doc=analysis_doc,
                    default_roi_norm=roi,
                )
            )
    else:
        raise ValueError("Provide either --run-dir or at least two --raw-spec entries.")

    if len(sources) < 2 or len(sources) > 4:
        raise ValueError(
            f"Side-by-side export supports 2 to 4 panes, got {len(sources)}."
        )
    return sources


def compute_alignment_window(
    source: ToolSource,
    query_id: str,
    pre_ms: int = 200,
    post_ms: int = 2500,
) -> PaneAlignment:
    """Compute exact T0-aligned seek/pad window and hit indicator for one tool pane."""
    events = [ev for ev in (source.events_doc.get("events") or []) if str(ev.get("query_id")) == query_id]
    if not events:
        raise ValueError(f"Query {query_id!r} not found in events for {source.tool_id!r}")
    events.sort(key=lambda e: (int(e.get("round", 1)), int(e.get("trial_index", 0))))
    ev = events[0]

    t0_ms = float(ev["t0_hotkey_ms"])
    t2_ms = float(ev["t2_last_key_ms"])
    sync_offset_ms = _extract_sync_offset_ms(source.events_doc, source.analysis_doc)
    # analyzer defines: frame_t_ms = pts_ms + sync_offset_ms -> pts_ms = frame_t_ms - sync_offset_ms
    t0_video_ms = t0_ms - sync_offset_ms
    raw_start_ms = t0_video_ms - float(pre_ms)
    if raw_start_ms < 0.0:
        seek_ms = 0.0
        leading_pad_ms = -raw_start_ms
    else:
        seek_ms = raw_start_ms
        leading_pad_ms = 0.0

    total_out_ms = float(pre_ms + post_ms)
    read_dur_ms = max(100.0, total_out_ms - leading_pad_ms)

    analysis_map = _extract_trial_analysis_map(source.analysis_doc)
    tr = analysis_map.get(query_id) or {}
    capability_check = bool(ev.get("capability_check", tr.get("capability_check", False)))
    hit = bool(tr.get("hit", False))
    search_ms = float(tr["search_ms"]) if tr.get("search_ms") is not None else None
    wake_ms = float(tr["wake_ms"]) if tr.get("wake_ms") is not None else None
    t3_hit_ms = float(tr["t3_hit_ms"]) if tr.get("t3_hit_ms") is not None else None

    if hit and search_ms is not None:
        status_text = f"Hit @ {search_ms:.0f} ms"
        if t3_hit_ms is not None:
            hit_out_s = max(0.0, (float(pre_ms) + (t3_hit_ms - t0_ms)) / 1000.0)
        else:
            hit_out_s = max(0.0, (float(pre_ms) + (t2_ms - t0_ms) + search_ms) / 1000.0)
    elif capability_check:
        status_text = "Capability Gap"
        hit_out_s = max(0.0, (float(pre_ms) + (t2_ms - t0_ms)) / 1000.0)
    else:
        status_text = "No Hit"
        hit_out_s = max(0.0, (float(pre_ms) + (t2_ms - t0_ms) + 200.0) / 1000.0)

    label = f"{source.display_name} {source.version}" if source.version else source.display_name
    return PaneAlignment(
        tool_id=source.tool_id,
        label=label,
        query_id=query_id,
        video_path=source.video_path,
        seek_s=round(seek_ms / 1000.0, 4),
        read_duration_s=round(read_dur_ms / 1000.0, 4),
        leading_pad_ms=round(leading_pad_ms, 2),
        pre_ms=int(pre_ms),
        post_ms=int(post_ms),
        t0_hotkey_ms=t0_ms,
        t2_last_key_ms=t2_ms,
        t3_hit_ms=t3_hit_ms,
        sync_offset_ms=round(sync_offset_ms, 3),
        wake_ms=wake_ms,
        search_ms=search_ms,
        hit=hit,
        capability_check=capability_check,
        status_text=status_text,
        hit_out_s=round(hit_out_s, 4) if hit_out_s is not None else None,
        roi_norm=source.default_roi_norm,
    )


def auto_select_queries(sources: list[ToolSource], max_queries: int = 3) -> list[str]:
    """Select up to max_queries representative common query_ids with clearest contrast."""
    if not sources:
        return []
    common_ids: set[str] | None = None
    category_by_id: dict[str, str] = {}
    cap_by_id: dict[str, bool] = {}

    for src in sources:
        ids_here: set[str] = set()
        for ev in src.events_doc.get("events") or []:
            qid = str(ev.get("query_id", ""))
            if not qid:
                continue
            ids_here.add(qid)
            category_by_id.setdefault(qid, str(ev.get("category", "")))
            if ev.get("capability_check"):
                cap_by_id[qid] = True
        common_ids = ids_here if common_ids is None else (common_ids & ids_here)

    if not common_ids:
        raise ValueError("No common query_id values found across selected tool recordings.")

    analysis_maps = [_extract_trial_analysis_map(src.analysis_doc) for src in sources]

    def score_query(qid: str) -> tuple[int, float, str]:
        hits = 0
        latencies: list[float] = []
        for amap in analysis_maps:
            tr = amap.get(qid)
            if tr and tr.get("hit") and tr.get("search_ms") is not None:
                hits += 1
                latencies.append(float(tr["search_ms"]))
        has_contrast = 1 if (0 < hits < len(sources)) else 0
        spread = (max(latencies) - min(latencies)) if len(latencies) >= 2 else 0.0
        # Prioritize queries where tools contrast (hit vs gap/miss), then widest spread, then deterministic ID.
        return (has_contrast + (1 if hits > 0 else 0), spread, qid)

    chosen: list[str] = []
    # Pick best from distinct categories first for variety (e.g. exact, cjk, pinyin contrast).
    cat_priority = ("pinyin_initials", "cjk_fullname", "exact_ascii", "multiword_camelcase")
    remaining = sorted(common_ids)
    for cat in cat_priority:
        if len(chosen) >= max_queries:
            break
        candidates = [qid for qid in remaining if category_by_id.get(qid) == cat]
        if candidates:
            candidates.sort(key=score_query, reverse=True)
            pick = candidates[0]
            chosen.append(pick)
            remaining.remove(pick)

    if len(chosen) < max_queries:
        remaining.sort(key=score_query, reverse=True)
        chosen.extend(remaining[: max_queries - len(chosen)])
    return chosen


def _escape_drawtext(text: str) -> str:
    return (
        text.replace("\\", "\\\\")
        .replace(":", "\\:")
        .replace("'", "\\'")
        .replace("%", "\\%")
    )


def _find_font_file() -> str | None:
    for cand in _DEFAULT_FONT_CANDIDATES:
        if Path(cand).is_file():
            return cand
    return None


def ffmpeg_has_filter(filter_name: str) -> bool:
    """Return True if the installed ffmpeg binary supports the given filter."""
    if not shutil.which("ffmpeg"):
        return False
    res = subprocess.run(
        ["ffmpeg", "-hide_banner", "-filters"],
        capture_output=True,
        text=True,
        timeout=10,
        check=False,
    )
    if res.returncode != 0:
        return False
    return bool(re.search(rf"\b{re.escape(filter_name)}\b", res.stdout))


def _tile_geometry(pane_count: int, width: int, height: int) -> tuple[int, int, int]:
    """Return (tile_w, tile_h, header_h) for 2, 3, or 4 panes."""
    if pane_count == 2:
        return width // 2, height, 56
    if pane_count == 3:
        return (width // 3) & ~1, height, 56
    if pane_count == 4:
        return width // 2, height // 2, 44
    raise ValueError(f"Unsupported pane count {pane_count}; expected 2, 3, or 4.")


def build_side_by_side_ffmpeg_command(
    panes: list[PaneAlignment],
    out_mp4: Path,
    fps: int = 60,
    width: int = 1920,
    height: int = 1080,
    use_drawtext: bool = True,
    font_file: str | None = None,
) -> list[str]:
    """Build deterministic ffmpeg command aligning 2-4 launcher panes at exact T0."""
    n = len(panes)
    if n < 2 or n > 4:
        raise ValueError(f"Expected 2 to 4 panes, got {n}.")

    tile_w, tile_h, header_h = _tile_geometry(n, width, height)
    body_h = tile_h - header_h
    cmd: list[str] = ["ffmpeg", "-y", "-hide_banner"]

    for pane in panes:
        cmd.extend(
            [
                "-ss",
                f"{pane.seek_s:.4f}",
                "-t",
                f"{pane.read_duration_s:.4f}",
                "-i",
                str(pane.video_path),
            ]
        )

    font_path = font_file if font_file is not None else _find_font_file()
    font_opt = f"fontfile='{_escape_drawtext(font_path)}':" if font_path else ""

    filter_parts: list[str] = []
    pane_labels: list[str] = []
    for idx, pane in enumerate(panes):
        rx, ry, rw, rh = pane.roi_norm
        rx = max(0.0, min(0.99, rx))
        ry = max(0.0, min(0.99, ry))
        rw = max(0.01, min(1.0 - rx, rw))
        rh = max(0.01, min(1.0 - ry, rh))

        pre_s = pane.pre_ms / 1000.0
        total_s = (pane.pre_ms + pane.post_ms) / 1000.0

        chain: list[str] = [
            f"crop=w=trunc(iw*{rw:.4f}/2)*2:h=trunc(ih*{rh:.4f}/2)*2:x=trunc(iw*{rx:.4f}):y=trunc(ih*{ry:.4f})",
            f"scale=w={tile_w}:h={body_h}:force_original_aspect_ratio=decrease",
            f"pad=w={tile_w}:h={tile_h}:x=(ow-iw)/2:y={header_h}+(({body_h}-ih)/2):color=#0D1117",
            "drawbox=x=0:y=0:w=iw:h={hh}:color=#161B22@1.0:t=fill".format(hh=header_h),
            f"drawbox=x=0:y={header_h}:w=iw:h=2:color=#30363D@1.0:t=fill",
        ]
        if pane.leading_pad_ms > 0.0:
            pad_s = pane.leading_pad_ms / 1000.0
            chain.append(f"tpad=start_duration={pad_s:.4f}:start_mode=add:color=#0D1117")

        chain.append(f"trim=duration={total_s:.4f}")
        chain.append("setpts=PTS-STARTPTS")
        chain.append(f"fps={int(fps)}")

        if use_drawtext:
            label_esc = _escape_drawtext(pane.label)
            status_esc = _escape_drawtext(pane.status_text)
            status_color = "#22C55E" if pane.hit else ("#D29922" if pane.capability_check else "#F85149")
            # Tool + version header
            chain.append(
                f"drawtext={font_opt}text='{label_esc}':x=16:y={max(8, header_h // 2 - 10)}:"
                f"fontsize={18 if header_h >= 50 else 15}:fontcolor=#E6EDF3"
            )
            # Live elapsed +XXX ms counter starting at T0
            counter_expr = f"%{{eif\\:trunc((t-{pre_s:.4f})*1000)\\:d}}"
            chain.append(
                f"drawtext={font_opt}text='+{counter_expr} ms':x=w-tw-16:y={max(8, header_h // 2 - 10)}:"
                f"fontsize={18 if header_h >= 50 else 15}:fontcolor=#38BDF8:"
                f"enable='gte(t,{pre_s:.4f})'"
            )
            # T3 hit / capability-gap indicator badge
            if pane.hit_out_s is not None:
                chain.append(
                    f"drawtext={font_opt}text='{status_esc}':x=(w-tw)/2:y={header_h + 14}:"
                    f"fontsize={18 if header_h >= 50 else 15}:fontcolor={status_color}:"
                    f"box=1:boxcolor=#0D1117@0.85:boxborderw=8:"
                    f"enable='gte(t,{pane.hit_out_s:.4f})'"
                )
        else:
            # Visual indicator fallback when ffmpeg lacks libfreetype/drawtext.
            accent_color = "#22C55E" if pane.hit else ("#D29922" if pane.capability_check else "#F85149")
            chain.append(
                f"drawbox=x=0:y={header_h - 4}:w=iw:h=4:color=#38BDF8@1.0:t=fill:enable='gte(t,{pre_s:.4f})'"
            )
            if pane.hit_out_s is not None:
                chain.append(
                    f"drawbox=x=0:y=0:w=iw:h=6:color={accent_color}@1.0:t=fill:enable='gte(t,{pane.hit_out_s:.4f})'"
                )

        chain.append("setsar=1")
        out_label = f"v{idx}"
        pane_labels.append(f"[{out_label}]")
        filter_parts.append(f"[{idx}:v]" + ",".join(chain) + f"[{out_label}]")

    if n == 2:
        filter_parts.append(f"{pane_labels[0]}{pane_labels[1]}hstack=inputs=2[outv]")
    elif n == 3:
        filter_parts.append(f"{pane_labels[0]}{pane_labels[1]}{pane_labels[2]}hstack=inputs=3[outv]")
    else:
        filter_parts.append(f"{pane_labels[0]}{pane_labels[1]}hstack=inputs=2[top]")
        filter_parts.append(f"{pane_labels[2]}{pane_labels[3]}hstack=inputs=2[bot]")
        filter_parts.append("[top][bot]vstack=inputs=2[outv]")

    cmd.extend(
        [
            "-filter_complex",
            ";".join(filter_parts),
            "-map",
            "[outv]",
            "-c:v",
            "libx264",
            "-preset",
            "medium",
            "-crf",
            "18",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-r",
            str(int(fps)),
            str(out_mp4),
        ]
    )
    return cmd


def build_gif_ffmpeg_command(
    in_mp4: Path,
    out_gif: Path,
    width: int = 960,
    fps: int = 15,
) -> list[str]:
    """Build two-stage palettegen/paletteuse ffmpeg command for crisp GIF export."""
    filt = (
        f"fps={int(fps)},scale={int(width)}:-1:flags=lanczos,"
        "split[s0][s1];[s0]palettegen=max_colors=128[p];[s1][p]paletteuse=dither=bayer"
    )
    return ["ffmpeg", "-y", "-hide_banner", "-i", str(in_mp4), "-filter_complex", filt, str(out_gif)]


def _derive_query_output_path(base_out: Path, query_id: str, multi: bool) -> Path:
    if not multi:
        return base_out
    return base_out.with_name(f"{base_out.stem}_{query_id}{base_out.suffix}")


def export_side_by_side(
    out_mp4: Path,
    run_dir: Path | None = None,
    raw_specs: Sequence[str] = (),
    tools: Sequence[str] | None = None,
    query_id: str | None = None,
    auto_select: bool = False,
    out_gif: Path | None = None,
    pre_ms: int = 200,
    post_ms: int = 2500,
    fps: int = 60,
    width: int = 1920,
    height: int = 1080,
    platform_prefix: str = "macos",
) -> dict[str, Any]:
    """Export T0-aligned side-by-side MP4 (and optional GIF) for 2-4 launchers."""
    if not shutil.which("ffmpeg"):
        raise RuntimeError("ffmpeg is required for export-side-by-side but was not found on PATH.")
    if bool(query_id) == bool(auto_select):
        raise ValueError("Specify exactly one of --query-id or --auto-select.")

    sources = resolve_tool_sources(
        run_dir=run_dir,
        raw_specs=raw_specs,
        tools=tools,
        platform_prefix=platform_prefix,
    )
    query_ids = [query_id] if query_id else auto_select_queries(sources, max_queries=3)
    use_drawtext = ffmpeg_has_filter("drawtext")
    multi = len(query_ids) > 1
    out_mp4 = out_mp4.resolve()
    out_mp4.parent.mkdir(parents=True, exist_ok=True)
    if out_gif is not None:
        out_gif = out_gif.resolve()
        out_gif.parent.mkdir(parents=True, exist_ok=True)

    exports: list[dict[str, Any]] = []
    for qid in query_ids:
        panes = [compute_alignment_window(src, qid, pre_ms=pre_ms, post_ms=post_ms) for src in sources]
        target_mp4 = _derive_query_output_path(out_mp4, qid, multi=multi)
        cmd = build_side_by_side_ffmpeg_command(
            panes=panes,
            out_mp4=target_mp4,
            fps=fps,
            width=width,
            height=height,
            use_drawtext=use_drawtext,
        )
        res = subprocess.run(cmd, capture_output=True, text=True, timeout=300, check=False)
        if res.returncode != 0:
            raise RuntimeError(f"ffmpeg side-by-side export failed for {qid!r}:\n{res.stderr.strip()}")

        entry: dict[str, Any] = {
            "query_id": qid,
            "mp4": str(target_mp4),
            "gif": None,
            "overlay_mode": "drawtext" if use_drawtext else "drawbox_no_freetype",
            "panes": [
                {
                    "tool": p.tool_id,
                    "label": p.label,
                    "seek_s": p.seek_s,
                    "leading_pad_ms": p.leading_pad_ms,
                    "sync_offset_ms": p.sync_offset_ms,
                    "hit": p.hit,
                    "search_ms": p.search_ms,
                    "status_text": p.status_text,
                    "roi_norm": list(p.roi_norm),
                }
                for p in panes
            ],
        }
        if out_gif is not None:
            target_gif = _derive_query_output_path(out_gif, qid, multi=multi)
            gif_cmd = build_gif_ffmpeg_command(target_mp4, target_gif)
            gif_res = subprocess.run(gif_cmd, capture_output=True, text=True, timeout=300, check=False)
            if gif_res.returncode != 0:
                raise RuntimeError(f"ffmpeg GIF export failed for {qid!r}:\n{gif_res.stderr.strip()}")
            entry["gif"] = str(target_gif)
        exports.append(entry)

    return {
        "status": "ok",
        "overlay_mode": "drawtext" if use_drawtext else "drawbox_no_freetype",
        "drawtext_available": use_drawtext,
        "tools": [s.tool_id for s in sources],
        "exports": exports,
    }
