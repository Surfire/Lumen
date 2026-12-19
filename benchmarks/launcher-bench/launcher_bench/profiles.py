"""Tool profiles and installed macOS application discovery."""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
import plistlib
from typing import Any


@dataclass(frozen=True)
class ToolProfile:
    tool_id: str
    display_name: str
    short_label: str
    app_paths: tuple[str, ...]
    bundle_id: str
    process_names: tuple[str, ...]
    uses_spotlight_mds: bool
    default_hotkey: str
    mode_switch_command: str | None
    query_prefix: str
    # Normalized ROI [x, y, w, h] in top-left origin display space covering
    # launcher input + Top-5 result rows for center-screen macOS launchers.
    default_roi_norm: tuple[float, float, float, float]
    notes: str
    helper_process_prefixes: tuple[str, ...] = ()
    license: str = ""


TOOL_PROFILES: dict[str, ToolProfile] = {
    "lumen": ToolProfile(
        tool_id="lumen",
        display_name="Lumen",
        short_label="Lumen",
        app_paths=(
            "/Applications/Lumen.app",
            "~/Applications/Lumen.app",
            "target/Lumen.app",
        ),
        bundle_id="io.github.surfire.lumen",
        process_names=("Lumen", "lumen"),
        uses_spotlight_mds=False,
        default_hotkey="option+space",
        mode_switch_command=None,
        query_prefix="",
        default_roi_norm=(0.20, 0.14, 0.60, 0.56),
        notes="Local SoA/SQLite index; independent of macOS Spotlight mds.",
    ),
    "spotlight": ToolProfile(
        tool_id="spotlight",
        display_name="macOS Spotlight",
        short_label="Spotlight",
        app_paths=("/System/Library/CoreServices/Spotlight.app",),
        bundle_id="com.apple.Spotlight",
        process_names=("Spotlight", "Siri AI"),
        helper_process_prefixes=("CampoRemoteService",),
        uses_spotlight_mds=True,
        default_hotkey="command+space",
        mode_switch_command=None,
        query_prefix="",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        notes="Built-in macOS Spotlight UI backed by shared mds/mds_stores.",
    ),
    "raycast-root": ToolProfile(
        tool_id="raycast-root",
        display_name="Raycast (Root Search)",
        short_label="Raycast Root",
        app_paths=("/Applications/Raycast.app", "~/Applications/Raycast.app"),
        bundle_id="com.raycast.macos",
        process_names=("Raycast",),
        uses_spotlight_mds=True,
        default_hotkey="option+space",
        mode_switch_command=None,
        query_prefix="",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        notes="Raycast default root entry; file search relies on macOS Spotlight metadata.",
    ),
    "raycast-files": ToolProfile(
        tool_id="raycast-files",
        display_name="Raycast (Search Files)",
        short_label="Raycast Files",
        app_paths=("/Applications/Raycast.app", "~/Applications/Raycast.app"),
        bundle_id="com.raycast.macos",
        process_names=("Raycast",),
        uses_spotlight_mds=True,
        default_hotkey="option+space",
        mode_switch_command="Search Files",
        query_prefix="",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        notes="Raycast dedicated Search Files command (tested alongside Root Search for fairness).",
    ),
    "alfred": ToolProfile(
        tool_id="alfred",
        display_name="Alfred 5",
        short_label="Alfred 5",
        app_paths=(
            "/Applications/Alfred 6.app",
            "~/Applications/Alfred 6.app",
            "/Applications/Alfred 5.app",
            "~/Applications/Alfred 5.app",
            "/Applications/Alfred 4.app",
        ),
        bundle_id="com.runningwithcrayons.Alfred",
        process_names=("Alfred", "Alfred 6", "Alfred 5"),
        uses_spotlight_mds=True,
        default_hotkey="option+space",
        mode_switch_command=None,
        query_prefix="'",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        notes="Alfred native file search via space/' prefix backed by macOS Spotlight metadata.",
    ),
    "ueli": ToolProfile(
        tool_id="ueli",
        display_name="Ueli 9 (Electron)",
        short_label="Ueli 9",
        app_paths=(
            "/Applications/Ueli.app",
            "~/Applications/Ueli.app",
            "/Applications/ueli.app",
            "~/Applications/ueli.app",
        ),
        bundle_id="com.electron.ueli",
        process_names=("Ueli", "ueli"),
        uses_spotlight_mds=True,
        default_hotkey="option+space",
        mode_switch_command=None,
        query_prefix="",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        helper_process_prefixes=("Ueli Helper", "ueli Helper"),
        license="MIT",
        notes=(
            "Open-source MIT Electron launcher (Ueli 9.x); macOS File Search relies on "
            "Spotlight mdfind; Electron main + Helper/Renderer/GPU/Plugin processes summed transparently."
        ),
    ),
}

CANONICAL_TOOL_ORDER = (
    "lumen",
    "spotlight",
    "raycast-root",
    "raycast-files",
    "alfred",
    "ueli",
)


def get_tool_profile(tool_id: str) -> ToolProfile:
    """Return ToolProfile for tool_id or raise ValueError."""
    if tool_id not in TOOL_PROFILES:
        raise ValueError(f"Unsupported tool {tool_id!r}; expected one of {', '.join(CANONICAL_TOOL_ORDER)}")
    return TOOL_PROFILES[tool_id]


def resolve_installed_app(profile: ToolProfile, explicit_app_path: Path | None = None) -> Path | None:
    """Locate the installed .app bundle for a tool without modifying it."""
    if explicit_app_path is not None:
        candidate = explicit_app_path.expanduser().resolve()
        return candidate if candidate.exists() else None
    for raw in profile.app_paths:
        candidate = Path(raw).expanduser()
        if candidate.exists():
            return candidate
    return None


def read_app_metadata(app_path: Path | None) -> dict[str, Any]:
    """Read CFBundleShortVersionString and CFBundleVersion from an app bundle."""
    if app_path is None:
        return {"installed": False, "version": None, "build": None, "bundle_id": None}
    plist_path = app_path / "Contents" / "Info.plist"
    if not plist_path.is_file():
        return {"installed": True, "version": None, "build": None, "bundle_id": None}
    try:
        with plist_path.open("rb") as fh:
            info = plistlib.load(fh)
        return {
            "installed": True,
            "version": info.get("CFBundleShortVersionString"),
            "build": info.get("CFBundleVersion"),
            "bundle_id": info.get("CFBundleIdentifier"),
        }
    except Exception:
        return {"installed": True, "version": None, "build": None, "bundle_id": None}
