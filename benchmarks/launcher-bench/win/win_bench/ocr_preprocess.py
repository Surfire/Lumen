"""Pure-stdlib OCR contrast normalization mirroring LauncherBenchWinHelper.cs.

Used as a cross-platform reference implementation so unit tests on macOS/Linux/Windows
verify the exact dark/light polarity detection, percentile LUT, accent preservation,
and WinRT OcrEngine.MaxImageDimension scale clamping without PIL or numpy.
"""

from __future__ import annotations

from typing import Any


def _pixel_lum(r: int, g: int, b: int) -> int:
    return (r * 30 + g * 59 + b * 11) // 100


def _histogram_percentile(hist: list[int], total_pixels: int, pct: float) -> int:
    if total_pixels <= 0:
        return 0
    target = int(total_pixels * pct)
    if target < 1:
        target = 1
    acc = 0
    for idx, count in enumerate(hist):
        acc += count
        if acc >= target:
            return idx
    return 255


def detect_dark_polarity_rgb(rgb: bytes, width: int, height: int) -> tuple[bool, int]:
    """Return (is_dark, median_lum) using Rec.601 luminance over an RGB24 buffer."""
    expected = width * height * 3
    if width <= 0 or height <= 0 or len(rgb) < expected:
        raise ValueError(f"Invalid RGB24 buffer: width={width}, height={height}, len={len(rgb)}")
    hist = [0] * 256
    for i in range(0, expected, 3):
        hist[_pixel_lum(rgb[i], rgb[i + 1], rgb[i + 2])] += 1
    median_lum = _histogram_percentile(hist, width * height, 0.50)
    return median_lum < 128, median_lum


def compute_percentile_lut(
    hist: list[int],
    total_pixels: int,
    low_pct: float = 0.002,
    high_pct: float = 0.80,
    bg_margin: int = 12,
    gamma: float = 1.0,
) -> list[int]:
    """Compute a 256-entry contrast-stretching LUT matching LauncherBenchWinHelper.cs.

    Maps <= low_cut to 0, >= high_cut to 255 (with bg_margin pushing selected-row
    pills close to the background toward pure white), and (low_cut, high_cut) with
    a mild gamma curve.
    """
    low_cut = _histogram_percentile(hist, total_pixels, low_pct)
    p_high = _histogram_percentile(hist, total_pixels, high_pct)
    if p_high - low_cut < 24:
        mid = (low_cut + p_high) // 2
        low_cut = max(0, mid - 12)
        high_cut = min(255, low_cut + 24)
        if high_cut - low_cut < 24:
            low_cut = max(0, high_cut - 24)
    else:
        high_cut = max(low_cut + 24, p_high - max(0, bg_margin))

    span = float(high_cut - low_cut)
    lut = [0] * 256
    for i in range(256):
        if i <= low_cut:
            lut[i] = 0
        elif i >= high_cut:
            lut[i] = 255
        else:
            t = (i - low_cut) / span
            mapped = int(round((t ** gamma) * 255.0))
            if mapped < 0:
                mapped = 0
            elif mapped > 255:
                mapped = 255
            lut[i] = mapped
    return lut


def compute_clamped_scale(
    src_w: int,
    src_h: int,
    target_scale: int = 3,
    max_output_dim: int = 2600,
) -> tuple[int, int, float]:
    """Compute (dst_w, dst_h, effective_scale) clamped to WinRT OcrEngine.MaxImageDimension."""
    if src_w <= 0 or src_h <= 0:
        raise ValueError(f"Invalid dimensions: {src_w}x{src_h}")
    scale = float(max(1, target_scale))
    if max_output_dim > 0:
        max_axis_scale = min(float(max_output_dim) / float(src_w), float(max_output_dim) / float(src_h))
        scale = min(scale, max_axis_scale)
    if scale < 1.0:
        dst_w = max(1, min(max_output_dim, int(src_w * scale))) if max_output_dim > 0 else max(1, int(src_w * scale))
        dst_h = max(1, min(max_output_dim, int(src_h * scale))) if max_output_dim > 0 else max(1, int(src_h * scale))
    else:
        dst_w = max(1, int(round(src_w * scale)))
        dst_h = max(1, int(round(src_h * scale)))
        if max_output_dim > 0:
            dst_w = min(max_output_dim, dst_w)
            dst_h = min(max_output_dim, dst_h)
    return dst_w, dst_h, scale


def normalize_rgb_for_ocr(
    rgb: bytes,
    width: int,
    height: int,
    low_pct: float = 0.002,
    high_pct: float = 0.80,
    bg_margin: int = 12,
    gamma: float = 1.0,
) -> tuple[bytes, dict[str, Any]]:
    """Normalize dark- or light-theme RGB24 crop into crisp dark-ink-on-white grayscale RGB24."""
    expected = width * height * 3
    if width <= 0 or height <= 0 or len(rgb) < expected:
        raise ValueError(f"Invalid RGB24 buffer: width={width}, height={height}, len={len(rgb)}")

    is_dark, median_lum = detect_dark_polarity_rgb(rgb, width, height)
    total_pixels = width * height
    gray = bytearray(total_pixels)
    gray_hist = [0] * 256

    for p in range(total_pixels):
        i = p * 3
        r, g, b = rgb[i], rgb[i + 1], rgb[i + 2]
        lum = _pixel_lum(r, g, b)
        if is_dark:
            # Preserve colored accent highlights (cyan/blue/amber) as dark ink after inversion.
            bright = (lum + max(r, g, b)) // 2
            v = 255 - bright
        else:
            # Preserve colored accent highlights as dark ink on light backgrounds.
            v = (lum + min(r, g, b)) // 2
        if v < 0:
            v = 0
        elif v > 255:
            v = 255
        gray[p] = v
        gray_hist[v] += 1

    low_cut = _histogram_percentile(gray_hist, total_pixels, low_pct)
    p_high = _histogram_percentile(gray_hist, total_pixels, high_pct)
    if p_high - low_cut < 24:
        mid = (low_cut + p_high) // 2
        low_cut = max(0, mid - 12)
        high_cut = min(255, low_cut + 24)
        if high_cut - low_cut < 24:
            low_cut = max(0, high_cut - 24)
    else:
        high_cut = max(low_cut + 24, p_high - max(0, bg_margin))

    lut = compute_percentile_lut(
        gray_hist,
        total_pixels,
        low_pct=low_pct,
        high_pct=high_pct,
        bg_margin=bg_margin,
        gamma=gamma,
    )

    out = bytearray(expected)
    for p in range(total_pixels):
        mapped = lut[gray[p]]
        i = p * 3
        out[i] = mapped
        out[i + 1] = mapped
        out[i + 2] = mapped

    return bytes(out), {
        "is_dark": is_dark,
        "median_lum": median_lum,
        "low_cut": low_cut,
        "high_cut": high_cut,
    }
