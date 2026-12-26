#!/usr/bin/env python3
"""Exercise actual independent Rust children using the WYAP/2 wire protocol.

Display-free and cross-platform. Not graphical or physical-GPU evidence.
"""
import argparse
import hashlib
import json
import os
import struct
import subprocess
from pathlib import Path

WIDTH, HEIGHT = 480, 280
FRAME_BYTES = WIDTH * HEIGHT * 4
HEADER = struct.Struct('<4sBBH8I')
SIZES = {(480, 280), (960, 560)}


def command(seq, kind, x=0, y=0):
    return struct.pack('<4sBBHIii', b'WYAP', 2, kind, 0, seq, x, y)


def configure(seq, density=1):
    return command(seq, 6, WIDTH * density, HEIGHT * density)


def frames(blob, commands):
    """Independently reconstruct all updates and reject malformed streams."""
    offset = 0
    previous = None
    size = None
    for seq, cmd in enumerate(commands, 1):
        if len(blob) - offset < HEADER.size:
            raise RuntimeError('Truncated native reply header')
        magic, version, kind, reserved, reply_seq, w, h, x, y, rw, rh, length = HEADER.unpack_from(blob, offset)
        if (magic, version, reserved, reply_seq) != (b'WYAP', 2, 0, seq) or (w, h) not in SIZES:
            raise RuntimeError('Invalid reply header or dimensions')
        config = cmd[5] == 6
        if config:
            expected_size = struct.unpack_from('<ii', cmd, 12)
            if kind != 128 or (w, h) != expected_size:
                raise RuntimeError('Missing full Configure baseline')
        elif size != (w, h) or previous is None:
            raise RuntimeError('Unexpected resolution or missing baseline')
        if kind == 130:
            if (x, y, rw, rh, length) != (0, 0, 0, 0, 0):
                raise RuntimeError('Invalid unchanged reply')
        elif kind in (128, 129):
            if not (0 < rw <= w and 0 < rh <= h and x + rw <= w and y + rh <= h and length == rw * rh * 4):
                raise RuntimeError('Invalid damage bounds or size')
            if kind == 128 and (x, y, rw, rh) != (0, 0, w, h):
                raise RuntimeError('Invalid full rectangle')
        else:
            raise RuntimeError('Unknown reply kind')
        offset += HEADER.size
        if len(blob) - offset < length:
            raise RuntimeError('Truncated native payload')
        payload = blob[offset:offset + length]
        offset += length
        if kind == 128:
            previous = bytearray(payload)
            size = w, h
        elif kind == 129:
            for row in range(rh):
                dest = ((y + row) * w + x) * 4
                source = row * rw * 4
                previous[dest:dest + rw * 4] = payload[source:source + rw * 4]
        yield bytes(previous), {'seq': seq, 'size': [w, h], 'kind': kind, 'payloadBytes': length}
    if offset != len(blob):
        raise RuntimeError('Unexpected extra native reply data')


def pixel(frame, x, y, density=1):
    offset = (y * density * WIDTH * density + x * density) * 4
    return tuple(frame[offset:offset + 4])


def smoke(directory):
    suffix = '.exe' if os.name == 'nt' else ''

    def spawn(name):
        binary = directory / (name + suffix)
        return subprocess.Popen([str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    eyes = spawn('wyndlet-xeyes')
    mines = None
    try:
        mines = spawn('wyndlet-minesweeper')
        if len({eyes.pid, mines.pid, os.getpid()}) != 3:
            raise RuntimeError('Expected two separate child process IDs')
        eye_commands = [configure(1), command(2, 2, -800, 140), command(3, 2, -800, 140),
                        command(4, 2, 1000, 140), command(5, 3), configure(6, 2),
                        command(7, 2, 1000, 140), command(8, 3), command(9, 1)]
        mine_commands = [configure(1), command(2, 5, 338, 256), command(3, 1), configure(4, 2),
                         command(5, 4, 138, 56), configure(6), command(7, 4, 418, 25)]
        results, metrics = [], []
        for proc, inputs in ((eyes, eye_commands), (mines, mine_commands)):
            data, error = proc.communicate(b''.join(inputs), timeout=20)
            if proc.returncode != 0:
                raise RuntimeError(f'Native app exited {proc.returncode}: {error.decode(errors="replace")}')
            decoded = list(frames(data, inputs))
            results.append([f for f, _ in decoded])
            metrics.append([m for _, m in decoded])
        e, m = results
        em, mm = metrics
        if e[0] == e[1] or e[1] != e[2] or e[2] == e[3] or e[0] != e[4] or e[5] == e[6] or e[5] != e[7] or e[7] != e[8]:
            raise RuntimeError('Xeyes failed to follow pointer or recenter at both resolutions')
        if em[1]['kind'] != 129 or not 0 < em[1]['payloadBytes'] < FRAME_BYTES or em[2]['kind'] != 130:
            raise RuntimeError('Expected reduced Xeyes damage and zero-payload no-op')
        if em[6]['kind'] != 129 or not 0 < em[6]['payloadBytes'] < 4 * FRAME_BYTES or em[8]['payloadBytes'] != 0:
            raise RuntimeError('Expected reduced 2x Xeyes damage and zero-payload no-op')
        if m[0] == m[1] or m[1] != m[2] or mm[1]['kind'] != 129 or mm[2]['kind'] != 130:
            raise RuntimeError('Flag must produce damage and repeated render must be unchanged')
        for frame, density in ((m[1], 1), (m[3], 2), (m[4], 2), (m[5], 1)):
            if pixel(frame, 338, 251, density) != (255, 125, 113, 255):
                raise RuntimeError('Flag did not survive density negotiation')
        if pixel(m[4], 128, 46, 2) != (38, 51, 67, 255) or pixel(m[5], 128, 46) != (38, 51, 67, 255):
            raise RuntimeError('Logical first reveal did not survive density negotiation')
        if m[0] != m[6]:
            raise RuntimeError('New game did not reset to initial board')
        return {'viewerIndependent': True, 'childPids': [eyes.pid, mines.pid],
                'frameHashes': [[hashlib.sha256(f).hexdigest() for f in fs] for fs in results],
                'wireUpdates': metrics, 'protocolVersion': 2,
                'cleanEofExit': True, 'renderedDesktopQualified': False}
    finally:
        for proc in (eyes, mines):
            if proc is not None and proc.poll() is None:
                proc.kill()
                proc.communicate(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--bin-dir', type=Path, required=True)
    args = parser.parse_args()
    print(json.dumps(smoke(args.bin_dir.resolve(strict=True)), indent=2))


if __name__ == '__main__':
    main()
