"""Private stdio adapter for the existing ThumbMoves cache-only API.

Request: little-endian u32 UTF-8 path length, path bytes.
Reply: little-endian u16 width, height; tightly packed RGBA, or 0,0 for miss.
No source decoding, temporary files, shell execution or OS cache reimplementation.
"""
import struct
import sys

EDGE = 256
MAX_PATH = 32768


def read_exact(stream, length):
    data = bytearray()
    while len(data) < length:
        chunk = stream.read(length - len(data))
        if not chunk:
            return None
        data.extend(chunk)
    return bytes(data)


def serve(source, sink, lookup, edge=EDGE):
    if edge not in (256, 768):
        raise ValueError("invalid preview edge")
    while True:
        header = read_exact(source, 4)
        if header is None:
            return
        length, = struct.unpack('<I', header)
        if not 0 < length <= MAX_PATH:
            raise ValueError('invalid thumbnail path length')
        raw = read_exact(source, length)
        if raw is None:
            return
        packet = b'\0' * 4
        try:
            image = lookup(raw.decode('utf-8'), (edge, edge))
            if image is not None:
                image = image.convert('RGBA')
                image.thumbnail((edge, edge))
                width, height = image.size
                if 0 < width <= edge and 0 < height <= edge:
                    rgba = image.tobytes()
                    if len(rgba) == width * height * 4:
                        packet = struct.pack('<HH', width, height) + rgba
        except Exception:
            # A cache/backend error is a miss, never a source-media decode.
            pass
        sink.write(packet)
        sink.flush()


if __name__ == '__main__':
    sink = sys.stdout.buffer
    sys.stdout = sys.stderr  # third-party diagnostics cannot corrupt framing
    from thumbmoves import get_cached_thumbnail_image
    serve(sys.stdin.buffer, sink, get_cached_thumbnail_image,
          int(sys.argv[1]) if len(sys.argv) > 1 else EDGE)
