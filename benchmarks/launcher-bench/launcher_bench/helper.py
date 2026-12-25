"""Bridge to the native Swift LauncherBenchHelper binary."""

from __future__ import annotations

import json
import os
from pathlib import Path
import platform
import struct
import subprocess
import tempfile
from typing import Any

import numpy as np

PACKAGE_ROOT = Path(__file__).resolve().parent.parent
SWIFT_SOURCE = PACKAGE_ROOT / "swift" / "LauncherBenchHelper.swift"
HELPER_BIN = PACKAGE_ROOT / ".build" / "launcher-bench-helper"

SWIFT_FRAMEWORKS = (
    "AppKit",
    "ApplicationServices",
    "AVFoundation",
    "Carbon",
    "CoreGraphics",
    "CoreMedia",
    "CoreVideo",
    "ImageIO",
    "ScreenCaptureKit",
    "Vision",
)


def ensure_helper_compiled() -> Path:
    """Compile LauncherBenchHelper.swift with swiftc -O if missing or stale."""
    if platform.system() != "Darwin":
        raise RuntimeError("LauncherBenchHelper requires macOS (Darwin)")
    if not SWIFT_SOURCE.is_file():
        raise FileNotFoundError(f"Missing Swift helper source: {SWIFT_SOURCE}")

    needs_build = not HELPER_BIN.is_file()
    if not needs_build:
        needs_build = HELPER_BIN.stat().st_mtime < SWIFT_SOURCE.stat().st_mtime

    if needs_build:
        HELPER_BIN.parent.mkdir(parents=True, exist_ok=True)
        cmd = [
            "swiftc",
            "-O",
            "-parse-as-library",
            str(SWIFT_SOURCE),
            "-o",
            str(HELPER_BIN),
        ]
        for fw in SWIFT_FRAMEWORKS:
            cmd.extend(["-framework", fw])
        res = subprocess.run(cmd, capture_output=True, text=True, timeout=120, check=False)
        if res.returncode != 0:
            raise RuntimeError(f"swiftc build failed:\n{res.stderr}\n{res.stdout}")
    return HELPER_BIN


def run_preflight_helper() -> dict[str, Any]:
    """Run `launcher-bench-helper preflight` and return permission/display JSON."""
    binary = ensure_helper_compiled()
    res = subprocess.run([str(binary), "preflight"], capture_output=True, text=True, timeout=15, check=False)
    if res.returncode != 0:
        raise RuntimeError(f"Helper preflight failed: {res.stderr.strip()}")
    return json.loads(res.stdout)


def encode_rgb_to_bmp_bytes(rgb_arr: np.ndarray) -> bytes:
    """Encode an HxWx3 uint8 RGB numpy array into uncompressed top-down 24-bit BMP bytes."""
    height, width, channels = rgb_arr.shape
    if channels != 3:
        raise ValueError(f"Expected HxWx3 RGB array, got shape {rgb_arr.shape}")
    bgr = np.ascontiguousarray(rgb_arr[:, :, ::-1])
    row_bytes = width * 3
    pad = (4 - (row_bytes % 4)) % 4
    if pad:
        pad_col = np.zeros((height, pad), dtype=np.uint8)
        raw = np.hstack((bgr.reshape(height, row_bytes), pad_col)).tobytes()
    else:
        raw = bgr.tobytes()
    file_size = 54 + len(raw)
    header = struct.pack(
        "<2sIHHIIiiHHIIIIII",
        b"BM",
        file_size,
        0,
        0,
        54,
        40,
        width,
        -height,
        1,
        24,
        0,
        len(raw),
        2835,
        2835,
        0,
        0,
    )
    return header + raw


class VisionOCRSession:
    """Persistent `launcher-bench-helper ocr-server` session to amortize Vision load time."""

    def __init__(self) -> None:
        self._binary = ensure_helper_compiled()
        self._proc = subprocess.Popen(
            [str(self._binary), "ocr-server"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
            bufsize=1,
        )
        self._tmp_dir = tempfile.TemporaryDirectory(prefix="launcher-bench-ocr-")
        self._tmp_path = Path(self._tmp_dir.name) / "crop.bmp"

    def __enter__(self) -> "VisionOCRSession":
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()

    def recognize_rgb(self, rgb_arr: np.ndarray, roi_norm: tuple[float, float, float, float] | None = None) -> list[dict[str, Any]]:
        if self._proc.stdin is None or self._proc.stdout is None:
            raise RuntimeError("VisionOCRSession is closed")
        self._tmp_path.write_bytes(encode_rgb_to_bmp_bytes(rgb_arr))
        payload: dict[str, Any] = {"image": str(self._tmp_path)}
        if roi_norm is not None:
            payload["roi"] = list(roi_norm)
        self._proc.stdin.write(json.dumps(payload) + "\n")
        self._proc.stdin.flush()
        reply = self._proc.stdout.readline()
        if not reply:
            stderr_tail = self._proc.stderr.read() if self._proc.stderr else ""
            raise RuntimeError(f"ocr-server exited unexpectedly: {stderr_tail}")
        parsed = json.loads(reply)
        if isinstance(parsed, dict) and "error" in parsed:
            raise RuntimeError(f"ocr-server error: {parsed['error']}")
        return parsed

    def close(self) -> None:
        try:
            if self._proc.stdin and not self._proc.stdin.closed:
                self._proc.stdin.close()
            self._proc.wait(timeout=5)
        except Exception:
            self._proc.kill()
            self._proc.wait()
        finally:
            self._tmp_dir.cleanup()
