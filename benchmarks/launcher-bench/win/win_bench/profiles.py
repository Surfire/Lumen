"""Windows launcher profiles and executable discovery."""

from __future__ import annotations

from dataclasses import dataclass
import glob
import os
from pathlib import Path
from typing import Any


@dataclass(frozen=True)
class WinToolProfile:
    tool_id: str
    display_name: str
    short_label: str
    license: str
    reference_only: bool
    exe_paths: tuple[str, ...]
    main_process_names: tuple[str, ...]
    helper_process_names: tuple[str, ...] = ()
    companion_runner_names: tuple[str, ...] = ()
    service_process_names: tuple[str, ...] = ()
    default_hotkey: str = "alt+space"
    dismiss_mode: str = "escape"
    query_prefix: str = ""
    # Normalized ROI [x, y, w, h] in top-left origin virtual display coordinates.
    default_roi_norm: tuple[float, float, float, float] = (0.20, 0.14, 0.60, 0.58)
    uses_windows_search: bool = False
    uses_external_everything: bool = False
    notes: str = ""


WIN_TOOL_PROFILES: dict[str, WinToolProfile] = {
    "lumen-win": WinToolProfile(
        tool_id="lumen-win",
        display_name="Lumen Windows",
        short_label="Lumen Win",
        license="MIT",
        reference_only=False,
        exe_paths=(
            r"%LOCALAPPDATA%\Programs\Lumen\lumen-win.exe",
            r"windows\target\release\lumen-win.exe",
            r"C:\Program Files\Lumen\lumen-win.exe",
        ),
        main_process_names=("lumen-win",),
        helper_process_names=("msedgewebview2",),
        default_hotkey="alt+space",
        dismiss_mode="escape",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        uses_windows_search=False,
        uses_external_everything=False,
        notes=(
            "Native Rust + WebView2 launcher with local SoA/SQLite index. "
            "Lumen-owned msedgewebview2.exe child/user-data-dir helpers are summed transparently."
        ),
    ),
    "flow-launcher": WinToolProfile(
        tool_id="flow-launcher",
        display_name="Flow Launcher (MIT)",
        short_label="Flow Launcher",
        license="MIT",
        reference_only=False,
        exe_paths=(
            r"%LOCALAPPDATA%\FlowLauncher\Flow.Launcher.exe",
            r"%LOCALAPPDATA%\FlowLauncher\app-*\Flow.Launcher.exe",
            r"C:\Program Files\FlowLauncher\Flow.Launcher.exe",
        ),
        main_process_names=("Flow.Launcher",),
        default_hotkey="alt+space",
        dismiss_mode="escape",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        uses_windows_search=True,
        uses_external_everything=True,
        notes=(
            "Open-source MIT .NET/WPF launcher. Descendant processes and helpers under "
            "FlowLauncher install dir are summed; external SearchIndexer.exe and Everything.exe "
            "are reported separately."
        ),
    ),
    "powertoys-run": WinToolProfile(
        tool_id="powertoys-run",
        display_name="PowerToys Run (MIT)",
        short_label="PowerToys Run",
        license="MIT",
        reference_only=False,
        exe_paths=(
            r"C:\Program Files\PowerToys\PowerToys.PowerLauncher.exe",
            r"C:\Program Files\PowerToys\modules\launcher\PowerToys.PowerLauncher.exe",
            r"C:\Program Files\PowerToys\PowerLauncher.exe",
            r"%LOCALAPPDATA%\PowerToys\PowerToys.PowerLauncher.exe",
            r"%LOCALAPPDATA%\Programs\PowerToys\PowerToys.PowerLauncher.exe",
        ),
        main_process_names=("PowerToys.PowerLauncher", "PowerLauncher"),
        companion_runner_names=("PowerToys",),
        default_hotkey="alt+space",
        dismiss_mode="escape",
        default_roi_norm=(0.20, 0.14, 0.60, 0.58),
        uses_windows_search=True,
        uses_external_everything=False,
        notes=(
            "Open-source MIT .NET/WPF launcher module in Microsoft PowerToys. "
            "Required host runner PowerToys.exe is summed as helper; unrelated PowerToys.* "
            "modules are excluded and surfaced as warnings."
        ),
    ),
    "everything": WinToolProfile(
        tool_id="everything",
        display_name="Everything (NTFS Ref)",
        short_label="Everything (Ref)",
        license="Proprietary (Freeware)",
        reference_only=True,
        exe_paths=(
            r"%USERPROFILE%\scoop\apps\everything\current\everything.exe",
            r"C:\Program Files\Everything\Everything.exe",
            r"C:\Program Files\Everything 1.5a\Everything64.exe",
            r"C:\Program Files\Everything 1.5a\Everything.exe",
            r"C:\Program Files (x86)\Everything\Everything.exe",
        ),
        main_process_names=("Everything", "Everything64"),
        service_process_names=("Everything", "Everything64"),
        default_hotkey="alt+space",
        dismiss_mode="hotkey",
        default_roi_norm=(0.10, 0.08, 0.80, 0.78),
        uses_windows_search=False,
        uses_external_everything=False,
        notes=(
            "Closed-source Win32 NTFS MFT pure filename search reference ONLY "
            "(no launcher, Quick Switch, AI, or file preview). "
            "GUI + Everything Service (-svc / session 0) summed transparently."
        ),
    ),
}

CANONICAL_WIN_TOOL_ORDER = (
    "lumen-win",
    "flow-launcher",
    "powertoys-run",
    "everything",
)


def get_win_tool_profile(tool_id: str) -> WinToolProfile:
    """Return WinToolProfile for tool_id or raise ValueError."""
    if tool_id not in WIN_TOOL_PROFILES:
        raise ValueError(
            f"Unsupported Windows launcher {tool_id!r}; expected one of {', '.join(CANONICAL_WIN_TOOL_ORDER)}"
        )
    return WIN_TOOL_PROFILES[tool_id]


def _expand_windows_vars(pattern: str) -> str:
    """Expand Windows-style %VAR% placeholders cross-platform."""
    expanded = os.path.expandvars(pattern)
    # os.path.expandvars leaves %LOCALAPPDATA% literal on POSIX unless replaced manually.
    for key, val in os.environ.items():
        if key:
            token = f"%{key}%"
            if token in expanded:
                expanded = expanded.replace(token, val)
    return expanded


def resolve_installed_exe(
    profile: WinToolProfile,
    explicit_exe_path: Path | None = None,
) -> Path | None:
    """Locate the installed Windows executable without modifying it."""
    if explicit_exe_path is not None:
        candidate = explicit_exe_path.expanduser()
        return candidate if candidate.exists() else None

    for raw in profile.exe_paths:
        expanded = _expand_windows_vars(raw)
        if "%" in expanded:
            continue
        if "*" in expanded or "?" in expanded:
            matches = sorted(glob.glob(expanded), reverse=True)
            for match in matches:
                cand = Path(match)
                if cand.is_file():
                    return cand
        else:
            cand = Path(expanded)
            if cand.is_file():
                return cand
    return None


def read_win_exe_metadata(exe_path: Path | None) -> dict[str, Any]:
    """Return lightweight metadata for a Windows executable path."""
    if exe_path is None:
        return {"installed": False, "version": None, "build": None, "exe_name": None}
    size_bytes: int | None = None
    try:
        if exe_path.is_file():
            size_bytes = int(exe_path.stat().st_size)
    except OSError:
        size_bytes = None
    return {
        "installed": exe_path.exists(),
        "version": None,
        "build": None,
        "exe_name": exe_path.name,
        "exe_size_bytes": size_bytes,
    }
