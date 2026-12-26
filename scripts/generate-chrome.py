#!/usr/bin/env python3
"""Generate the original Wyndlet chrome texture. Standard library only."""
from pathlib import Path
import struct
import zlib

SIZE = 64
BORDER = 8
OUT = Path(__file__).resolve().parents[1] / 'crates/viewer/assets/chrome.png'


def pixel(x: int, y: int) -> tuple[int, int, int, int]:
    dx, dy = min(x, SIZE - 1 - x), min(y, SIZE - 1 - y)
    # Corners, long edges and the central panel have visibly different marks.
    if dx < BORDER and dy < BORDER:
        value = 240 if (dx - 4) ** 2 + (dy - 4) ** 2 <= 3 else 155 + 8 * min(dx, dy)
    elif dx < BORDER or dy < BORDER:
        distance = min(dx, dy)
        value = [105, 230, 205, 165, 160, 180, 205, 195][distance]
    else:
        value = 208 + (10 if (x - BORDER) % 12 < 2 or (y - BORDER) % 12 < 2 else 0)
    return value, value, value, 255


def chunk(name: bytes, data: bytes) -> bytes:
    return struct.pack('>I', len(data)) + name + data + struct.pack('>I', zlib.crc32(name + data))


def png() -> bytes:
    raw = b''.join(b'\0' + bytes(c for x in range(SIZE) for c in pixel(x, y)) for y in range(SIZE))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', SIZE, SIZE, 8, 6, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(raw, 9)) + chunk(b'IEND', b''))


if __name__ == '__main__':
    OUT.write_bytes(png())
