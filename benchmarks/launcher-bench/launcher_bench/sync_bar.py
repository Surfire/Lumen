"""34-bit optical timestamp sync bar encoder and decoder shared with Swift."""

from __future__ import annotations

SYNC_PREAMBLE = (1, 0, 1, 0)
SYNC_TRAILER = (0, 1)
SYNC_TOTAL_BITS = 34
SYNC_DEFAULT_CELL_W = 8
SYNC_DEFAULT_HEIGHT = 16
SYNC_MAX_MS = (1 << 24) - 1


def encode_sync_bits(t_ms: int) -> list[int]:
    """Encode a 24-bit millisecond timestamp into 34 optical sync bits.

    Layout:
      [0..3]   : 4-bit preamble (1, 0, 1, 0)
      [4..27]  : 24-bit unsigned t_ms (MSB first)
      [28..31] : 4-bit nibble-XOR checksum of the 6 nibbles of t_ms (MSB first)
      [32..33] : 2-bit trailer (0, 1)
    """
    value = int(t_ms) & SYNC_MAX_MS
    bits: list[int] = list(SYNC_PREAMBLE)
    for shift in range(23, -1, -1):
        bits.append((value >> shift) & 1)

    checksum = 0
    for nibble_idx in range(6):
        checksum ^= (value >> (nibble_idx * 4)) & 0xF
    for shift in range(3, -1, -1):
        bits.append((checksum >> shift) & 1)

    bits.extend(SYNC_TRAILER)
    return bits


def render_sync_strip_bytes(
    t_ms: int,
    cell_w: int = SYNC_DEFAULT_CELL_W,
    height: int = SYNC_DEFAULT_HEIGHT,
    scale: int = 1,
) -> tuple[bytes, int, int]:
    """Render an RGB24 buffer of just the sync strip (for tests and overlays)."""
    bits = encode_sync_bits(t_ms)
    cw = cell_w * scale
    h = height * scale
    w = len(bits) * cw
    row = bytearray()
    for bit in bits:
        rgb = b"\xff\xff\xff" if bit else b"\x00\x00\x00"
        row.extend(rgb * cw)
    buf = bytes(row) * h
    return buf, w, h


def stamp_sync_bar_rgb(
    frame_rgb: bytearray,
    frame_width: int,
    frame_height: int,
    t_ms: int,
    cell_w: int = SYNC_DEFAULT_CELL_W,
    height: int = SYNC_DEFAULT_HEIGHT,
    scale: int = 1,
    x_offset: int = 0,
    y_offset: int = 0,
) -> None:
    """Stamp the optical sync bar directly into a mutable RGB24 frame buffer."""
    strip, strip_w, strip_h = render_sync_strip_bytes(
        t_ms=t_ms,
        cell_w=cell_w,
        height=height,
        scale=scale,
    )
    copy_w = min(strip_w, max(0, frame_width - x_offset))
    copy_h = min(strip_h, max(0, frame_height - y_offset))
    if copy_w <= 0 or copy_h <= 0:
        return
    src_stride = strip_w * 3
    dst_stride = frame_width * 3
    row_bytes = copy_w * 3
    for row in range(copy_h):
        src_start = row * src_stride
        dst_start = (y_offset + row) * dst_stride + x_offset * 3
        frame_rgb[dst_start : dst_start + row_bytes] = strip[src_start : src_start + row_bytes]


def _sample_luma(
    rgb_bytes: bytes,
    width: int,
    cx: int,
    cy: int,
) -> float:
    """Sample average luma across 3 horizontal pixels centered at (cx, cy)."""
    xs = [max(0, min(width - 1, cx + dx)) for dx in (-1, 0, 1)]
    total = 0.0
    row_offset = cy * width * 3
    for x in xs:
        idx = row_offset + x * 3
        r = rgb_bytes[idx]
        g = rgb_bytes[idx + 1]
        b = rgb_bytes[idx + 2]
        total += 0.299 * r + 0.587 * g + 0.114 * b
    return total / 3.0


def decode_sync_bar_rgb(
    rgb_bytes: bytes,
    width: int,
    height: int,
    cell_w: int = SYNC_DEFAULT_CELL_W,
    scales: tuple[int, ...] = (1, 2, 3),
    x_offset: int = 0,
    y_offset: int = 0,
) -> int | None:
    """Decode the 24-bit millisecond timestamp from an RGB24 frame's optical sync bar."""
    if width <= 0 or height <= 0 or len(rgb_bytes) < width * height * 3:
        return None

    for scale in scales:
        cw = cell_w * scale
        strip_w = SYNC_TOTAL_BITS * cw
        if x_offset + strip_w > width:
            continue
        cy = min(height - 1, y_offset + max(1, (SYNC_DEFAULT_HEIGHT * scale) // 2))
        if cy < 0:
            continue

        lumas = [
            _sample_luma(rgb_bytes, width, x_offset + i * cw + cw // 2, cy)
            for i in range(SYNC_TOTAL_BITS)
        ]

        # Preamble bits 0,2 must be bright and bits 1,3 must be dark.
        high_min = min(lumas[0], lumas[2])
        low_max = max(lumas[1], lumas[3])
        if high_min - low_max < 40.0:
            continue

        threshold = (high_min + low_max) * 0.5
        bits = [1 if lum > threshold else 0 for lum in lumas]

        if tuple(bits[:4]) != SYNC_PREAMBLE:
            continue
        if tuple(bits[32:34]) != SYNC_TRAILER:
            continue

        t_ms = 0
        for bit in bits[4:28]:
            t_ms = (t_ms << 1) | bit

        expected_checksum = 0
        for nibble_idx in range(6):
            expected_checksum ^= (t_ms >> (nibble_idx * 4)) & 0xF

        decoded_checksum = 0
        for bit in bits[28:32]:
            decoded_checksum = (decoded_checksum << 1) | bit

        if decoded_checksum == expected_checksum:
            return t_ms

    return None
