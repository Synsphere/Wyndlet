#!/usr/bin/env python3
"""Independent spatial-protocol decoder and display-free native Cog test."""
import argparse
import io
import math
import os
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

HEAD = struct.Struct('<4sQB')
NODE = struct.Struct('<IB6Hb3BB')
CMD = struct.Struct('<4sQI')


def command(revision, node):
    return CMD.pack(b'WYC1', revision, node)


def exact(stream, size):
    value = stream.read(size)
    if len(value) != size:
        raise ValueError('truncated spatial scene')
    return value


def decode(stream):
    magic, revision, count = HEAD.unpack(exact(stream, HEAD.size))
    if magic != b'WYS1' or not revision or not 1 <= count <= 40:
        raise ValueError('invalid spatial scene header')
    nodes = {}
    budget = 4 * 1024 * 1024
    for _ in range(count):
        id_, action, x, y, w, h, depth, elevation, yaw, r, g, b, n = NODE.unpack(exact(stream, NODE.size))
        if not id_ or id_ in nodes or action not in (0, 1) or not (10 <= w and x+w <= 1000 and 10 <= h and y+h <= 560 and 0 < depth <= 72 and depth+elevation <= 100 and abs(yaw) <= 25 and n <= 56):
            raise ValueError('invalid spatial node bounds')
        angle = math.radians(yaw)
        hx = (w * abs(math.cos(angle)) + depth * abs(math.sin(angle))) / 2
        hz = (w * abs(math.sin(angle)) + depth * abs(math.cos(angle))) / 2
        cx, cz = x + w/2, elevation + depth/2
        if cx-hx < -.001 or cx+hx > 1000.001 or cz-hz < -.001 or cz+hz > 100.001:
            raise ValueError('turned node out of bounds')
        label = exact(stream, n)
        if any(not 32 <= b <= 126 for b in label):
            raise ValueError('invalid spatial label')
        iw, ih = struct.unpack('<HH', exact(stream, 4))
        rgba = b''
        if iw or ih:
            if not (1 <= iw <= 256 and 1 <= ih <= 256 and iw * ih * 4 <= budget):
                raise ValueError('invalid preview extent/budget')
            rgba = exact(stream, iw * ih * 4)
            budget -= len(rgba)
        nodes[id_] = {'action': bool(action), 'rect': (x,y,w,h), 'depth': depth, 'elevation': elevation, 'yaw': yaw, 'label': label.decode('ascii'), 'image': (iw,ih,rgba)}
    return revision, nodes


def png(path):
    # Deterministic actual RGB PNG, no third-party Python dependency.
    def chunk(kind, payload):
        return struct.pack('>I', len(payload)) + kind + payload + struct.pack('>I', zlib.crc32(kind + payload))
    w, h = 48, 32
    pixels = b''.join(b'\0' + bytes(c for x in range(w) for c in (x*5 % 256, y*7 % 256, 130)) for y in range(h))
    path.write_bytes(b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', w,h,8,2,0,0,0)) + chunk(b'IDAT', zlib.compress(pixels)) + chunk(b'IEND', b''))


def fixture(root):
    root.mkdir(parents=True, exist_ok=True)
    (root/'Album').mkdir()
    (root/'Album'/'inside.txt').write_text('synthetic fixture', encoding='utf-8')
    png(root/'01.png')
    png(root/'02.png')
    for i in range(8):
        (root/f'file-{i}.txt').write_text('synthetic fixture', encoding='utf-8')


def run(binary, root):
    # Initial thumbs, select PNG, slide, list, details, page forward/back,
    # select Album, enter it, go up again. Request revisions are exact.
    ids = [0,101,4,1,2,7,6,100,8,5]
    wire = b''.join(command(i, node) for i, node in enumerate(ids))
    proc = subprocess.run([str(binary), '--root', str(root)], input=wire, capture_output=True, timeout=40, check=True)
    stream = io.BytesIO(proc.stdout)
    scenes = []
    for expected in range(1,len(ids)+1):
        revision, nodes = decode(stream)
        if revision != expected:
            raise RuntimeError('uncorrelated scene revision')
        scenes.append(nodes)
    if stream.read(1):
        raise RuntimeError('unexpected trailing spatial bytes')
    if not scenes[0][101]['image'][2] or not scenes[2][21]['image'][2]:
        raise RuntimeError('missing real PNG previews')
    if not any(n['yaw'] for n in scenes[2].values()):
        raise RuntimeError('slide view has no turned geometry')
    if 'FILE' not in scenes[3][101]['label'] or ' B' not in scenes[4][101]['label']:
        raise RuntimeError('list/details not distinct')
    if 'PAGE 2/' not in scenes[5][22]['label'] or 'inside.txt'.upper() not in scenes[8][100]['label'].upper():
        raise RuntimeError('paging or directory navigation failed')
    if scenes[9][20]['label'] != 'ROOT' or scenes[9][5]['action']:
        raise RuntimeError('root boundary failed')
    stale = subprocess.run([str(binary),'--root',str(root)], input=command(0,0)+command(9,101), capture_output=True, timeout=20)
    if stale.returncode == 0:
        raise RuntimeError('stale spatial command accepted')
    print(f'Independent MediaSlide process: {len(scenes)} valid scenes, image previews, navigation, stale rejection')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--bin-dir', type=Path, required=True)
    args = parser.parse_args()
    binary = (args.bin_dir / ('wyndlet-mediaslide.exe' if os.name == 'nt' else 'wyndlet-mediaslide')).resolve(strict=True)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)/'fixture'
        fixture(root)
        run(binary, root)
