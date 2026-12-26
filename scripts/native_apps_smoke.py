#!/usr/bin/env python3
"""Exercise actual independent Rust children using the WYM7/WYE7/WYAP/4 wire protocol.

Display-free and cross-platform. Not graphical or physical-GPU evidence.
"""
import argparse
import hashlib
import json
import os
import struct
import subprocess
import queue
import threading
import time
from pathlib import Path

WIDTH, HEIGHT = 480, 280
FRAME_BYTES = WIDTH * HEIGHT * 4
HEADER = struct.Struct('<4sBBH8I')
ENVELOPE = struct.Struct('<4sII')
PRIMARY = 1
MAX_AUXILIARY = 4
SIZES = {(480, 280), (960, 560)}
MAX_TITLE = 20
DEFAULT_METADATA = {'title': 'Application', 'icon': [0] * 8, 'limits': [75, 155, 55, 155]}


def metadata_bytes(metadata):
    if metadata is None:
        return b'\0'
    title = metadata['title'].encode('ascii')
    return bytes([len(title)]) + title + bytes(metadata['icon']) + bytes(metadata['limits'])


def decode_metadata(blob, offset):
    if offset >= len(blob):
        raise RuntimeError('Missing metadata marker')
    n = blob[offset]
    offset += 1
    if n == 0:
        return None, offset
    if n > MAX_TITLE or len(blob) - offset < n + 12:
        raise RuntimeError('Oversized or truncated window metadata')
    title = blob[offset:offset + n]
    allowed = b'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 -'
    if title.strip() != title or any(c not in allowed for c in title):
        raise RuntimeError('Invalid title characters')
    icon = list(blob[offset + n:offset + n + 8])
    limits = list(blob[offset + n + 8:offset + n + 12])
    wmin, wmax, hmin, hmax = limits
    if not (75 <= wmin <= wmax <= 155 and 55 <= hmin <= hmax <= 155):
        raise RuntimeError('Invalid window size constraints')
    return {'title': title.decode('ascii'), 'icon': icon, 'limits': limits}, offset + n + 12


def command(seq, kind, x=0, y=0, surface=PRIMARY):
    return ENVELOPE.pack(b'WYM7', surface, 0) + struct.pack('<4sBBHIii', b'WYAP', 4, kind, 0, seq, x, y)


def configure(seq, density=1, surface=PRIMARY):
    return command(seq, 6, WIDTH * density, HEIGHT * density, surface)


def frames(blob, commands, allow_auxiliary=True):
    """Independent decoder: each surface owns its baseline, IDs never repeat."""
    offset = 0
    live = {PRIMARY: (None, None)}
    parents, descriptions = {}, {}
    highest = PRIMARY
    seq, next_event = 1, 1
    while offset < len(blob):
        if len(blob) - offset < ENVELOPE.size + 1 + HEADER.size:
            raise RuntimeError('Truncated native reply header')
        envelope, surface, opened = ENVELOPE.unpack_from(blob, offset)
        event = envelope == b'WYE7'
        if event:
            if surface not in live or live[surface][1] is None:
                raise RuntimeError('Event for unknown or unconfigured surface')
            cmd = None
        else:
            if seq > len(commands):
                raise RuntimeError('Unexpected command acknowledgement')
            cmd = commands[seq - 1]
            cmd_magic, target, reserved = ENVELOPE.unpack_from(cmd)
            if envelope != b'WYM7' or cmd_magic != b'WYM7' or reserved != 0 or surface != target or target not in live:
                raise RuntimeError('Invalid or retired surface identity')
        offset += ENVELOPE.size
        metadata, offset = decode_metadata(blob, offset)
        if len(blob) - offset < HEADER.size:
            raise RuntimeError('Truncated frame header')
        magic, version, kind, reserved, reply_seq, w, h, x, y, rw, rh, length = HEADER.unpack_from(blob, offset)
        if (magic, version, reserved, reply_seq) != (b'WYAP', 4, 0, next_event if event else seq) or (w, h) not in SIZES:
            raise RuntimeError('Invalid reply header or dimensions')
        previous, size = live[surface]
        op = None if event else cmd[ENVELOPE.size + 5]
        closing = op == 7
        parent = parents.get(surface)
        if (op == 6) != (metadata is not None):
            raise RuntimeError('Missing or unsolicited metadata')
        if metadata is not None and surface in descriptions and descriptions[surface] != metadata:
            raise RuntimeError('Metadata changed during surface lifetime')
        if closing and surface in parents.values():
            raise RuntimeError('Retire descendants first')
        if closing:
            if surface == PRIMARY or opened or kind != 130 or (w, h) != (size or (WIDTH, HEIGHT)):
                raise RuntimeError('Invalid close acknowledgement')
        elif op == 6:
            expected_size = struct.unpack_from('<ii', cmd, ENVELOPE.size + 12)
            if kind != 128 or (w, h) != expected_size:
                raise RuntimeError('Missing full Configure baseline')
        elif size != (w, h) or previous is None:
            raise RuntimeError('Unexpected resolution or missing baseline')
        may_open = surface == PRIMARY if event else (op in (4, 5, 9) or (op == 8 and bool(struct.unpack_from('<i', cmd, ENVELOPE.size + 16)[0] & 1)))
        if event and kind == 130 and not opened:
            raise RuntimeError('Empty unsolicited event')
        if opened and (not allow_auxiliary or len(live) > MAX_AUXILIARY or opened <= highest or not may_open):
            raise RuntimeError('Invalid auxiliary announcement')
        if op == 12 and (kind != 128 or opened):
            raise RuntimeError('Resync requires a full existing baseline without an announcement')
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
        if op == 12 and payload != previous:
            raise RuntimeError('Resync changed the last published raster')
        if closing:
            del live[surface]
            parents.pop(surface, None)
            descriptions.pop(surface, None)
        else:
            if metadata is not None:
                descriptions[surface] = metadata
            if kind == 128:
                previous = bytearray(payload)
                size = w, h
            elif kind == 129:
                for row in range(rh):
                    dest = ((y + row) * w + x) * 4
                    source = row * rw * 4
                    previous[dest:dest + rw * 4] = payload[source:source + rw * 4]
            live[surface] = previous, size
        if opened:
            live[opened] = None, None
            parents[opened] = surface
            highest = opened
        yield bytes(previous) if previous is not None and not closing else b'', {
            'seq': reply_seq, 'event': event, 'surface': surface, 'opened': opened or None,
            'closed': closing, 'parent': parent, 'metadata': metadata, 'size': [w, h], 'kind': kind, 'payloadBytes': length}
        if event:
            next_event += 1
        else:
            seq += 1
    if seq != len(commands) + 1:
        raise RuntimeError('Missing command acknowledgement')


def pixel(frame, x, y, density=1):
    offset = (y * density * WIDTH * density + x * density) * 4
    return tuple(frame[offset:offset + 4])


def timed_smoke(directory):
    """Read actual WYE7 events while leaving stdin open and sending no commands."""
    suffix = '.exe' if os.name == 'nt' else ''
    proc = subprocess.Popen([str(directory / ('wyndlet-xeyes' + suffix))],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    packets = queue.Queue(maxsize=8)
    history, inputs = [], []

    def read_exact(length):
        data = proc.stdout.read(length)
        if len(data) != length:
            raise RuntimeError('Truncated timed surface message')
        return data

    def read_packets():
        try:
            while True:
                envelope = proc.stdout.read(ENVELOPE.size)
                if not envelope:
                    packets.put(None, timeout=10)
                    return
                if len(envelope) != ENVELOPE.size:
                    raise RuntimeError('Truncated timed envelope')
                marker = read_exact(1)
                n = marker[0]
                if n > MAX_TITLE:
                    raise RuntimeError('Timed metadata too large')
                meta = read_exact(n + 12) if n else b''
                header = read_exact(HEADER.size)
                length = HEADER.unpack(header)[-1]
                if length > WIDTH * HEIGHT * 16:
                    raise RuntimeError('Timed payload exceeds maximum')
                packets.put(envelope + marker + meta + header + read_exact(length), timeout=10)
        except Exception as error:
            try:
                packets.put(error, timeout=1)
            except queue.Full:
                pass

    reader = threading.Thread(target=read_packets, daemon=True)
    reader.start()

    def receive(predicate, timeout=8):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                packet = packets.get(timeout=max(.01, deadline - time.monotonic()))
            except queue.Empty:
                break
            if packet is None or isinstance(packet, Exception):
                raise RuntimeError(f'Timed application stream stopped: {packet}')
            history.append(packet)
            magic, surface, opened = ENVELOPE.unpack_from(packet)
            _, offset = decode_metadata(packet, ENVELOPE.size)
            header = HEADER.unpack_from(packet, offset)
            if predicate(magic, surface, opened, header):
                return magic, surface, opened, header
        raise RuntimeError('Timed application event did not arrive')

    def send(cmd):
        inputs.append(cmd)
        proc.stdin.write(cmd)
        proc.stdin.flush()
        return receive(lambda magic, surface, opened, header: magic == b'WYM7' and header[4] == len(inputs))

    try:
        send(configure(1))
        send(command(2, 4, 141, 142))
        first = receive(lambda magic, surface, opened, header: magic == b'WYE7')
        second = receive(lambda magic, surface, opened, header: magic == b'WYE7')
        if second[3][4] != first[3][4] + 1 or first[3][-1] == 0 or second[3][-1] == 0:
            raise RuntimeError('Expected consecutive autonomous pixel updates')
        # An event may race the new Configure. Both must reconstruct in stream order.
        send(configure(3, 2))
        receive(lambda magic, surface, opened, header: magic == b'WYE7' and header[5:7] == (960, 560))
        refreshed = send(command(4, 12))
        if refreshed[3][2] != 128 or refreshed[3][5:7] != (960, 560):
            raise RuntimeError('Timed resync did not return a complete current raster')
        send(command(5, 4, 141, 142))  # disable animation
        send(command(6, 4, 370, 261))  # schedule About
        announcement = receive(lambda magic, surface, opened, header: magic == b'WYE7' and opened != 0)
        child = announcement[2]
        if announcement[1] != PRIMARY or child <= PRIMARY:
            raise RuntimeError('Invalid timer-created child')
        send(configure(7, surface=child))
        send(command(8, 12, surface=child))
        send(command(9, 7, surface=child))
        proc.stdin.close()
        reader.join(timeout=8)
        if reader.is_alive() or proc.wait(timeout=8) != 0:
            raise RuntimeError('Timed application did not exit cleanly on EOF')
        while not packets.empty():
            packet = packets.get_nowait()
            if isinstance(packet, Exception):
                raise packet
            if packet is not None:
                history.append(packet)
        decoded = list(frames(b''.join(history), inputs))
        events = [meta for _, meta in decoded if meta['event']]
        return {'pid': proc.pid, 'events': events, 'timerOpenedSurface': child,
                'commandAcknowledgements': len(inputs), 'cleanEofExit': True}
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=5)
        if not proc.stdin.closed:
            proc.stdin.close()
        proc.stdout.close()
        proc.stderr.close()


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
                        command(7, 2, 1000, 140), command(8, 3), command(9, 1),
                        command(10, 5, 140, 142), configure(11, surface=2),
                        command(12, 5, 140, 142), configure(13, 2, surface=3),
                        command(14, 5, 140, 142), configure(15, surface=4),
                        command(16, 5, 140, 142), configure(17, surface=5),
                        command(18, 5, 140, 142), command(19, 7, surface=3),
                        command(20, 5, 140, 142), configure(21, surface=6),
                        command(22, 1, surface=2), command(23, 1, surface=4),
                        command(24, 1, surface=5), command(25, 1, surface=6),
                        command(26, 7, surface=4), command(27, 5, 140, 142, surface=2),
                        configure(28, surface=7), command(29, 7, surface=7), command(30, 7, surface=2)]
        mine_commands = [configure(1), command(2, 5, 338, 256), command(3, 1), configure(4, 2),
                         command(5, 4, 138, 56), configure(6), command(7, 4, 418, 25),
                         command(8, 4, 418, 249), configure(9, 2, surface=2),
                         command(10, 5, 338, 256), command(11, 1, surface=2),
                         command(12, 7, surface=2), command(13, 1),
                         command(14, 4, 418, 249), configure(15, surface=3),
                         command(16, 7, surface=3),
                         command(17, 11, 1), command(18, 8, 0x4f, 1), command(19, 8, 0x4f, 0),
                         command(20, 9, ord('f')), command(21, 10, 0, -120),
                         command(22, 8, 0x2c, 1), command(23, 8, 0x2c, 0),
                         command(24, 9, ord('h')), configure(25, surface=4),
                         command(26, 11, 0), command(27, 7, surface=4), command(28, 9, ord('n')),
                         command(29, 5, 338, 256), command(30, 12), command(31, 1),
                         configure(32, 2), command(33, 12), command(34, 5, 338, 256), command(35, 12)]
        results, metrics = [], []
        for proc, inputs in ((eyes, eye_commands), (mines, mine_commands)):
            data, error = proc.communicate(b''.join(inputs), timeout=20)
            if proc.returncode != 0:
                raise RuntimeError(f'Native app exited {proc.returncode}: {error.decode(errors="replace")}')
            decoded = list(frames(data, inputs, allow_auxiliary=True))
            results.append([f for f, _ in decoded])
            metrics.append([m for _, m in decoded])
        e, m = results
        em, mm = metrics
        for records, name, popup, index in ((em, 'Xeyes', 'Xeyes About', 10), (mm, 'Minesweeper', 'Mine Help', 8)):
            primary_meta = records[0]['metadata']
            auxiliary_meta = records[index]['metadata']
            if (primary_meta['title'] != name or auxiliary_meta['title'] != popup or
                not any(primary_meta['icon']) or auxiliary_meta['limits'] != [90, 135, 80, 130] or
                records[index]['parent'] != PRIMARY):
                raise RuntimeError('Application-supplied metadata not preserved')
        if (em[26]['opened'] != 7 or em[27]['parent'] != 2 or
            not em[28]['closed'] or not em[29]['closed']):
            raise RuntimeError('Nested About hierarchy did not retire leaf first')
        if e[0] == e[1] or e[1] != e[2] or e[2] == e[3] or e[0] != e[4] or e[5] == e[6] or e[5] != e[7] or e[7] != e[8]:
            raise RuntimeError('Xeyes failed to follow pointer or recenter at both resolutions')
        if em[1]['kind'] != 129 or not 0 < em[1]['payloadBytes'] < FRAME_BYTES or em[2]['kind'] != 130:
            raise RuntimeError('Expected reduced Xeyes damage and zero-payload no-op')
        if em[6]['kind'] != 129 or not 0 < em[6]['payloadBytes'] < 4 * FRAME_BYTES or em[8]['payloadBytes'] != 0:
            raise RuntimeError('Expected reduced 2x Xeyes damage and zero-payload no-op')
        if [em[i]['opened'] for i in (9, 11, 13, 15, 17, 19)] != [2, 3, 4, 5, None, 6]:
            raise RuntimeError('Xeyes multiple-window capacity or monotonic reuse failed')
        if not em[18]['closed'] or e[8] != e[9] or e[8] != e[19]:
            raise RuntimeError('Creating/closing an About surface changed primary pixels')
        if any(e[a] != e[b] or em[b]['kind'] != 130 for a, b in ((10, 21), (14, 22), (16, 23), (20, 24))):
            raise RuntimeError('Independent surface baseline was lost under multiplexing')
        if m[0] == m[1] or m[1] != m[2] or mm[1]['kind'] != 129 or mm[2]['kind'] != 130:
            raise RuntimeError('Flag must produce damage and repeated render must be unchanged')
        for frame, density in ((m[1], 1), (m[3], 2), (m[4], 2), (m[5], 1)):
            if pixel(frame, 338, 251, density) != (255, 125, 113, 255):
                raise RuntimeError('Flag did not survive density negotiation')
        if pixel(m[4], 128, 46, 2) != (38, 51, 67, 255) or pixel(m[5], 128, 46) != (38, 51, 67, 255):
            raise RuntimeError('Logical first reveal did not survive density negotiation')
        if m[0] != m[6]:
            raise RuntimeError('New game did not reset to initial board')
        if mm[7]['opened'] != 2 or mm[8]['surface'] != 2 or mm[8]['size'] != [960, 560] or m[8] == m[3]:
            raise RuntimeError('Minesweeper did not create a distinct auxiliary surface')
        if m[6] != m[7] or m[8] != m[10] or mm[10]['kind'] != 130:
            raise RuntimeError('Auxiliary baseline contaminated the board or vice versa')
        if not mm[11]['closed'] or m[9] != m[12] or pixel(m[12], 338, 251) != (255, 125, 113, 255):
            raise RuntimeError('Closing help changed the primary board')
        if mm[13]['opened'] != 3 or mm[14]['surface'] != 3 or not mm[15]['closed']:
            raise RuntimeError('Auxiliary ID was not retired and replaced')
        if pixel(m[17], 151, 44) != (255, 223, 96, 255) or m[17] != m[18]:
            raise RuntimeError('Physical key movement/release did not select the expected cell')
        if pixel(m[19], 162, 51) != (255, 125, 113, 255):
            raise RuntimeError('Committed text did not flag the selected cell')
        if pixel(m[20], 151, 69) != (255, 223, 96, 255):
            raise RuntimeError('Wheel did not move selection by one row')
        if pixel(m[21], 156, 74) != (38, 51, 67, 255) or m[21] != m[22]:
            raise RuntimeError('Space did not reveal the selected cell')
        if mm[23]['opened'] != 4 or mm[24]['surface'] != 4 or not mm[26]['closed']:
            raise RuntimeError('Keyboard text did not open a distinct Help surface')
        if m[25] != m[27] or pixel(m[25], 151, 69) == (255, 223, 96, 255):
            raise RuntimeError('Focus loss failed to clear keyboard mode or ignored input')
        if m[28] != m[29] or m[29] != m[30] or mm[29]['kind'] != 128 or mm[30]['kind'] != 130:
            raise RuntimeError('Resync changed flagged board or following unchanged frame')
        if m[31] != m[32] or mm[32]['kind'] != 128 or m[33] != m[34] or mm[34]['kind'] != 128 or m[32] == m[34]:
            raise RuntimeError('Double-resolution resync lost the current board baseline')
        return {'viewerIndependent': True, 'childPids': [eyes.pid, mines.pid],
                'frameHashes': [[hashlib.sha256(f).hexdigest() for f in fs] for fs in results],
                'wireUpdates': metrics, 'protocolVersion': 4, 'surfaceProtocolVersion': 7,
                'timedEvents': timed_smoke(directory),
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
