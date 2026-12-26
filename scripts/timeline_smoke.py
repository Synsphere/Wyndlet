#!/usr/bin/env python3
"""Real independent Rust timeline processes, using synthetic upstream-format evidence."""
import argparse
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import wave
from spatial_app_smoke import command, decode

HASH = 'a' * 64


def fixture(root, adapter):
    root.mkdir(parents=True, exist_ok=True)
    path = root / f'{adapter}.json'
    if adapter == 'stemlab':
        # Nonuniform sample anchors and a nonzero Beat 1, not a fixed BPM grid.
        data = {'schema': 'stemlab.beat-timeline.v1', 'pips_per_beat': 64,
                'source_audio': {'sha256': HASH, 'sample_rate': 48000, 'num_frames': 480000, 'num_channels': 2},
                'consensus_sha256': 'b' * 64, 'origin_beat': 1, 'review_status': 'estimated',
                'beats': [{'beat': i, 'frame': f, 'source': 'consensus', 'reference_frame': f}
                          for i, f in enumerate([2400, 26400, 50400, 78000, 100000, 124000, 150000, 176000, 200000, 226000, 252000, 280000, 305000, 330000, 356000, 382000, 408000, 432000, 456000])]}
    elif adapter == 'framerudiments':
        data = {'schema': 'framerudiments.timeline-interchange.v1', 'name': 'Synthetic NTSC edit', 'fps': [30000, 1001],
                'tracks': [{'id': 'V1', 'kind': 'video', 'items': [
                    {'type': 'clip', 'id': 'a', 'name': 'First shot', 'source': {'uri': 'not-loaded.mp4', 'sha256': HASH}, 'source_fps': [30000,1001], 'source_start_frame': 0, 'duration_frames': 150},
                    {'type': 'transition', 'id': 'fade', 'style': 'dissolve', 'in_frames': 15, 'out_frames': 15},
                    {'type': 'clip', 'id': 'b', 'name': 'Second shot', 'source': {'uri': 'not-loaded.mp4', 'sha256': HASH}, 'source_fps': [30000,1001], 'source_start_frame': 300, 'duration_frames': 150}]},
                    {'id': 'A1', 'kind': 'audio', 'items': [{'type': 'gap', 'id': 'silence', 'duration_frames': 300}]}],
                'markers': [{'id': 'drop', 'name': 'DROP', 'frame': 150, 'duration_frames': 0, 'color': 'YELLOW'}]}
    elif adapter == 'tunemoves':
        data = {'schema_version': 1, 'project_id': 'synthetic', 'revision': 3, 'title': 'Synthetic TuneMoves score',
                'duration_seconds': 12, 'sample_rate': 48000, 'ticks_per_beat': 480,
                'tempo_changes': [{'tick': 0, 'microseconds_per_beat': 500000}, {'tick': 3840, 'microseconds_per_beat': 600000}],
                'lanes': [{'id': 'bass', 'title': 'Bass notes', 'kind': 'midi', 'content': {'type': 'notes', 'items': [
                    {'start': i*.5, 'end': i*.5+.375, 'value': 36+(i%4)*4, 'start_tick': i*480, 'end_tick': i*480+360} for i in range(8)]}},
                    {'id': 'melody', 'title': 'Melody notes', 'kind': 'midi', 'content': {'type': 'notes', 'items': [
                    {'start': 4+i*.6, 'end': 4+i*.6+.45, 'value': 60+(i%4)*4, 'start_tick': 3840+i*480, 'end_tick': 3840+i*480+360} for i in range(12)]}},
                    {'id': 'audio', 'title': 'Audio', 'kind': 'midi', 'audio_clips': [{'id': 'c', 'start': 2, 'end': 8, 'label': 'Vocal take'}], 'content': {'type': 'notes', 'items': []}}],
                'grid': [{'time': i*.5, 'label': str(i+1)} for i in range(8)]+[{'time': 4+i*.6, 'label': str(i+9)} for i in range(13)],
                'sections': [{'name': 'Verse', 'start': 0, 'end': 4}, {'name': 'Chorus', 'start': 4, 'end': 12}],
                'automation': {'curves': [{'id':'gain','title':'Bass','parameter':'gain','initial':0,'disabled':False,'points':[{'sample':0,'tick':0,'value':-10},{'sample':240000,'tick':4800,'value':-2}]}], 'omitted':0}}
    else:
        raise ValueError('unsupported adapter')
    path.write_text(json.dumps(data), encoding='utf-8')
    return path


def static_stem_fixture(root):
    def save(path, data):
        target = root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(json.dumps(data), encoding='utf-8')
    save('data/timeline.json', {'hash': HASH, 'duration_seconds': 10., 'canonical': {'title': 'Synthetic saved analysis'}})
    save('waveforms/a25432e2fa3d9592565f4995.json', {'sample_rate': 48000, 'frames': 480000, 'duration_seconds': 10., 'points': 100, 'min': [-((i%9)+1)/10 for i in range(100)], 'max': [((i%8)+1)/10 for i in range(100)]})
    save('data/beats/consensus.json', {'beats': [.4+i*.5 for i in range(20)], 'downbeats': [.4+i*2 for i in range(5)]})
    save('data/lyric-audition.json', {'schema':'stemlab.lyric-audition-reference.v1','source_sha256':HASH,'items':[{'id':'line','start':1,'end':4,'label':'Synthetic lyric'}], 'words':[{'id':'word','lineId':'line','start':1,'end':2,'label':'Synthetic'}]})
    return root


def run(binary, path, adapter, pages):
    ids = [0, 2, 5, 30, 1] + ([7, 6] if pages else [])
    source = path.read_bytes() if path.is_file() else None
    proc = subprocess.run([str(binary), f'--{adapter}-timeline', str(path)], input=b''.join(command(i, n) for i,n in enumerate(ids)), capture_output=True, timeout=30, check=True)
    stream = io.BytesIO(proc.stdout)
    scenes = []
    for expected in range(1, len(ids)+1):
        revision, nodes = decode(stream)
        if revision != expected or not 16 <= len(nodes) <= 40:
            raise RuntimeError('Timeline scene correlation/budget failed')
        if not any(node['depth'] > 20 and node['action'] for node in nodes.values()):
            raise RuntimeError('No physical timeline solids')
        scenes.append(nodes)
    if stream.read(1) or scenes[0][23]['label'] == scenes[1][23]['label']:
        raise RuntimeError('Unexpected payload or zoom did not change time range')
    if 'Cursor' not in scenes[3][22]['label']:
        raise RuntimeError('Inspection cursor did not move')
    if pages and scenes[4][23]['label'] == scenes[5][23]['label']:
        raise RuntimeError('Lane paging did not change page')
    if source is not None and source != path.read_bytes():
        raise RuntimeError('Read-only source changed')
    stale = subprocess.run([str(binary), f'--{adapter}-timeline', str(path)], input=command(0,0)+command(9,2), capture_output=True, timeout=30)
    if stale.returncode == 0:
        raise RuntimeError('Stale timeline action accepted')
    print(f'{adapter}: {len(scenes)} real process scene snapshots, navigation and stale-action isolation')


def transport_test(binary, path):
    source = path.read_bytes()
    proc = subprocess.Popen([str(binary), '--stemlab-timeline', str(path)], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        rev = 0
        def send(node):
            nonlocal rev
            proc.stdin.write(command(rev,node)); proc.stdin.flush()
            new, scene = decode(proc.stdout)
            if new != rev+1: raise RuntimeError('Transport revision mismatch')
            rev = new
            return scene
        send(0)
        playing = send(8)
        if 0xffffffff not in playing or playing[8]['label'] != 'PAUSE':
            raise RuntimeError('Silent transport did not advertise polling')
        time.sleep(.15)
        polled = send(0xffffffff)
        if float(polled[21]['label'][:-1]) < .08: raise RuntimeError('Playhead did not advance')
        paused = send(8)
        if 0xffffffff in paused: raise RuntimeError('Paused timeline still polls')
        cue = send(9)
        if not cue[10]['action'] or not cue[11]['action']: raise RuntimeError('Scratch cue not selected')
        moved = send(11)
        if moved[22]['label'] == cue[22]['label']: raise RuntimeError('Sample-step cue edit did not change')
        send(12)
        proc.stdin.close()
        if proc.wait(timeout=10): raise RuntimeError('Transport child failed')
        if path.read_bytes()!=source: raise RuntimeError('Source was edited')
    finally:
        if proc.poll() is None: proc.kill(); proc.wait()
    # Device-free admission validates the actual PCM file without playing it.
    wav=path.with_suffix('.wav')
    with wave.open(str(wav),'wb') as out:
        out.setnchannels(1);out.setsampwidth(2);out.setframerate(8000);out.writeframes(b'\0\0'*80000)
    result=subprocess.run([str(binary),'--stemlab-timeline',str(path),'--audio',str(wav)],input=command(0,0),capture_output=True,timeout=20,check=True)
    _,scene=decode(io.BytesIO(result.stdout))
    if 'AUDITION' not in scene[22]['label']: raise RuntimeError('Explicit audition identity not displayed')


def session_test(binary, path, root):
    source = path.read_bytes()
    session_dir = root / 'timeline-session'
    args = [str(binary), '--stemlab-timeline', str(path), '--session', str(session_dir)]

    first = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        revision = 0
        def send(node):
            nonlocal revision
            first.stdin.write(command(revision, node))
            first.stdin.flush()
            new, scene = decode(first.stdout)
            if new != revision + 1:
                raise RuntimeError('Session writer revision mismatch')
            revision = new
            return scene

        send(0)
        snap = send(14)
        if snap[14]['label'] != 'SNAP OFF':
            raise RuntimeError('Session smoke fixture failed to disable snapping')
        added = send(9)
        moved = send(11)
        if moved[22]['label'] == added[22]['label']:
            raise RuntimeError('Session fixture cue did not move')
        undo_scene = send(12)
        cue_ids = [node_id for node_id, node in undo_scene.items() if node['label'] == 'Cue']
        if len(cue_ids) != 1:
            raise RuntimeError('Undo did not leave exactly one scratch cue')
        undone = send(cue_ids[0])
        if undone[22]['label'] != added[22]['label']:
            raise RuntimeError('Session fixture Undo did not restore cue')
        first.stdin.close()
        if first.wait(timeout=10):
            raise RuntimeError('Session writer process failed')
    finally:
        if first.poll() is None:
            first.kill()
            first.wait()

    second = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    try:
        revision = 0
        def send(node):
            nonlocal revision
            second.stdin.write(command(revision, node))
            second.stdin.flush()
            new, scene = decode(second.stdout)
            if new != revision + 1:
                raise RuntimeError('Session recovery revision mismatch')
            revision = new
            return scene

        send(0)
        paged = send(7)  # The scratch-cue lane is appended after source lanes.
        cue_ids = [node_id for node_id, node in paged.items() if node['label'] == 'Cue']
        if len(cue_ids) != 1:
            raise RuntimeError('Recovered scratch cue is not visible exactly once')
        cue_id = cue_ids[0]
        before = send(cue_id)[22]['label']
        if 'Local cue' not in before:
            raise RuntimeError('Recovered scratch cue detail is missing')

        send(16)  # Redo the cue move saved before the process exited.
        after = send(cue_id)[22]['label']
        if after == before:
            raise RuntimeError('Persisted Redo did not survive process restart')

        send(12)
        restored = send(cue_id)[22]['label']
        if restored != before:
            raise RuntimeError('Persisted Undo did not restore the pre-Redo cue')
        second.stdin.close()
        if second.wait(timeout=10):
            raise RuntimeError('Session recovery process failed')
    finally:
        if second.poll() is None:
            second.kill()
            second.wait()

    if path.read_bytes() != source:
        raise RuntimeError('Session editing changed source evidence')
    print('session: committed scratch cue and Undo/Redo survive a real process restart')


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--bin-dir', type=Path, required=True)
    args = p.parse_args()
    binary = (args.bin_dir / ('wyndlet-timeline.exe' if os.name == 'nt' else 'wyndlet-timeline')).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for adapter in ('stemlab','framerudiments','tunemoves'):
            run(binary, fixture(root,adapter), adapter, adapter != 'stemlab')
        run(binary, static_stem_fixture(root/'export'), 'stemlab', True)
        transport_test(binary, root/'stemlab.json')
        session_test(binary, root/'stemlab.json', root)
        invalid = root/'invalid.json'
        invalid.write_text('{"schema_version":2}', encoding='utf-8')
        if subprocess.run([str(binary),'--tunemoves-timeline',str(invalid)],input=command(0,0),capture_output=True,timeout=30).returncode == 0:
            raise RuntimeError('Unsupported snapshot accepted')

if __name__ == '__main__':
    main()
