#!/usr/bin/env python3
"""Exercise both actual built Rust children over their private stdio protocol.

This lane is cross-platform and display-free. It is not rendered UI evidence.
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
HEADER = struct.Struct('<4sBBHIIII')


def command(seq, kind, x=0, y=0):
    return struct.pack('<4sBBHIii', b'WYAP', 1, kind, 0, seq, x, y)


def frames(blob, count):
    if len(blob) != count * (HEADER.size + FRAME_BYTES):
        raise RuntimeError('Unexpected reply length')
    for i in range(count):
        offset = i * (HEADER.size + FRAME_BYTES)
        if HEADER.unpack_from(blob, offset) != (b'WYAP', 1, 128, 0, i + 1, WIDTH, HEIGHT, FRAME_BYTES):
            raise RuntimeError('Incorrect native frame header, size or sequence')
        yield blob[offset + HEADER.size:offset + HEADER.size + FRAME_BYTES]


def pixel(frame, x, y):
    offset = (y * WIDTH + x) * 4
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
        eye_commands = [command(1, 1), command(2, 2, -800, 140), command(3, 2, 1000, 140), command(4, 3)]
        mine_commands = [command(1, 1), command(2, 5, 338, 256), command(3, 4, 138, 56), command(4, 4, 418, 25)]
        results = []
        for proc, inputs in ((eyes, eye_commands), (mines, mine_commands)):
            data, error = proc.communicate(b''.join(inputs), timeout=20)
            if proc.returncode != 0:
                raise RuntimeError(f'Native app exited {proc.returncode}: {error.decode(errors="replace")}')
            results.append(list(frames(data, len(inputs))))
        e, m = results
        if e[0] == e[1] or e[1] == e[2] or e[0] != e[3]:
            raise RuntimeError('Xeyes failed to follow pointer or recenter')
        if m[0] == m[1]:
            raise RuntimeError('Flag did not change the frame')
        if pixel(m[1], 138 + 200, 44 + 200 + 7) != (255, 125, 113, 255):
            raise RuntimeError('Flag was not drawn on the requested cell')
        if pixel(m[2], 128, 46) != (38, 51, 67, 255):
            raise RuntimeError('First reveal did not produce a safe open cell')
        if m[0] != m[3]:
            raise RuntimeError('New game did not reset to initial board')
        return {'viewerIndependent': True, 'childPids': [eyes.pid, mines.pid],
                'frameHashes': [[hashlib.sha256(f).hexdigest() for f in fs] for fs in results],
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
