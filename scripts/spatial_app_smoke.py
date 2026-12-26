#!/usr/bin/env python3
"""Independent spatial-protocol decoder and display-free native Cog test."""
import argparse
import io
import math
import os
import queue
import struct
import subprocess
import tempfile
import threading
import time
import zlib
from pathlib import Path

HEAD = struct.Struct('<4sQB')
NODE = struct.Struct('<IB6Hb3BB')
NODE2 = struct.Struct('<IIB6Hb3BB')
GROUP = struct.Struct('<II3H3h3b')
CMD = struct.Struct('<4sQI')


def command(revision, node):
    return CMD.pack(b'WYC1', revision, node)


def exact(stream, size):
    value = stream.read(size)
    if len(value) != size:
        raise ValueError('truncated spatial scene')
    return value


def add(a, b):
    return tuple(x+y for x,y in zip(a,b))


def rotate(angles, point):
    # Independent direct Euler-vector oracle: Rx then Ry then Rz.
    yaw,pitch,roll = map(math.radians, angles)
    x,y,z = point
    y,z = math.cos(pitch)*y-math.sin(pitch)*z, math.sin(pitch)*y+math.cos(pitch)*z
    x,z = math.cos(yaw)*x+math.sin(yaw)*z, -math.sin(yaw)*x+math.cos(yaw)*z
    return (math.cos(roll)*x-math.sin(roll)*y, math.sin(roll)*x+math.cos(roll)*y, z)


def group_point(groups, group, point):
    while group:
        parent,pivot,translation,angles,_ = groups[group]
        rest = (pivot[0]-500,280-pivot[1],pivot[2])
        relative = tuple(a-b for a,b in zip(point,rest))
        point = add(add(rotate(angles,relative),rest),translation)
        group = parent
    return point


def placed_corners(groups, parent, rect, depth, elevation, yaw):
    x,y,w,h = rect
    center = (x+w/2-500,280-y-h/2,elevation+depth/2)
    return [group_point(groups,parent,add(center,rotate((yaw,0,0),(sx*w/2,sy*h/2,sz*depth/2))))
            for sx in (-1,1) for sy in (-1,1) for sz in (-1,1)]


def decode(stream, *, with_groups=False):
    magic, revision, count = HEAD.unpack(exact(stream, HEAD.size))
    if magic not in (b'WYS1',b'WYS2') or not revision or not 1 <= count <= 40:
        raise ValueError('invalid spatial scene header')
    hierarchical = magic == b'WYS2'
    groups = {}
    group_count = exact(stream,1)[0] if hierarchical else 0
    if group_count > 24:
        raise ValueError('spatial group budget exceeded')
    for _ in range(group_count):
        id_,parent,*values = GROUP.unpack(exact(stream,GROUP.size))
        pivot,translation,angles = tuple(values[:3]),tuple(values[3:6]),tuple(values[6:])
        if not id_ or id_ in groups or (parent and parent not in groups):
            raise ValueError('invalid group topology')
        level = 1 + (groups[parent][4] if parent else 0)
        if level > 4 or any(v > cap for v,cap in zip(pivot,(1000,560,180))) or any(abs(v)>128 for v in translation) or any(abs(v)>30 for v in angles):
            raise ValueError('invalid group transform')
        groups[id_] = (parent,pivot,translation,angles,level)
    nodes = {}
    budget = 4 * 1024 * 1024
    for _ in range(count):
        if hierarchical:
            id_, parent, action, x, y, w, h, depth, elevation, yaw, r, g, b, n = NODE2.unpack(exact(stream, NODE2.size))
        else:
            id_, action, x, y, w, h, depth, elevation, yaw, r, g, b, n = NODE.unpack(exact(stream, NODE.size))
            parent = 0
        if id_ in groups or (parent and parent not in groups):
            raise ValueError('invalid node parent or reused group ID')
        if not id_ or id_ in nodes or action not in (0, 1) or not (10 <= w and x+w <= 1000 and 10 <= h and y+h <= 560 and 0 < depth <= 72 and depth+elevation <= 100 and abs(yaw) <= 25 and n <= 56):
            raise ValueError('invalid spatial node bounds')
        angle = math.radians(yaw)
        hx = (w * abs(math.cos(angle)) + depth * abs(math.sin(angle))) / 2
        hz = (w * abs(math.sin(angle)) + depth * abs(math.cos(angle))) / 2
        cx, cz = x + w/2, elevation + depth/2
        if cx-hx < -.001 or cx+hx > 1000.001 or cz-hz < -.001 or cz+hz > 100.001:
            raise ValueError('turned node out of bounds')
        for px,py,pz in placed_corners(groups,parent,(x,y,w,h),depth,elevation,yaw):
            if not (-500.001 <= px <= 500.001 and -280.001 <= py <= 280.001 and -.001 <= pz <= 180.001):
                raise ValueError('transformed node out of bounds')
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
        nodes[id_] = {'parent': parent, 'action': bool(action), 'rect': (x,y,w,h), 'depth': depth, 'elevation': elevation, 'yaw': yaw, 'label': label.decode('ascii'), 'image': (iw,ih,rgba)}
    return (revision,nodes,groups) if with_groups else (revision,nodes)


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


POLL_NODE = 0xffffffff


def settle_previews(snapshot, exchange, *, timeout=20, delay=0.025):
    """Wait only for advertised asynchronous preview work, not arbitrary sleeps."""
    deadline = time.monotonic() + timeout
    while True:
        revision, nodes, _ = snapshot
        status = nodes.get(POLL_NODE)
        if status is None or not status['label'].startswith('PREVIEWS - '):
            return snapshot
        if status['action']:
            raise RuntimeError('preview polling sentinel must not be actionable')
        if time.monotonic() >= deadline:
            raise RuntimeError('preview worker did not settle before deadline')
        time.sleep(delay)
        snapshot = exchange(revision, POLL_NODE)
        if snapshot[0] != revision + 1:
            raise RuntimeError('uncorrelated preview poll revision')


def run(binary, root):
    # Initial thumbs, select PNG, slide, list, details, page forward/back,
    # select Album, enter it, go up again. Request revisions are exact.
    ids = [0,101,4,1,2,7,6,100,8,5,4,12,100,12]
    scenes = []
    hierarchies = []
    # Do not batch commands: the preview worker is asynchronous, and the
    # next request must refer to the actual most recently received scene.
    proc = subprocess.Popen([str(binary), '--root', str(root)],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    replies = queue.Queue(maxsize=2)

    def read_replies():
        try:
            while proc.stdout.peek(1):
                replies.put(decode(proc.stdout, with_groups=True))
            replies.put(None)
        except Exception as exc:
            replies.put(exc)

    threading.Thread(target=read_replies, daemon=True).start()

    def reply(timeout=8):
        try:
            result = replies.get(timeout=timeout)
        except queue.Empty as exc:
            raise RuntimeError('spatial child response timed out') from exc
        if isinstance(result, Exception):
            raise result
        return result

    def exchange(revision, node):
        proc.stdin.write(command(revision, node))
        proc.stdin.flush()
        result = reply()
        if result is None or result[0] != revision + 1:
            raise RuntimeError('uncorrelated scene revision')
        return result

    try:
        revision = 0
        for node in ids:
            snapshot = exchange(revision, node)
            snapshot = settle_previews(snapshot, exchange)
            revision, nodes, groups = snapshot
            scenes.append(nodes)
            hierarchies.append(groups)
        proc.stdin.close()
        if reply() is not None:
            raise RuntimeError('unexpected trailing spatial bytes')
        if proc.wait(timeout=8) != 0:
            raise RuntimeError('spatial child exited unsuccessfully')
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=8)
        if not proc.stdin.closed:
            proc.stdin.close()
        proc.stdout.close()
    # Require actual PNG pixels after settling; a placeholder or absent
    # image is still a hard failure, not an accepted asynchronous state.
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
    # After returning to root, slide -> tilt -> select -> flat. The same
    # child must emit a nested card with its own lift under the parent pitch.
    tilted = hierarchies[11]
    if tilted[1000][3] != (0,12,0) or tilted[1100][0] != 1000 or tilted[1100][2][2] != 24 or scenes[11][100]['parent'] != 1100:
        raise RuntimeError('missing nested filmstrip pose')
    if hierarchies[13][1000][3] != (0,0,0):
        raise RuntimeError('filmstrip did not return to flat pose')
    stale = subprocess.run([str(binary),'--root',str(root)], input=command(0,0)+command(9,101), capture_output=True, timeout=20)
    if stale.returncode == 0:
        raise RuntimeError('stale spatial command accepted')
    print(f'Independent MediaSlide process: {len(scenes)} valid scenes, image previews, navigation, nested transforms, stale rejection')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--bin-dir', type=Path, required=True)
    args = parser.parse_args()
    binary = (args.bin_dir / ('wyndlet-mediaslide.exe' if os.name == 'nt' else 'wyndlet-mediaslide')).resolve(strict=True)
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)/'fixture'
        fixture(root)
        run(binary, root)
