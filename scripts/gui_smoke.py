#!/usr/bin/env python3
"""Exercise actual Wyndlet rendering/input in an explicitly disposable X11 display.

Run only with xvfb-run (or an explicitly isolated X11 test display). This is
software-rendered graphical acceptance, not physical-GPU or Xpra evidence.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import shutil
import signal
import subprocess
import time
from pathlib import Path

from PIL import Image, ImageChops

PREFIX = 'WYNDLET_TRACE '


def state_of(trace, app):
    return trace['windows'][app]


def groups_match(trace, members):
    """Require exact membership for every slot, including closed surfaces."""
    members = list(members)
    count = len(trace['windows'])
    if len(set(members)) != len(members) or any(i < 0 or i >= count for i in members):
        return False
    return trace['groups'] == [members if i in members else [] for i in range(count)]


def reopened_scene_ready(trace, epoch):
    """A new connection may already have advanced past its first scene."""
    pid, current_epoch, revision, nodes, busy, failed = trace['spatialApp']
    return (trace['settled'] and state_of(trace, 1)['mode'] == 'Normal' and
            pid is not None and current_epoch > epoch and revision >= 1 and
            nodes > 0 and not busy and not failed)


def check_camera_switch(before, after, expected):
    """A real projection change must preserve logical windows and zoom."""
    if after['cameraMode'] != expected or after['cameraTarget'] != expected or after['cameraTransition']:
        raise RuntimeError(f'Camera failed to settle in native {expected} mode')
    if before['windows'] != after['windows'] or before['focused'] != after['focused']:
        raise RuntimeError('Camera switch unexpectedly changed window state or focus')
    if before['cameraZoom'] != after['cameraZoom']:
        raise RuntimeError('Camera switch unexpectedly changed shared zoom')
    if before['keyShadows'] != after['keyShadows']:
        raise RuntimeError('Camera switch unexpectedly disabled or enabled shadows')


def projected_shell_bounds(pose):
    """Independent desk-plane rectangle projection for the spatial smoke."""
    x, y, yaw, pitch, width, height = pose
    corners = [(x + math.cos(yaw) * u + math.sin(yaw) * math.sin(pitch) * v,
                y + math.cos(pitch) * v)
               for u in (-2.24, -2.24 + 4.48 * width)
               for v in (1.46 - 2.92 * height, 1.46)]
    return (min(p[0] for p in corners), max(p[0] for p in corners),
            min(p[1] for p in corners), max(p[1] for p in corners))


def check_dock_slot(trace, app, slot):
    window = state_of(trace, app)
    if window['dockSlot'] != slot or window['mode'] != 'Normal':
        raise RuntimeError(f'Window {app} did not dock in {slot}')
    pose = window['pose']
    left, right, bottom, top = projected_shell_bounds(pose)
    if pose[2:4] != [0.0, 0.0] or not (-4.901 <= left < right <= 4.901 and -3.001 <= bottom < top <= 3.201):
        raise RuntimeError('Docked shell outside the desk region or still rotated')
    if not {'Left': right < 0, 'Right': left > 0, 'Top': bottom > .1, 'Bottom': top < .1}[slot]:
        raise RuntimeError(f'Docked shell is not inside the {slot} half')


def check_group_translation(before, after, members):
    """Assert rigid movement, unchanged shape/rotation, and no unrelated moves."""
    members = set(members)
    offsets = []
    for app in range(len(before['windows'])):
        a, b = state_of(before, app), state_of(after, app)
        if app not in members:
            if a != b:
                raise RuntimeError('Group movement changed an unrelated window')
            continue
        if a['pose'][2:] != b['pose'][2:] or b['mode'] != 'Normal':
            raise RuntimeError('Group movement changed shape, rotation or mode')
        offsets.append([b['pose'][j] - a['pose'][j] for j in range(2)])
    if not offsets or max(map(abs, offsets[0])) < .05:
        raise RuntimeError('Group did not move')
    if any(abs(d[j] - offsets[0][j]) > .0001 for d in offsets for j in range(2)):
        raise RuntimeError('Group movement was not rigid')


def check_tiling(trace, members):
    bounds = []
    for app in members:
        pose = state_of(trace, app)['pose']
        left, right, bottom, top = projected_shell_bounds(pose)
        if pose[2:4] != [0., 0.] or not (-4.901 <= left < right <= 4.901 and
                                           -3.001 <= bottom < top <= 3.201):
            raise RuntimeError('Tiled window is rotated or outside the desk')
        for a, b, c, d in bounds:
            if min(right, b) - max(left, a) > .001 and min(top, d) - max(bottom, c) > .001:
                raise RuntimeError('Tiled windows overlap')
        bounds.append((left, right, bottom, top))



APP_KEYS = ('terminal', 'files', 'monitor', 'notes', 'xeyes', 'minesweeper', 'surface-1', 'surface-2', 'surface-3', 'surface-4')


def layout_signature(trace):
    """Exclude transient hover, selection, capture and screen-space projections."""
    return {
        'focused': trace['focused'],
        'order': trace['order'],
        'groups': trace['groups'],
        'cameraMode': trace['cameraMode'],
        'cameraOrbits': trace['cameraOrbits'],
        'cameraZoom': trace['cameraZoom'],
        'windows': [{k: w[k] for k in ('id', 'mode', 'pose', 'dockSlot')}
                    for w in trace['windows']],
    }


def saved_layout_matches(wire, trace):
    """Compare the durable file to native-input-observed state, allowing trace rounding."""
    def near(a, b):
        return len(a) == len(b) and all(abs(x - y) <= .00002 for x, y in zip(a, b))
    count = len(trace['windows'])
    profile = {4: 'wyndlet.layout/1', 6: 'wyndlet.layout/2', 10: 'wyndlet.layout/4'}.get(count)
    if profile is None or wire.get('profile') != profile:
        return False
    if wire['focused'] != (APP_KEYS[trace['focused']] if trace['focused'] >= 0 else None):
        return False
    if wire['back_to_front'] != [APP_KEYS[i] for i in trace['order']]:
        return False
    groups = [sorted(APP_KEYS[i] for i in g) for g in trace['groups'] if g]
    if {tuple(sorted(g)) for g in wire['groups']} != {tuple(g) for g in groups}:
        return False
    if len(wire['windows']) != count:
        return False
    for saved, actual in zip(wire['windows'], trace['windows']):
        if saved['id'] != APP_KEYS[actual['id']] or saved['mode'] != actual['mode'] or not near(saved['pose'], actual['pose']):
            return False
        if (saved['dock']['slot'] if saved['dock'] else None) != actual['dockSlot']:
            return False
    camera = wire['camera']
    return (camera['mode'] == trace['cameraMode'] and
            near(camera['perspective_orbit'], trace['cameraOrbits'][0]) and
            near(camera['orthographic_orbit'], trace['cameraOrbits'][1]) and
            abs(camera['radius'] - trace['cameraZoom']) <= .00002)

def content_region(trace, app):
    """Interior sample of the application, avoiding the title and frame."""
    x, y = trace['points'][f'{app}:Surface']
    close_x, _ = trace['points'][f'{app}:Close']
    _, title_y = trace['points'][f'{app}:Title']
    half_w = max(12, round(abs(close_x - x) * .85))
    half_h = max(12, round(abs(title_y - y) * .70))
    return x - half_w, y - half_h, x + half_w, y + half_h


def content_present(image, region):
    left, top, right, bottom = region
    if not (0 <= left < right <= image.width and 0 <= top < bottom <= image.height):
        return False
    colours = image.crop(region).resize((40, 30)).getcolors(1200)
    return len(colours or []) >= 12


def changed_pixels(a: Image.Image, b: Image.Image) -> float:
    if a.size != b.size:
        raise RuntimeError('Screenshot size unexpectedly changed')
    delta = ImageChops.difference(a.convert('RGB'), b.convert('RGB'))
    # A real visible change must affect more than a few pixels of noise.
    mask = delta.convert('L').point(lambda p: 255 if p > 12 else 0)
    return mask.histogram()[255] / (a.width * a.height)


def stable_frame_count(previous, current, count):
    """Count consecutive visually stable frames, not merely settled model poses."""
    if previous is None or previous.size != current.size or changed_pixels(previous, current) > .0001:
        return 1
    return count + 1


def check_unlit_content(before, after, regions):
    """Use the centre of each app so chrome/edge AA cannot satisfy the test."""
    for left, top, right, bottom in regions:
        if not (0 <= left < right <= before.width and 0 <= top < bottom <= before.height):
            raise RuntimeError('Unlit content region outside the captured window')
        margin_x = (right - left) // 4
        margin_y = (bottom - top) // 4
        region = (left + margin_x, top + margin_y, right - margin_x, bottom - margin_y)
        if changed_pixels(before.crop(region), after.crop(region)) > .02:
            raise RuntimeError('Shadow toggle changed the unlit application interior')


def binary_sha256(path):
    digest = hashlib.sha256()
    with path.open('rb') as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b''):
            digest.update(chunk)
    return digest.hexdigest()


class DesktopSmoke:
    def __init__(self, binary: Path, out: Path, theme: Path | None = None, record=False, layout: Path | None = None, native: bool = False, directory: Path | None = None, timeline: tuple[str, Path] | None = None):
        self.out = out
        self.binary = binary
        self.theme = theme
        self.layout = layout
        self.closed = False
        self.restored_results = []
        self.restored_recording = None
        self.log = out / 'viewer.log'
        self.log_file = self.log.open('xb')
        command = [str(binary), '--acceptance-trace']
        if timeline is not None:
            command += [f'--{timeline[0]}-timeline', str(timeline[1])]
        elif directory is not None:
            command += ['--directory', str(directory)]
        elif not native:
            command.append('--static-demo')
        if theme is not None:
            command += ['--theme', str(theme)]
        if layout is not None:
            command += ['--layout', str(layout)]
        else:
            command += ['--no-layout']
        self.proc = subprocess.Popen(command,
                                     stdout=self.log_file, stderr=subprocess.STDOUT,
                                     env=dict(os.environ, WGPU_BACKEND='vulkan',
                                              LIBGL_ALWAYS_SOFTWARE='1',
                                              WINIT_X11_SCALE_FACTOR='1'))
        self.window = None
        self.last = None
        self.offset = 0
        self.results = []
        self.motion_seen = set()
        self.camera_motion_seen = set()
        self.pointer_bursts = []
        self.record = record
        self.recorder = None
        self.record_log = None
        self.recording = {"requested": record, "available": False}

    def start_recording(self):
        if not self.record:
            return
        output = self.out / 'demonstration.mp4'
        ffmpeg = shutil.which('ffmpeg')
        if not ffmpeg:
            self.recording['reason'] = 'ffmpeg unavailable'
            return
        # This process is only started from the isolated-display smoke harness.
        # Capture the actual Wyndlet window, never the host user's desktop.
        self.record_log = (self.out / 'recording.log').open('xb')
        try:
            self.recorder = subprocess.Popen([
                ffmpeg, '-hide_banner', '-loglevel', 'warning', '-n',
                '-f', 'x11grab', '-framerate', '12', '-window_id', self.window,
                '-i', os.environ['DISPLAY'], '-an', '-vf', 'scale=960:-2',
                '-c:v', 'libx264', '-threads', '2', '-preset', 'ultrafast',
                '-crf', '24', '-pix_fmt', 'yuv420p', '-t', '180', str(output),
            ], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=self.record_log)
        except OSError as error:
            self.recording['reason'] = str(error)

    def finish_recording(self):
        try:
            if self.recorder is None:
                return
            if self.recorder.poll() is None:
                try:
                    self.recorder.communicate(input=b'q\n', timeout=12)
                except subprocess.TimeoutExpired:
                    self.recorder.kill()
                    self.recorder.communicate(timeout=5)
            output = self.out / 'demonstration.mp4'
            if self.recorder.returncode == 0 and output.is_file() and output.stat().st_size > 1024:
                self.recording.update(available=True, file=output.name)
            else:
                self.recording['reason'] = 'Recording incomplete; see recording.log'
                output.unlink(missing_ok=True)
        finally:
            if self.record_log is not None:
                self.record_log.close()

    def close(self):
        if self.closed:
            return
        self.closed = True
        self.finish_recording()
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=10)
        self.log_file.close()

    def state(self):
        if self.proc.poll() is not None:
            raise RuntimeError(f'Viewer exited early: {self.proc.returncode}; see viewer.log')
        with self.log.open('rb') as stream:
            stream.seek(self.offset)
            while line := stream.readline():
                if not line.endswith(b'\n'):
                    break
                self.offset = stream.tell()
                if line.startswith(PREFIX.encode()):
                    self.last = json.loads(line[len(PREFIX):])
                    if self.last.get('cameraTransition'):
                        self.camera_motion_seen.add(self.last['cameraTarget'])
                    for state in self.last.get('windows', []):
                        if state.get('animating'):
                            self.motion_seen.add((state['id'], state['mode']))
        return self.last

    def wait(self, label, predicate, timeout=45, poll_interval=.1):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            trace = self.state()
            if trace and predicate(trace):
                return trace
            time.sleep(poll_interval)
        raise RuntimeError(f'Timed out: {label}; last trace={self.last}')

    def command(self, *args):
        return subprocess.check_output(['xdotool', *map(str, args)], text=True, timeout=15).strip()

    def find_window(self):
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            self.state()
            found = subprocess.run(['xdotool', 'search', '--all', '--onlyvisible', '--pid', str(self.proc.pid),
                                    '--name', '^Wyndlet'], capture_output=True, text=True, timeout=5)
            ids = found.stdout.split()
            if found.returncode == 0 and len(ids) == 1:
                self.window = ids[0]
                self.command('windowfocus', '--sync', self.window)
                return
            time.sleep(.2)
        raise RuntimeError('No unique Wyndlet X11 window appeared')

    def position(self, app, part):
        self.wait('settled presentation', lambda t: t['settled'])
        trace = self.wait(f'{app}:{part} projection', lambda t: f'{app}:{part}' in t['points'])
        return trace['points'][f'{app}:{part}']

    def move(self, point):
        self.command('mousemove', '--window', self.window, *point)
        time.sleep(.2)

    def click(self, app, part):
        self.move(self.position(app, part))
        self.command('mousedown', '1')
        try:
            self.wait('button depression', lambda t: t['pressed'] == f'{app}:{part}'
                      and t['depression'] >= .8)
        finally:
            self.command('mouseup', '1')
        self.wait('button released', lambda t: t['pressed'] is None)

    def cancel_close(self):
        self.move(self.position(0, 'Close'))
        self.command('mousedown', '1')
        try:
            trace = self.wait('close depressed but not activated',
                              lambda t: t['pressed'] == '0:Close' and t['depression'] >= .8)
            if state_of(trace, 0)['mode'] != 'Normal':
                raise RuntimeError('Close fired on press rather than release')
            self.move((5, 5))
            self.wait('pointer left close control', lambda t: t['hovered'] != '0:Close')
        finally:
            self.command('mouseup', '1')
        trace = self.wait('cancelled close released', lambda t: t['pressed'] is None)
        if state_of(trace, 0)['mode'] != 'Normal':
            raise RuntimeError('Release outside close control unexpectedly closed window')

    def assert_motion(self, app, mode):
        self.wait('settled after transition', lambda t: t['settled'])
        if (app, mode) not in self.motion_seen:
            raise RuntimeError(f'No animation observed for {app}:{mode}')
        self.motion_seen.discard((app, mode))

    def key(self, key):
        self.command('keydown', key)
        time.sleep(.2)
        self.command('keyup', key)

    def drag(self, app, part, button, dx, dy, predicate):
        x, y = self.position(app, part)
        self.move((x, y))
        self.command('mousedown', button)
        try:
            self.wait(f'{part} grab', lambda t: t['grabbed'] == app)
            self.move((x + dx, y + dy))
            trace = self.wait(f'{part} changed pose', predicate)
        finally:
            self.command('mouseup', button)
        self.wait('release grab', lambda t: t['grabbed'] == -1)
        return trace

    def burst_drag(self, app, part, button, dx, dy):
        """No wait for a grab or intermediate frame between down/move/up.

        Record command-to-model observation time for diagnosis, not a hardware
        input-to-photon benchmark. X11 delivery and polling add their own delay.
        """
        x, y = self.position(app, part)
        self.move((x, y))
        before = state_of(self.state(), app)['pose']
        index = 0 if button == 1 else 2
        started = time.monotonic()
        # One native command burst, not a series of frame-synchronised actions.
        self.command('mousedown', button, 'mousemove', '--window', self.window,
                     x + dx, y + dy, 'mouseup', button)
        trace = self.wait(f'rapid {part} drag retained final movement',
                          lambda t: t['grabbed'] == -1 and t['pressed'] is None and
                          abs(state_of(t, app)['pose'][index] - before[index]) > .08,
                          poll_interval=.01)
        self.pointer_bursts.append({
            'part': part, 'button': button, 'app': app,
            'requestedDeltaPixels': [dx, dy],
            'before': before, 'after': state_of(trace, app)['pose'],
            'commandToModelObservationMs': round((time.monotonic() - started) * 1000, 1),
            'inputToPhotonMeasured': False,
        })
        return trace

    def screenshot(self, name, previous=None, *, regions=(), compare_region=None, min_change=.005,
                   stable_frames=1):
        self.wait('settled before screenshot', lambda t: t['settled'])
        output = self.out / f'{name}.png'
        deadline = time.monotonic() + 20
        last_frame, stable_count = None, 0
        while time.monotonic() < deadline:
            self.state()
            time.sleep(.25)
            subprocess.run(['import', '-window', self.window, str(output)], check=True, timeout=15)
            with Image.open(output) as captured:
                im = captured.convert('RGB')
            if im.width < 800 or im.height < 500:
                last_frame, stable_count = None, 0
                continue
            # Do not accept a blank or virtually uniform startup surface.
            colours = im.resize((120, 75)).getcolors(9000)
            if len(colours or []) < 64 or not all(content_present(im, region) for region in regions):
                last_frame, stable_count = None, 0
                continue
            if stable_frames > 1:
                stable_count = stable_frame_count(last_frame, im, stable_count)
                last_frame = im
                if stable_count < stable_frames:
                    continue
            change = None
            if previous is not None:
                before, after = (previous, im) if compare_region is None else (previous.crop(compare_region), im.crop(compare_region))
                change = changed_pixels(before, after)
            if change is None or change > min_change:
                self.results.append({'capture': output.name, 'width': im.width, 'height': im.height,
                                     'changedFraction': change, 'comparisonRegion': compare_region})
                return im
        raise RuntimeError(f'No convincing rendered screenshot for {name}')

    def reset(self):
        self.key('r')
        return self.wait('reset', lambda t: t['settled'] and t['focused'] == 3 and t['grabbed'] == -1 and
                         all(w['mode'] == 'Normal' and w['presented'] for w in t['windows'][:4]) and
                         all(w['mode'] == 'Closed' for w in t['windows'][4:]))

    def initial_desktop(self):
        self.find_window()
        initial = self.wait('all four windows and dock', lambda t: t['windowFocused'] and
                            all(w['presented'] for w in t['windows'][:4]) and
                            all(w['mode'] == 'Closed' for w in t['windows'][4:]) and
                            all(f'{i}:{p}' in t['points'] for i in range(4) for p in
                                ('Title', 'Surface', 'Minimise', 'Maximise', 'Close', 'Resize', 'Dock')))
        self.start_recording()
        return initial, [content_region(initial, i) for i in range(4)]

    def run(self):
        initial, regions = self.initial_desktop()
        initial_screen = self.screenshot('01-initial', regions=regions)
        # This catches the regression hidden by drag(), which waits for an
        # already established grab before moving the cursor. Use the initially
        # focused window to avoid a depth-order change confusing pixel evidence.
        self.burst_drag(3, 'Title', 1, -46, 18)
        burst_screen = self.screenshot('01b-rapid-drag', initial_screen)
        self.burst_drag(3, 'Surface', 3, 44, 20)
        self.screenshot('01c-rapid-rotation', burst_screen)
        initial = self.reset()
        self.cancel_close()
        pose = state_of(initial, 0)['pose']
        moved = self.drag(0, 'Title', 1, 48, -22,
                          lambda t: abs(state_of(t, 0)['pose'][0] - pose[0]) > .1)
        moved_screen = self.screenshot('02-moved', initial_screen)
        before = state_of(moved, 0)['pose']
        self.drag(0, 'Surface', 3, 60, 25,
                  lambda t: abs(state_of(t, 0)['pose'][2] - before[2]) > .1)
        self.screenshot('03-rotated', moved_screen)
        base = self.reset()
        initial_size = state_of(base, 0)['pose'][4:6]
        wider = self.drag(0, 'Resize', 1, 32, 0,
                          lambda t: state_of(t, 0)['pose'][4] > initial_size[0] + .035)
        wider_size = state_of(wider, 0)['pose'][4:6]
        if abs(wider_size[1] - initial_size[1]) > .035:
            raise RuntimeError('Horizontal drag unexpectedly changed height')
        self.screenshot('04-resized-wide', initial_screen)
        base = self.reset()
        taller = self.drag(0, 'Resize', 1, 0, 28,
                           lambda t: state_of(t, 0)['pose'][5] > initial_size[1] + .035)
        taller_size = state_of(taller, 0)['pose'][4:6]
        if abs(taller_size[0] - initial_size[0]) > .035:
            raise RuntimeError('Vertical drag unexpectedly changed width')
        self.screenshot('04b-resized-tall', initial_screen)
        self.reset()
        self.command('keydown', 'Shift_L')
        try:
            locked = self.drag(0, 'Resize', 1, 24, 0,
                               lambda t: state_of(t, 0)['pose'][4] > initial_size[0] + .035)
        finally:
            self.command('keyup', 'Shift_L')
        locked_size = state_of(locked, 0)['pose'][4:6]
        if abs(locked_size[0] / locked_size[1] - initial_size[0] / initial_size[1]) > .0002:
            raise RuntimeError('Shift resize did not preserve shell aspect ratio')
        self.screenshot('04c-resized-aspect-locked', initial_screen)
        base = self.reset()
        pose = state_of(base, 0)['pose']
        self.click(0, 'Minimise')
        self.wait('minimise', lambda t: state_of(t, 0)['mode'] == 'Minimised' and not state_of(t, 0)['presented'])
        self.assert_motion(0, 'Minimised')
        self.screenshot('05-minimised', initial_screen, compare_region=regions[0], min_change=.12)
        self.click(0, 'Dock')
        self.wait('restore', lambda t: state_of(t, 0)['mode'] == 'Normal' and state_of(t, 0)['pose'] == pose)
        self.assert_motion(0, 'Normal')
        self.click(0, 'Maximise')
        self.wait('maximise', lambda t: state_of(t, 0)['mode'] == 'Maximised' and
                  all(not state_of(t, i)['presented'] for i in (1, 2, 3)))
        self.assert_motion(0, 'Maximised')
        self.screenshot('06-maximised', initial_screen)
        self.click(0, 'Maximise')
        self.wait('restore normal pose', lambda t: state_of(t, 0)['mode'] == 'Normal' and state_of(t, 0)['pose'] == pose)
        self.assert_motion(0, 'Normal')
        self.click(0, 'Close')
        self.wait('close', lambda t: state_of(t, 0)['mode'] == 'Closed' and not state_of(t, 0)['presented'])
        self.assert_motion(0, 'Closed')
        self.click(0, 'Dock')
        self.wait('reopen', lambda t: state_of(t, 0)['mode'] == 'Normal' and state_of(t, 0)['pose'] == pose)
        self.assert_motion(0, 'Normal')
        for i in range(4):
            self.key(str(i + 1))
            self.wait(f'focus {i}', lambda t: t['focused'] == i)
            self.key('Delete')
            self.wait(f'close {i}', lambda t: state_of(t, i)['mode'] == 'Closed')
        self.wait('dock-only scene', lambda t: t['focused'] == -1 and not any(w['presented'] for w in t['windows']))
        self.screenshot('07-dock-only', initial_screen, min_change=.10)
        self.click(2, 'Dock')
        self.wait('dock restores a closed app', lambda t: t['focused'] == 2 and state_of(t, 2)['presented'])
        self.reset()
        self.screenshot('08-reset', regions=regions)


    def switch_camera(self, mode):
        before = self.wait('camera and windows settled', lambda t: t['settled'])
        self.camera_motion_seen.discard(mode)
        self.key('F7')
        after = self.wait(f'native {mode} projection settled',
                          lambda t: t['settled'] and t['cameraMode'] == mode)
        check_camera_switch(before, after, mode)
        if mode not in self.camera_motion_seen:
            raise RuntimeError(f'No intermediate camera transition to {mode} observed')
        return after

    def camera_preview(self):
        initial, regions = self.initial_desktop()
        self.move((5, 5))
        initial = self.wait('initial perspective projection', lambda t: t['settled'] and
                            t['cameraMode'] == 'Perspective' and t['hovered'] is None)
        # Camera settlement is a model observation, not a GPU presentation
        # fence. As in lighting_preview, require stable rendered evidence.
        perspective = self.screenshot('01-perspective', regions=regions, stable_frames=5)
        ortho = self.switch_camera('Orthographic')
        ortho_regions = [content_region(ortho, i) for i in range(4)]
        parallel = self.screenshot('02-orthographic', perspective, regions=ortho_regions,
                                   stable_frames=5)
        if ortho['keyShadows']:
            self.key('F8')
            without = self.wait('orthographic shadows disabled', lambda t:
                                t['settled'] and not t['keyShadows'])
            if ortho['windows'] != without['windows'] or ortho['points'] != without['points']:
                raise RuntimeError('Orthographic shadow toggle changed window presentation')
            no_shadows = self.screenshot('02b-orthographic-shadows-off', parallel,
                                         regions=ortho_regions, min_change=.001, stable_frames=5)
            check_unlit_content(parallel, no_shadows, ortho_regions)
            self.key('F8')
            restored_trace = self.wait('orthographic shadows restored', lambda t:
                                       t['settled'] and t['keyShadows'])
            if ortho['windows'] != restored_trace['windows'] or ortho['points'] != restored_trace['points']:
                raise RuntimeError('Orthographic shadow restoration changed window presentation')
            restored = self.screenshot('02c-orthographic-shadows-restored', no_shadows,
                                       regions=ortho_regions, min_change=.001, stable_frames=5)
            check_unlit_content(parallel, restored, ortho_regions)
            check_unlit_content(no_shadows, restored, ortho_regions)
            parallel = restored

        # Real native press/move/release through the orthographic ray. The
        # camera must remain fixed while a grab owns the pointer, even if F7
        # or an orbit key is pressed. Verify the grab still moves immediately.
        x, y = self.position(3, 'Title')
        before = state_of(ortho, 3)['pose']
        self.move((x, y))
        self.command('mousedown', 1)
        try:
            held = self.wait('orthographic title grabbed', lambda t: t['grabbed'] == 3)
            self.key('F7')
            self.key('Right')
            self.move((x - 44, y + 16))
            moved = self.wait('orthographic drag changed pose',
                              lambda t: t['grabbed'] == 3 and
                              abs(state_of(t, 3)['pose'][0] - before[0]) > .08)
            for key in ('cameraMode', 'cameraTarget', 'cameraOrbit', 'cameraZoom', 'cameraFlatten'):
                if moved[key] != held[key]:
                    raise RuntimeError(f'Camera changed during a pointer grab: {key}')
        finally:
            self.command('mouseup', 1)
        self.wait('orthographic grab released', lambda t: t['grabbed'] == -1)
        moved_screen = self.screenshot('03-orthographic-dragged', parallel)
        self.burst_drag(3, 'Surface', 3, 38, 16)
        rotated = self.screenshot('04-orthographic-rotated', moved_screen)
        width = state_of(self.state(), 3)['pose'][4]
        self.drag(3, 'Resize', 1, 32, 8,
                  lambda t: state_of(t, 3)['pose'][4] > width + .025)
        self.screenshot('05-orthographic-resized', rotated)
        self.move((5, 5))
        # Hold until the real camera trace changes; do not assume the software
        # renderer has a particular frame rate or samples a short key press.
        previous = self.state()
        self.command('keydown', 'Right')
        try:
            self.wait('parallel orbit', lambda t: t['cameraOrbit'][0] > previous['cameraOrbit'][0] + .025)
        finally:
            self.command('keyup', 'Right')
        self.command('keydown', 'minus')
        try:
            self.wait('parallel zoom', lambda t: t['cameraZoom'] > previous['cameraZoom'] + .1)
        finally:
            self.command('keyup', 'minus')
        # Get a post-release snapshot before checking mode-specific orbit and
        # shared zoom restoration on the next switch.
        time.sleep(.3)
        saved = self.wait('parallel orbit/zoom settled', lambda t: t['settled'])
        orbit_screen = self.screenshot('06-orthographic-orbit-zoom')
        back = self.switch_camera('Perspective')
        if back['cameraOrbit'] != initial['cameraOrbit']:
            raise RuntimeError('Perspective orbit was not restored')
        back_screen = self.screenshot('07-perspective-restored', orbit_screen)
        returned = self.switch_camera('Orthographic')
        if returned['cameraOrbit'] != saved['cameraOrbit']:
            raise RuntimeError('Orthographic orbit was not restored')
        self.screenshot('08-orthographic-restored', back_screen)
        self.key('r')
        self.wait('reset restores perspective and default windows',
                  lambda t: t['settled'] and t['cameraMode'] == 'Perspective' and
                  t['cameraOrbit'] == initial['cameraOrbit'] and t['cameraZoom'] == initial['cameraZoom'] and
                  t['windows'] == initial['windows'] and t['focused'] == initial['focused'])
        self.screenshot('09-camera-reset', regions=regions)

    def spatial_preview(self):
        self.initial_desktop()
        ortho = self.switch_camera('Orthographic')
        initial = self.screenshot('01-spatial-baseline')
        app = 3  # Initially focused Notes, near the right desk edge.
        x, y = self.position(app, 'Title')
        self.move((x, y))
        self.command('keydown', 'Shift_L')
        self.command('mousedown', 1)
        try:
            self.wait('alignment grab', lambda t: t['grabbed'] == app)
            self.move((x + 12, y))
            snapped = self.wait('right desk guide', lambda t: t['grabbed'] == app and
                                t['snapGuides'][0] is not None and
                                abs(t['snapGuides'][0][0] - 4.9) < .001)
            if abs(projected_shell_bounds(state_of(snapped, app)['pose'])[1] - 4.9) > .002:
                raise RuntimeError('Guide reported a snap without aligning the shell')
            guide_screen = self.screenshot('02-snap-guide-active', initial, min_change=.00015)
            self.command('keyup', 'Shift_L')
            raw = self.wait('free drag while still held', lambda t: t['grabbed'] == app and
                            t['snapGuides'] == [None, None] and
                            abs(state_of(t, app)['pose'][0] - state_of(snapped, app)['pose'][0]) > .005)
            self.screenshot('03-snap-modifier-released', guide_screen, min_change=.0001)
            self.command('keydown', 'Shift_L')
            self.wait('re-engaged guide', lambda t: t['grabbed'] == app and t['snapGuides'][0] is not None)
        finally:
            try:
                self.command('mouseup', 1)
                self.wait('release commits snap and clears guides', lambda t: t['grabbed'] == -1 and
                          t['snapGuides'] == [None, None])
            finally:
                self.command('keyup', 'Shift_L')
        floating = self.state()
        saved = state_of(floating, app)['pose']
        if abs(projected_shell_bounds(saved)[1] - 4.9) > .002:
            raise RuntimeError('Releasing mouse discarded the snapped placement')
        released = self.screenshot('04-snap-committed', guide_screen, min_change=.0001)

        def dock_key(key):
            self.command('keydown', 'Control_L')
            try:
                self.key(key)
            finally:
                self.command('keyup', 'Control_L')

        for key, slot in [('Left', 'Left'), ('Right', 'Right'), ('Up', 'Top'), ('Down', 'Bottom')]:
            dock_key(key)
            docked = self.wait(f'{slot} dock', lambda t: state_of(t, app)['dockSlot'] == slot)
            check_dock_slot(docked, app, slot)
            if docked['cameraOrbit'] != ortho['cameraOrbit'] or docked['cameraMode'] != 'Orthographic':
                raise RuntimeError('Dock shortcut moved the camera')
            if any(state_of(docked, i) != state_of(floating, i) for i in range(4) if i != app):
                raise RuntimeError('Docking one window changed a different window')
            released = self.screenshot(f'05-dock-{slot.lower()}', released)
        dock_key('Home')
        restored = self.wait('original undocked pose restored', lambda t: state_of(t, app)['dockSlot'] is None and
                             state_of(t, app)['pose'] == saved)
        restored_screen = self.screenshot('06-undocked', released)
        # Same-slot toggle, minimisation and restoration preserve the saved
        # floating pose. All operations go through the real X11 input path.
        dock_key('Left')
        self.wait('dock left again', lambda t: state_of(t, app)['dockSlot'] == 'Left')
        self.key('m')
        self.wait('minimised docked window', lambda t: t['settled'] and state_of(t, app)['mode'] == 'Minimised')
        self.key('4')
        self.wait('restored docked window', lambda t: t['settled'] and state_of(t, app)['mode'] == 'Normal' and
                  state_of(t, app)['dockSlot'] == 'Left')
        self.screenshot('07-dock-restored', restored_screen)
        dock_key('Left')
        self.wait('same slot toggles back to original pose', lambda t: state_of(t, app)['dockSlot'] is None and
                  state_of(t, app)['pose'] == saved)
        self.screenshot('08-floating-restored')

    def group_preview(self):
        self.initial_desktop()
        self.switch_camera('Orthographic')
        baseline = self.screenshot('01-group-baseline')

        def shortcut(key, shift=False):
            self.command('keydown', 'Control_L')
            if shift:
                self.command('keydown', 'Shift_L')
            try:
                self.key(key)
            finally:
                if shift:
                    self.command('keyup', 'Shift_L')
                self.command('keyup', 'Control_L')

        # Native Ctrl-click selection; no direct model injection.
        for app, expected in [(0, [0]), (1, [0, 1])]:
            self.move(self.position(app, 'Title'))
            self.command('keydown', 'Control_L')
            try:
                self.command('mousedown', 1)
                try:
                    self.wait('selection changed on press', lambda t: t['selection'] == expected and
                              t['grabbed'] == -1 and t['pressed'] is None)
                finally:
                    self.command('mouseup', 1)
            finally:
                self.command('keyup', 'Control_L')
        selected = self.screenshot('02-multi-selection', baseline, min_change=.0001)
        shortcut('g')
        self.wait('linked group', lambda t: groups_match(t, [0, 1]))
        linked = self.screenshot('03-group-badges', selected, min_change=.00003)
        self.key('Escape')
        self.wait('selection cleared, group retained', lambda t: t['selection'] == [] and
                  groups_match(t, [0, 1]))
        before = self.state()
        self.burst_drag(0, 'Title', 1, 32, 15)
        moved = self.wait('group recall and move complete', lambda t: t['selection'] == [0, 1] and
                          t['grabbed'] == -1 and abs(state_of(t, 1)['pose'][0] - state_of(before, 1)['pose'][0]) > .05)
        check_group_translation(before, moved, [0, 1])
        moved_screen = self.screenshot('04-rigid-group-drag', linked)
        shortcut('g', shift=True)
        self.wait('group dissolved', lambda t: groups_match(t, []))
        self.screenshot('05-ungrouped', moved_screen, min_change=.00003)
        before = self.state()
        shortcut('t')
        tiled_pair = self.wait('tile selected pair', lambda t: t['selection'] == [0, 1] and
                               state_of(t, 0)['pose'][2:4] == [0., 0.] and
                               state_of(t, 1)['pose'][2:4] == [0., 0.])
        check_tiling(tiled_pair, [0, 1])
        if any(state_of(before, i) != state_of(tiled_pair, i) for i in [2, 3]):
            raise RuntimeError('Tiling changed unselected windows')
        self.screenshot('06-tiled-pair')
        shortcut('a')
        self.wait('all normal windows selected', lambda t: t['selection'] == [0, 1, 2, 3])
        shortcut('t')
        tiled = self.wait('tile four', lambda t: all(w['pose'][2:4] == [0., 0.] for w in t['windows'][:4]) and
                          all(w['pose'][4] < 1.1 for w in t['windows'][:4]))
        check_tiling(tiled, range(4))
        tile_screen = self.screenshot('07-tiled-all')
        shortcut('t', shift=True)
        cascade = self.wait('cascade four', lambda t: all(w['pose'][4:6] == [1., 1.] for w in t['windows'][:4]))
        if len({tuple(w['pose'][:2]) for w in cascade['windows'][:4]}) != 4:
            raise RuntimeError('Cascade did not offset every window')
        self.screenshot('08-cascaded-all', tile_screen)
        self.reset()
        self.wait('reset cleared group and selection', lambda t: groups_match(t, []) and
                  t['selection'] == [])
        self.screenshot('09-group-reset')

    def layout_preview(self):
        if self.layout is None:
            raise RuntimeError('Layout preview requires its own private file')
        self.initial_desktop()
        baseline = self.screenshot('01-before-layout-changes')

        def shortcut(key):
            self.command('keydown', 'Control_L')
            try:
                self.key(key)
            finally:
                self.command('keyup', 'Control_L')

        # First create a non-default floating pose with actual pointer input.
        self.burst_drag(3, 'Title', 1, -28, 18)
        floating = state_of(self.state(), 3)['pose']
        shortcut('a')
        self.wait('all windows selected', lambda t: t['selection'] == [0, 1, 2, 3])
        shortcut('g')
        self.wait('group linked', lambda t: groups_match(t, [0, 1, 2, 3]))
        self.key('Escape')
        shortcut('Left')
        self.wait('Notes docked left', lambda t: state_of(t, 3)['dockSlot'] == 'Left')
        self.key('m')
        self.wait('Notes minimised', lambda t: t['settled'] and state_of(t, 3)['mode'] == 'Minimised')
        self.key('3')
        self.key('Delete')
        self.wait('Monitor closed', lambda t: t['settled'] and state_of(t, 2)['mode'] == 'Closed')
        self.key('2')
        self.wait('Files focused', lambda t: t['focused'] == 1)
        self.switch_camera('Orthographic')
        self.command('keydown', 'Right')
        try:
            self.wait('non-default saved orthographic orbit', lambda t: abs(t['cameraOrbits'][1][0]) > .01)
        finally:
            self.command('keyup', 'Right')
        self.command('keydown', 'equal')
        try:
            self.wait('non-default saved zoom', lambda t: abs(t['cameraZoom'] - 12.8) > .05)
        finally:
            self.command('keyup', 'equal')
        self.move((5, 5))
        expected = self.wait('layout settled', lambda t: t['settled'] and t['cameraMode'] == 'Orthographic' and
                             abs(t['cameraOrbits'][1][0]) > .001 and abs(t['cameraZoom'] - 12.8) > .001)
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            latest = self.state()
            try:
                wire = json.loads(self.layout.read_text(encoding='utf-8'))
                if latest and latest['settled'] and saved_layout_matches(wire, latest):
                    expected = latest
                    break
            except (FileNotFoundError, json.JSONDecodeError, KeyError, TypeError, ValueError):
                pass
            time.sleep(.1)
        else:
            raise RuntimeError('Settled layout not saved to disk')
        if any(abs(a - b) > .00002 for a, b in zip(wire['windows'][3]['dock']['floating_pose'], floating)):
            raise RuntimeError('Dock restoration pose was not saved')
        before = self.screenshot('02-layout-before-restart', baseline, regions=[content_region(expected, 1)])
        shutil.copyfile(self.layout, self.out / 'layout-before-restart.json')
        # Terminate the first isolated process *after* observing an autosave;
        # clean-shutdown flush is a separate Rust unit test. No user state used.
        self.close()
        restored_dir = self.out / 'restored'
        restored_dir.mkdir()
        restored = DesktopSmoke(self.binary, restored_dir, self.theme, self.record, self.layout)
        try:
            restored.find_window()
            actual = restored.wait('layout restored on new process', lambda t: t['settled'] and t['windowFocused'] and
                                   layout_signature(t) == layout_signature(expected))
            if actual['selection'] or actual['grabbed'] != -1 or actual['pressed'] is not None:
                raise RuntimeError('Transient input state survived restart')
            restored.start_recording()
            restored.move((5, 5))
            after = restored.screenshot('03-layout-after-restart', regions=[content_region(actual, 1)])
            if changed_pixels(before, after) > .04:
                raise RuntimeError('Restart changed visible layout unexpectedly')
            restored.key('4')
            restored.wait('minimised Notes restored', lambda t: t['settled'] and state_of(t, 3)['dockSlot'] == 'Left' and
                          state_of(t, 3)['mode'] == 'Normal')
            restored.command('keydown', 'Control_L')
            try:
                restored.key('Home')
            finally:
                restored.command('keyup', 'Control_L')
            restored.wait('saved floating pose restored', lambda t: state_of(t, 3)['dockSlot'] is None and
                          state_of(t, 3)['pose'] == floating)
            restored.screenshot('04-restored-floating-window')
        finally:
            restored.close()
            self.restored_results = [dict(capture, capture='restored/' + capture['capture']) for capture in restored.results]
            self.restored_recording = restored.recording

    def native_apps_preview(self):
        self.find_window()
        ready = self.wait('two independent child processes with initial pixels', lambda t:
                          t['settled'] and all(w['presented'] for w in t['windows'][4:6]) and state_of(t, 6)['mode'] == 'Closed' and
                          all(p[0] is not None and p[1] >= 1 and not p[2] for p in t['nativeApps']))
        eyes, mines = (p[0] for p in ready['nativeApps'])
        if len({eyes, mines, self.proc.pid}) != 3:
            raise RuntimeError('Native apps do not have independent PIDs')
        self.start_recording()
        self.move(self.position(4, 'left-eye'))
        self.wait('gaze frame delivered', lambda t: t['nativeApps'][0][1] > ready['nativeApps'][0][1])
        a = self.screenshot('01-native-desktop')
        eye_region = content_region(self.state(), 4)
        before = self.state()['nativeApps'][0][1]
        self.move(self.position(5, 'cell88'))
        self.wait('eyes follow pointer outside their own window', lambda t: t['nativeApps'][0][1] > before)
        b = self.screenshot('02-eyes-follow-other-app', a, compare_region=eye_region, min_change=.003)
        board_region = content_region(self.state(), 5)

        def app_click(part, button):
            before = self.state()['nativeApps'][1][1]
            self.move(self.position(5, part))
            self.command('mousedown', button, 'mouseup', button)
            return self.wait('minesweeper frame after native click', lambda t:
                             t['nativeApps'][1][0] == mines and t['nativeApps'][1][1] > before)

        app_click('cell88', 3)
        c = self.screenshot('03-minesweeper-flag', b, compare_region=board_region, min_change=.0003)
        app_click('cell00', 1)
        d = self.screenshot('04-minesweeper-reveal', c, compare_region=board_region, min_change=.005)
        # A child-originated announcement binds a second shell to the existing PID.
        app_click('help', 1)
        opened = self.wait('Minesweeper announces and paints help', lambda t:
                           t['settled'] and state_of(t, 6)['presented'] and t['nativeAuxiliary'] is not None and
                           t['nativeAuxiliary'][1] == mines and t['nativeAuxiliary'][2] > 0)
        aux_id = opened['nativeAuxiliary'][0]
        metadata = opened['nativeMetadata'][6]
        if (metadata['title'] != 'Mine Help' or metadata['parent'] != 5 or
            metadata['parentSurface'] != 1 or not any(metadata['icon']) or
            metadata['limits'] != [90, 135, 80, 130]):
            raise RuntimeError('Help window metadata was lost')
        self.screenshot('04c-native-auxiliary-open', regions=[content_region(opened, 6)])
        self.burst_drag(6, 'Title', 1, -35, 16)
        self.screenshot('04d-native-auxiliary-moved')
        self.click(6, 'Close')
        self.wait('closing help retires only the surface', lambda t:
                  t['settled'] and state_of(t, 6)['mode'] == 'Closed' and t['nativeAuxiliary'] is None and t['nativeApps'][1][0] == mines)
        app_click('help', 1)
        self.wait('reopening help allocates a fresh ID', lambda t:
                  t['settled'] and state_of(t, 6)['presented'] and t['nativeAuxiliary'] is not None and
                  t['nativeAuxiliary'][0] > aux_id and t['nativeAuxiliary'][1] == mines and t['nativeAuxiliary'][2] > 0)
        self.screenshot('04e-native-auxiliary-reopened')
        self.click(6, 'Close')
        self.wait('help close acknowledged', lambda t: t['settled'] and t['nativeAuxiliary'] is None)
        # Two owners, overlapping connection-local IDs, multiple live surfaces.
        def focus_shell(app):
            self.click(app, 'Dock')
            self.wait('focus requested shell', lambda t: t['settled'] and t['focused'] == app)

        def open_mine_help(count):
            focus_shell(5)
            app_click('help', 1)
            return self.wait('additional mine Help ready', lambda t:
                             t['settled'] and len(t['nativeAuxiliaries']) == count and
                             all(row[4] > 0 for row in t['nativeAuxiliaries']))

        def open_eye_about(count):
            focus_shell(4)
            self.move(self.position(4, 'left-eye'))
            self.command('mousedown', 3, 'mouseup', 3)
            return self.wait('additional Xeyes About ready', lambda t:
                             t['settled'] and len(t['nativeAuxiliaries']) == count and
                             all(row[4] > 0 for row in t['nativeAuxiliaries']))

        # Xeyes has never opened a window in this lane; its first ID is 2.
        shared = open_eye_about(1)
        first_eye = shared['nativeAuxiliaries'][0]
        shared = open_mine_help(2)
        shared = open_mine_help(3)
        shared = open_eye_about(4)
        owners = shared['nativeAuxiliaries']
        if sorted(row[1] for row in owners) != [4, 4, 5, 5] or len({row[0] for row in owners}) != 4:
            raise RuntimeError('Generic auxiliary pool failed to assign exclusive shells')
        if any(row[3] != (eyes if row[1] == 4 else mines) for row in owners):
            raise RuntimeError('Auxiliary surface bound to wrong process')
        self.screenshot('04f-native-shared-pool')
        focus_shell(4)
        old_denials = self.state()['nativeDenied'][0]
        self.move(self.position(4, 'left-eye'))
        self.command('mousedown', 3, 'mouseup', 3)
        self.wait('full pool retires excess announcement without killing owner', lambda t:
                  t['nativeDenied'][0] > old_denials and len(t['nativeAuxiliaries']) == 4 and
                  t['nativeApps'][0][0] == eyes and t['nativeApps'][1][0] == mines)
        focus_shell(first_eye[0])
        self.click(first_eye[0], 'Close')
        self.wait('one shell retired while others remain', lambda t:
                  t['settled'] and len(t['nativeAuxiliaries']) == 3)
        reused = open_mine_help(4)
        if not any(row[0] == first_eye[0] and row[1] == 5 for row in reused['nativeAuxiliaries']):
            raise RuntimeError('Released shell was not reusable by another owner')
        self.screenshot('04g-native-cross-owner-reuse')
        for row in list(reused['nativeAuxiliaries']):
            focus_shell(row[0])
            self.click(row[0], 'Close')
            self.wait('close acknowledged', lambda t, slot=row[0]:
                      t['settled'] and not any(s[0] == slot for s in t['nativeAuxiliaries']))
        focus_shell(5)
        self.screenshot('04h-native-pool-released')
        nested_parent = open_eye_about(1)['nativeAuxiliaries'][0]
        parent_slot = nested_parent[0]
        self.command('keydown', 'Alt_L', 'keydown', 'Shift_L')
        try:
            for _ in range(14):
                width = state_of(self.state(), parent_slot)['pose'][4]
                if abs(width - 1.35) < .00002:
                    break
                self.key('Right')
                self.wait('native size nudge applied', lambda t: state_of(t, parent_slot)['pose'][4] > width + .00002)
        finally:
            self.command('keyup', 'Shift_L', 'keyup', 'Alt_L')
        self.wait('application resize maximum enforced', lambda t:
                                t['settled'] and abs(state_of(t, parent_slot)['pose'][4] - 1.35) < .00002)
        self.screenshot('04i-native-title-icon-size-limit')
        self.move(self.position(parent_slot, 'Surface'))
        self.command('mousedown', 3, 'mouseup', 3)
        nested = self.wait('nested About ready', lambda t:
                           t['settled'] and len(t['nativeAuxiliaries']) == 2 and
                           all(row[4] > 0 for row in t['nativeAuxiliaries']))
        nested_child = next(row for row in nested['nativeAuxiliaries'] if row[0] != parent_slot)
        metadata = nested['nativeMetadata'][nested_child[0]]
        if metadata['title'] != 'Xeyes About' or metadata['parent'] != parent_slot or metadata['parentSurface'] != nested_parent[2]:
            raise RuntimeError('Nested About attached to incorrect parent')
        self.screenshot('04j-native-nested-about')
        focus_shell(parent_slot)
        self.click(parent_slot, 'Close')
        self.wait('nested About branch retired without stopping either process', lambda t:
                  t['settled'] and not t['nativeAuxiliaries'] and
                  t['nativeApps'][0][0] == eyes and t['nativeApps'][1][0] == mines)
        focus_shell(5)
        self.screenshot('04k-native-nested-branch-retired')
        # Exercise real projection-driven density negotiation without restarting
        # the child. A flagged/revealed board must survive both density tiers.
        original_size = self.state()['nativeSurfaces'][1]['width']
        if original_size != 480:
            raise RuntimeError('Unexpected initial native surface density')
        self.click(5, 'Maximise')
        high = self.wait('maximise negotiates higher raster density', lambda t:
                         t['settled'] and state_of(t, 5)['mode'] == 'Maximised' and
                         t['nativeApps'][1][0] == mines and t['nativeSurfaces'][1]['width'] == 960)
        if high['nativeSurfaces'][1]['height'] != 560:
            raise RuntimeError('Invalid high-density surface dimensions')
        self.screenshot('04a-native-high-density')
        self.click(5, 'Maximise')
        self.wait('restore negotiates original raster density', lambda t:
                  t['settled'] and state_of(t, 5)['mode'] == 'Normal' and
                  t['nativeApps'][1][0] == mines and t['nativeSurfaces'][1]['width'] == original_size)
        self.move((5, 5))
        restored_density = self.screenshot('04b-native-density-restored')
        if changed_pixels(d.crop(board_region), restored_density.crop(board_region)) > .03:
            raise RuntimeError('Density negotiation changed the Minesweeper board')
        self.click(5, 'Minimise')
        self.wait('minimise leaves child alive', lambda t: t['settled'] and state_of(t, 5)['mode'] == 'Minimised' and
                  t['nativeApps'][1][0] == mines)
        self.screenshot('05-native-minimised')
        self.click(5, 'Dock')
        restored = self.wait('restore same game process', lambda t: t['settled'] and state_of(t, 5)['mode'] == 'Normal' and
                             t['nativeApps'][1][0] == mines)
        self.move((5, 5))
        e = self.screenshot('06-native-restored')
        if changed_pixels(d.crop(board_region), e.crop(board_region)) > .03:
            raise RuntimeError('Minesweeper changed its content on minimise/restore')
        # Explicit keyboard capture is surface-scoped: F/N/R and arrows
        # must not maximise/reset the desktop, and wheel must not zoom it.
        self.click(5, 'Dock')
        self.wait('minesweeper focused', lambda t: t['focused'] == 5 and t['settled'])
        initial_capture = self.state()
        self.key('F6')
        captured = self.wait('native keyboard capture', lambda t:
                             t['appInput'] == 5 and t['nativeApps'][1][1] > initial_capture['nativeApps'][1][1] and
                             t['nativeSurfaces'][1]['pixelRevision'] > initial_capture['nativeSurfaces'][1]['pixelRevision'] and
                             t['nativeSurfaces'][1]['installedRevision'] == t['nativeSurfaces'][1]['pixelRevision'])
        capture_frame = self.screenshot('06a-native-keyboard-capture', e,
                                        compare_region=content_region(captured, 5), min_change=.0002)

        def app_key(key, commands, *, pixels=False):
            prior = self.state()
            before = prior['nativeApps'][1][1]
            self.key(key)
            return self.wait('native key and text delivered', lambda t:
                             t['appInput'] == 5 and t['nativeApps'][1][0] == mines and t['nativeApps'][1][1] >= before + commands and
                             (not pixels or (t['nativeSurfaces'][1]['pixelRevision'] > prior['nativeSurfaces'][1]['pixelRevision'] and
                                             t['nativeSurfaces'][1]['installedRevision'] == t['nativeSurfaces'][1]['pixelRevision'])))

        app_key('n', 3, pixels=True)  # clean board while remaining in application mode
        # The reset cursor is at (0, 0). Move into the centre of the board,
        # where both the old and new wheel-selected cells lie inside the
        # interior screenshot crop, even with perspective projection.
        for _ in range(4):
            app_key('Right', 2, pixels=True)
            app_key('Down', 2, pixels=True)
        unflagged = self.screenshot('06aa-native-keyboard-centred', capture_frame,
                                    compare_region=content_region(self.state(), 5), min_change=.0002)
        flagged = app_key('f', 3, pixels=True)
        flag_frame = self.screenshot('06b-native-keyboard-flag', unflagged,
                                     compare_region=content_region(flagged, 5), min_change=.0002)
        prior = self.state()
        before = prior['nativeApps'][1][1]
        pixel_revision = prior['nativeSurfaces'][1]['pixelRevision']
        self.command('click', 5)
        moved = self.wait('wheel delivered and rendered by same process', lambda t:
                          t['nativeApps'][1][0] == mines and
                          t['nativeApps'][1][1] > before and t['appInput'] == 5 and
                          t['nativeSurfaces'][1]['pixelRevision'] > pixel_revision and
                          t['nativeSurfaces'][1]['installedRevision'] == t['nativeSurfaces'][1]['pixelRevision'])
        self.screenshot('06c-native-wheel-selection', flag_frame,
                        compare_region=content_region(moved, 5), min_change=.0002)
        app_key('space', 2)
        after = app_key('r', 3)  # unhandled text; must not reset the desktop
        if after['cameraZoom'] != captured['cameraZoom'] or after['cameraOrbit'] != captured['cameraOrbit'] or state_of(after, 5)['mode'] != 'Normal':
            raise RuntimeError('Captured input leaked to camera or desktop shortcuts')
        self.screenshot('06d-native-keyboard-reveal')
        self.key('Escape')
        self.wait('native input released', lambda t: t['appInput'] == -1 and t['nativeApps'][1][1] > after['nativeApps'][1][1])
        self.screenshot('06e-native-input-released')
        # Release is processed before the original mouse-driven tests resume.
        time.sleep(.2)
        # A right drag on the title rotates the shell; app right click does not.
        self.burst_drag(5, 'Title', 3, 30, 9)
        self.screenshot('07-native-rotated', e)
        open_mine_help(1)
        live = open_mine_help(2)
        mine_slots = [row[0] for row in live['nativeAuxiliaries']]
        live = open_eye_about(3)
        peer = next(row for row in live['nativeAuxiliaries'] if row[1] == 4)
        focus_shell(mine_slots[0])
        self.click(mine_slots[0], 'Minimise')
        self.wait('minimised auxiliary remains bound', lambda t:
                  t['settled'] and state_of(t, mine_slots[0])['mode'] == 'Minimised' and
                  len(t['nativeAuxiliaries']) == 3)
        focus_shell(5)
        self.click(5, 'Close')
        self.wait('close retires all and only Minesweeper surfaces', lambda t:
                  t['settled'] and state_of(t, 5)['mode'] == 'Closed' and
                  t['nativeApps'][1][0] is None and t['nativeApps'][0][0] == eyes and
                  all(state_of(t, slot)['mode'] == 'Closed' for slot in mine_slots) and
                  len(t['nativeAuxiliaries']) == 1 and t['nativeAuxiliaries'][0][:4] == peer[:4])
        # Linux CI can independently verify that the old child actually exited.
        deadline = time.monotonic() + 8
        while Path(f'/proc/{mines}').exists() and time.monotonic() < deadline:
            time.sleep(.05)
        if Path(f'/proc/{mines}').exists():
            raise RuntimeError('Closed application process remained alive')
        self.screenshot('08-native-closed')
        self.click(5, 'Dock')
        self.wait('reopen new child and leave eyes untouched', lambda t: t['settled'] and
                  t['nativeApps'][0][0] == eyes and t['nativeApps'][1][0] not in (None, mines) and
                  t['nativeApps'][1][1] >= 1 and not t['nativeApps'][1][2])
        self.screenshot('09-native-reopened')
        # Crash only the child we just verified; this is an isolated test display.
        current = self.state()['nativeApps'][1][0]
        os.kill(eyes, signal.SIGKILL)
        self.wait('one crashed app does not stop its peer or the viewer', lambda t:
                  t['settled'] and t['nativeApps'][0][2] and t['nativeApps'][1][0] == current and
                  not t['nativeApps'][1][2] and not t['nativeAuxiliaries'] and
                  state_of(t, peer[0])['mode'] == 'Closed')
        self.screenshot('10-native-crash-isolated')
        focus_shell(4)
        failed = self.state()
        pose = state_of(failed, 4)['pose']
        epoch, restarts = failed['nativeConnections'][0]
        self.key('shift+F10')
        self.wait('restart failed connection in the same shell', lambda t: t['settled'] and
                  t['nativeApps'][0][0] not in (None, eyes) and t['nativeApps'][0][1] >= 1 and
                  not t['nativeApps'][0][2] and t['nativeApps'][1][0] == current and
                  t['nativeConnections'][0] == [epoch + 1, restarts + 1] and
                  state_of(t, 4)['pose'] == pose and state_of(t, 4)['presented'])
        self.screenshot('11-native-recovered')
        # A stationary pointer and no commands are necessary to demonstrate
        # autonomous child frames, not merely faster compositor polling.
        focus_shell(4)
        self.move(self.position(4, 'left-eye'))
        before = self.state()['nativeApps'][0][1]
        self.command('mousedown', '1', 'mouseup', '1')
        self.wait('Xeyes animation enabled', lambda t:
                  t['nativeApps'][0][1] > before and t['nativeSurfaces'][0]['eventUpdates'] >= 1)
        # Allow focus/gaze commands already queued by the click to finish.
        time.sleep(.5)
        idle = self.state()
        eye_pid = idle['nativeApps'][0][0]
        ack = idle['nativeApps'][0][1]
        events = idle['nativeSurfaces'][0]['eventUpdates']
        self.screenshot('12-native-timed-animation', regions=[content_region(idle, 4)])
        after = self.wait('autonomous pixels without new commands', lambda t:
                          t['nativeApps'][0][0] == eye_pid and t['nativeApps'][0][1] == ack and
                          t['nativeSurfaces'][0]['eventUpdates'] >= events + 3 and
                          t['nativeSurfaces'][0]['installedRevision'] == t['nativeSurfaces'][0]['pixelRevision'] and
                          t['nativeSurfaces'][0]['pixelRevision'] > idle['nativeSurfaces'][0]['pixelRevision'])
        # The event counter, not a single screenshot, establishes input-free progress.
        self.screenshot('13-native-timed-animation-later', regions=[content_region(after, 4)])
        self.command('mousedown', '1', 'mouseup', '1')
        self.wait('Xeyes animation toggled off', lambda t: t['nativeApps'][0][1] > ack)
        self.move(self.position(4, 'delayed-about'))
        prior = self.state()
        self.command('mousedown', '1', 'mouseup', '1')
        self.wait('timer scheduled', lambda t: t['nativeApps'][0][1] > prior['nativeApps'][0][1])
        opened = self.wait('application timer announces new surface', lambda t:
                           t['settled'] and len(t['nativeAuxiliaries']) == 1 and
                           t['nativeAuxiliaries'][0][1] == 4 and t['nativeAuxiliaries'][0][3] == eye_pid and
                           t['nativeAuxiliaries'][0][4] > 0 and
                           t['nativeSurfaces'][0]['eventUpdates'] > prior['nativeSurfaces'][0]['eventUpdates'])
        self.screenshot('14-native-timer-created-about', regions=[content_region(opened, opened['nativeAuxiliaries'][0][0])])
        self.click(opened['nativeAuxiliaries'][0][0], 'Close')
        self.wait('timer-created surface retired', lambda t: not t['nativeAuxiliaries'] and t['nativeApps'][0][0] == eye_pid)

        # Refresh only the selected surface; no restart, geometry change or game reset.
        focus_shell(5)
        self.move(self.position(5, 'cell88'))
        flagged = self.state()
        self.command('mousedown', '3', 'mouseup', '3')
        self.wait('flag before texture refresh', lambda t: t['nativeApps'][1][1] > flagged['nativeApps'][1][1])
        before = self.state()
        region = content_region(before, 5)
        before_image = self.screenshot('15-native-before-resync', regions=[region])
        self.key('F10')
        refreshed = self.wait('surface refreshed without restarting owner', lambda t:
                             t['nativeApps'][1][0] == current and t['nativeApps'][0][0] == eye_pid and
                             t['nativeConnections'] == before['nativeConnections'] and
                             t['nativeSurfaces'][1]['resyncs'] == before['nativeSurfaces'][1]['resyncs'] + 1 and
                             not t['nativeSurfaces'][1]['baselineMissing'] and
                             t['nativeSurfaces'][1]['installedRevision'] == t['nativeSurfaces'][1]['pixelRevision'] and
                             t['nativeSurfaces'][1]['pixelRevision'] > before['nativeSurfaces'][1]['pixelRevision'] and
                             state_of(t, 5)['pose'] == state_of(before, 5)['pose'])
        after_image = self.screenshot('16-native-after-resync', regions=[content_region(refreshed, 5)])
        if changed_pixels(before_image.crop(region), after_image.crop(region)) > .02:
            raise RuntimeError('Resync changed the rendered Minesweeper interior')


    def directory_preview(self):
        self.find_window()
        first = self.wait('MediaSlide process and first scene', lambda t: t['settled'] and t['spatialApp'][0] and t['spatialApp'][2] == 1 and not t['spatialApp'][4])
        pid, epoch = first['spatialApp'][:2]
        self.start_recording()
        self.key('f')
        self.wait('maximised directory', lambda t: t['settled'] and state_of(t,1)['mode']=='Maximised')
        original = self.screenshot('01-directory-thumbnail-solids')

        def activate(node):
            before = self.state()['spatialApp'][2]
            self.move(self.position(1, f'spatial-{node}'))
            self.command('mousedown','1')
            try:
                self.wait('pressed spatial solid', lambda t: t['pressed'] is not None and 'Spatial' in t['pressed'])
            finally:
                self.command('mouseup','1')
            return self.wait('new scene from same child', lambda t: t['spatialApp'][2] == before+1 and not t['spatialApp'][4] and t['spatialApp'][:2] == [pid,epoch])

        activate(101)
        slide = activate(4)
        if not any(n[3] for n in slide['spatialNodes']) or not any(n[0] == 21 and n[4] for n in slide['spatialNodes']):
            raise RuntimeError('slide scene lacks turned cards or PNG stage')
        filmstrip = self.screenshot('02-directory-3d-filmstrip', original, min_change=.005)
        tilted = activate(12)
        before_render, after_render = slide['spatialRender'], tilted['spatialRender']
        if any(after_render[k] != before_render[k] for k in ('created','removed','solids','preview_uploads')):
            raise RuntimeError('tilt rebuilt retained solids or reuploaded unchanged previews')
        if (after_render['label_uploads'] != before_render['label_uploads']+1 or
                after_render['completed_motions'] != before_render['completed_motions']+1 or
                after_render['motion_frames'] < before_render['motion_frames']+2 or
                after_render['bounds_fallbacks'] != before_render['bounds_fallbacks'] or after_render['animating']):
            raise RuntimeError('tilt did not complete a bounded multi-frame retained transition')
        groups = {g[0]:g for g in tilted['spatialGroups']}
        if groups[1000][3] != [0,12,0] or groups[1101][1] != 1000 or groups[1101][2][2] != 24:
            raise RuntimeError('missing composed filmstrip and selected-card transforms')
        self.screenshot('02a-directory-tilted-hierarchy', filmstrip, min_change=.001)
        nested = activate(102)
        before_render, after_render = tilted['spatialRender'], nested['spatialRender']
        if (any(after_render[k] != before_render[k] for k in ('created','removed','solids')) or
                after_render['preview_uploads'] > before_render['preview_uploads']+1 or
                after_render['completed_motions'] != before_render['completed_motions']+1 or
                after_render['motion_frames'] < before_render['motion_frames']+2 or
                after_render['bounds_fallbacks'] != before_render['bounds_fallbacks']):
            raise RuntimeError('selection did not retain existing geometry and animate nested card poses')
        groups = {g[0]:g for g in nested['spatialGroups']}
        if groups[1102][2][2] != 24 or groups[1101][2][2] != 0:
            raise RuntimeError('transformed child selection failed')
        self.screenshot('02b-directory-nested-selection')
        activate(12)
        activate(1)
        self.screenshot('03-directory-list')
        activate(2)
        self.screenshot('04-directory-details')
        activate(7)
        self.screenshot('05-directory-next-page')
        activate(6)
        activate(100)
        activate(8)
        self.screenshot('06-directory-enter-folder')
        activate(5)
        activate(3)
        self.key('f')
        self.wait('restored directory', lambda t: t['settled'] and state_of(t,1)['mode']=='Normal')
        self.drag(1,'Title',3,55,12,lambda t: abs(state_of(t,1)['pose'][2]) > .12)
        self.screenshot('07-directory-rotated-real-geometry')
        self.key('m')
        self.wait('minimised child retained',lambda t: t['settled'] and state_of(t,1)['mode']=='Minimised' and t['spatialApp'][0] == pid)
        self.key('2')
        self.wait('restored same child',lambda t: t['settled'] and state_of(t,1)['mode']=='Normal' and t['spatialApp'][0] == pid)
        self.key('Delete')
        self.wait('closed directory child', lambda t: t['settled'] and t['spatialApp'][0] is None)
        self.key('2')
        self.wait('new connection epoch', lambda t: reopened_scene_ready(t, epoch))
        self.screenshot('08-directory-reopened')

    def timeline_preview(self, adapter):
        self.find_window()
        first = self.wait('native timeline first scene', lambda t: t['settled'] and t['spatialApp'][0] and t['spatialApp'][2] == 1 and not t['spatialApp'][4])
        pid, epoch = first['spatialApp'][:2]
        self.start_recording()
        self.key('f')
        self.wait('maximised timeline', lambda t: t['settled'] and state_of(t,1)['mode']=='Maximised')
        original = self.screenshot('01-timeline-fit')

        def activate(node):
            before = self.state()['spatialApp'][2]
            self.move(self.position(1, f'spatial-{node}'))
            self.command('mousedown','1')
            try:
                self.wait('pressed spatial timeline solid', lambda t: t['pressed'] is not None and 'Spatial' in t['pressed'])
            finally:
                self.command('mouseup','1')
            return self.wait('native timeline revision', lambda t: t['spatialApp'][2] == before+1 and not t['spatialApp'][4] and t['spatialApp'][:2] == [pid,epoch])

        zoom = activate(2)
        if not any(n[1] > 20 and n[5] for n in zoom['spatialNodes']):
            raise RuntimeError('Missing solid timeline geometry')
        self.screenshot('02-timeline-zoom', original, min_change=.001)
        activate(5)
        activate(30)
        self.screenshot('03-timeline-inspection')
        if adapter != 'stemlab':
            activate(7)
            self.screenshot('04-timeline-next-lanes')
        self.key('f')
        self.wait('restored timeline', lambda t: t['settled'] and state_of(t,1)['mode']=='Normal')
        self.drag(1,'Title',3,55,12,lambda t: abs(state_of(t,1)['pose'][2]) > .12)
        self.screenshot('05-timeline-rotated-solid-geometry')

    def keyboard_preview(self):
        initial, regions = self.initial_desktop()
        initial_screen = self.screenshot('01-keyboard-desktop', regions=regions)
        self.key('F1')
        self.wait('keyboard desk opened', lambda t: t['deskOpen'] and t['deskApp'] == 3)
        panel = self.screenshot('02-keyboard-desk', initial_screen, min_change=.02)

        def focus(label):
            # The real native focus traversal skips disabled commands. The
            # trace observes the currently focused accessible label, not a
            # synthetic command injection into the desktop model.
            for _ in range(40):
                before = self.state()['deskFocus']
                if before.startswith(label):
                    return
                self.key('Tab')
                self.wait('keyboard focus changed', lambda t: t['deskFocus'] != before)
            raise RuntimeError(f'Could not navigate to {label}')

        def activate(label, predicate):
            focus(label)
            self.key('Return')
            return self.wait(label, predicate)

        before = self.state()
        # Modal shortcuts must not move the camera or reset the layout.
        self.key('F7')
        self.key('r')
        self.wait('modal retained', lambda t: t['deskOpen'])
        after = self.state()
        if before['windows'] != after['windows'] or before['cameraMode'] != after['cameraMode']:
            raise RuntimeError('Keyboard desk leaked input into the scene')
        activate('Choose Terminal', lambda t: t['deskApp'] == 0)
        activate('Geometry commands', lambda t: t['deskPage'] == 'Geometry')
        geometry = self.screenshot('03-keyboard-geometry', panel, min_change=.005)
        original = state_of(self.state(), 0)['pose']
        moved = activate('Move right', lambda t: state_of(t, 0)['pose'][0] > original[0] + .10)
        self.screenshot('04-keyboard-moved', geometry, min_change=.001)
        activate('Wider', lambda t: state_of(t, 0)['pose'][4] > moved['windows'][0]['pose'][4] + .02)
        activate('Pitch up', lambda t: state_of(t, 0)['pose'][3] > original[3] + .04)
        self.screenshot('05-keyboard-resized-rotated', geometry, min_change=.002)
        activate('Window commands', lambda t: t['deskPage'] == 'Window')
        activate('Minimise', lambda t: state_of(t, 0)['mode'] == 'Minimised' and t['settled'])
        self.screenshot('06-keyboard-minimised')
        activate('Show / focus', lambda t: state_of(t, 0)['mode'] == 'Normal' and t['settled'] and t['focused'] == 0)
        activate('Dock left', lambda t: state_of(t, 0)['dockSlot'] == 'Left')
        activate('Undock', lambda t: state_of(t, 0)['dockSlot'] is None)
        self.key('Escape')
        closed = self.wait('keyboard desk closed', lambda t: not t['deskOpen'])
        self.screenshot('07-keyboard-return')
        pose = state_of(closed, 0)['pose']
        self.command('keydown', 'Alt_L')
        try:
            self.key('Left')
        finally:
            self.command('keyup', 'Alt_L')
        self.wait('direct keyboard movement', lambda t: state_of(t, 0)['pose'][0] < pose[0] - .10)
        self.screenshot('08-keyboard-direct-move')
        # Reverse focus from Terminal wraps to Notes, without reopening hidden windows.
        self.command('keydown', 'Shift_L')
        try:
            self.key('Tab')
        finally:
            self.command('keyup', 'Shift_L')
        self.wait('reverse focus', lambda t: t['focused'] == 3)
        self.screenshot('09-keyboard-reverse-focus')

    def lighting_preview(self):
        initial, regions = self.initial_desktop()
        if not initial['keyShadows']:
            raise RuntimeError('Lighting preview requires a theme with key_shadows enabled')
        # Park the mouse outside the 3D controls; no hover or focus changes
        # should be responsible for the comparison.
        self.move((5, 5))
        self.wait('settled and no hovered control', lambda t: t['settled'] and t['hovered'] is None)
        # Model settlement precedes renderer pipeline warm-up. Require a
        # stable sequence before using the first shadow-enabled image.
        with_shadows = self.screenshot('01-shadows-on', regions=regions, stable_frames=5)
        initial = self.state()
        if not initial['keyShadows']:
            raise RuntimeError('Shadow-enabled baseline was lost')
        self.key('F8')
        without = self.wait('key shadows off', lambda t: not t['keyShadows'])
        if initial['windows'] != without['windows'] or initial['points'] != without['points']:
            raise RuntimeError('Shadow toggle unexpectedly changed window presentation')
        no_shadows = self.screenshot('02-shadows-off', with_shadows, regions=regions,
                                     min_change=.001, stable_frames=5)
        check_unlit_content(with_shadows, no_shadows, regions)
        self.key('F8')
        self.wait('key shadows restored', lambda t: t['keyShadows'])
        restored = self.screenshot('03-shadows-restored', no_shadows, regions=regions,
                                   min_change=.001, stable_frames=5)
        check_unlit_content(with_shadows, restored, regions)
        check_unlit_content(no_shadows, restored, regions)
        before = state_of(initial, 0)['pose']
        self.drag(0, 'Surface', 3, 65, 25,
                  lambda t: abs(state_of(t, 0)['pose'][2] - before[2]) > .1)
        self.screenshot('04-studio-rotated', with_shadows, min_change=.005)

    def theme_preview(self, manifest: Path, baseline: Path):
        initial, regions = self.initial_desktop()
        name = json.loads(manifest.read_text(encoding='utf-8')).get('name', 'Wyndlet Default')
        if f'Wyndlet | {name} |' not in self.command('getwindowname', self.window):
            raise RuntimeError('Selected theme is not reported by the real desktop window')
        with Image.open(baseline) as image:
            before = image.convert('RGB')
        initial_screen = self.screenshot('01-themed', before, regions=regions, min_change=.02)
        width = state_of(initial, 0)['pose'][4]
        self.drag(0, 'Resize', 1, 32, 0,
                  lambda t: state_of(t, 0)['pose'][4] > width + .035)
        self.screenshot('02-themed-resized', initial_screen)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--disposable-display', action='store_true', required=True,
                        help='Confirm this is an isolated disposable X11 display, not the user desktop')
    parser.add_argument('--record', action='store_true', help='Retain an optional bounded FFmpeg recording of the isolated viewer')
    parser.add_argument('--theme', type=Path, help='Theme for a separate rendered preview')
    parser.add_argument('--preview-baseline', type=Path, help='Default desktop screenshot to compare')
    previews = parser.add_mutually_exclusive_group()
    previews.add_argument('--lighting-preview', action='store_true', help='Compare a shadow-enabled theme with its own shadow map disabled')
    previews.add_argument('--camera-preview', action='store_true', help='Exercise both native camera projections on an isolated desktop')
    previews.add_argument('--spatial-preview', action='store_true', help='Exercise alignment guides and docking on an isolated desktop')
    previews.add_argument('--group-preview', action='store_true', help='Exercise native multi-selection, grouping and arrangements')
    previews.add_argument('--layout-preview', action='store_true', help='Save and restore a private desktop across two real processes')
    previews.add_argument('--timeline-preview', choices=['stemlab','framerudiments','tunemoves'], help='Exercise a native timeline Cog')
    previews.add_argument('--directory-preview', action='store_true', help='Exercise native MediaSlide spatial directory scene')
    previews.add_argument('--native-preview', action='store_true', help='Exercise independent native Xeyes and Minesweeper processes')
    previews.add_argument('--keyboard-preview', action='store_true', help='Exercise the real keyboard desk and direct keyboard controls')
    args = parser.parse_args()
    if args.lighting_preview:
        if not args.theme or args.preview_baseline:
            parser.error('--lighting-preview requires --theme and forbids --preview-baseline')
    elif args.camera_preview or args.spatial_preview or args.group_preview or args.layout_preview or args.keyboard_preview or args.native_preview or args.directory_preview or args.timeline_preview:
        if args.preview_baseline:
            parser.error('Camera/spatial/group/layout/keyboard previews forbid --preview-baseline')
    elif bool(args.theme) != bool(args.preview_baseline):
        parser.error('--theme and --preview-baseline must be used together')
    if os.name != 'posix' or not os.environ.get('DISPLAY'):
        parser.error('An isolated Linux X11 display is required')
    args.out.mkdir(parents=True, exist_ok=False)
    theme = args.theme.resolve(strict=True) if args.theme else None
    baseline = args.preview_baseline.resolve(strict=True) if args.preview_baseline else None
    binary = args.binary.resolve(strict=True)
    digest = binary_sha256(binary)
    layout = args.out.resolve() / 'layout.json' if args.layout_preview else None
    directory = None
    if args.directory_preview:
        from spatial_app_smoke import fixture
        directory = args.out.resolve() / 'fixture'
        fixture(directory)
    timeline = None
    if args.timeline_preview:
        from timeline_smoke import fixture
        timeline = (args.timeline_preview, fixture(args.out.resolve() / 'fixture', args.timeline_preview))
    run = DesktopSmoke(binary, args.out, theme, args.record, layout, native=args.native_preview, directory=directory, timeline=timeline)
    passed = False
    try:
        if args.lighting_preview:
            run.lighting_preview()
        elif args.camera_preview:
            run.camera_preview()
        elif args.spatial_preview:
            run.spatial_preview()
        elif args.group_preview:
            run.group_preview()
        elif args.layout_preview:
            run.layout_preview()
        elif args.directory_preview:
            run.directory_preview()
        elif args.timeline_preview:
            run.timeline_preview(args.timeline_preview)
        elif args.native_preview:
            run.native_apps_preview()
        elif args.keyboard_preview:
            run.keyboard_preview()
        elif theme is not None:
            run.theme_preview(theme, baseline)
        else:
            run.run()
        passed = True
    finally:
        run.close()
        (args.out / 'result.json').write_text(json.dumps({
            'profile': 'wyndlet.x11-software-smoke/2', 'passed': passed,
            'captures': run.results + run.restored_results, 'themePreview': theme.name if theme else None,
            'pointerBursts': run.pointer_bursts,
            'recording': run.recording,
            'lightingPreview': args.lighting_preview,
            'cameraPreview': args.camera_preview,
            'spatialPreview': args.spatial_preview,
            'groupPreview': args.group_preview,
            'layoutPreview': args.layout_preview,
            'keyboardPreview': args.keyboard_preview,
            'nativePreview': args.native_preview,
            'directoryPreview': args.directory_preview,
            'timelinePreview': args.timeline_preview,
            'restoredRecording': run.restored_recording,
            'cameraTransitionsObserved': sorted(run.camera_motion_seen),
            'ciSourceCommit': os.environ.get('GITHUB_SHA'),
            'binarySha256': digest, 'requestedBackend': 'vulkan',
            'requestedDevice': 'software',
            'physicalGpuQualified': False, 'xpraQualified': False,
        }, indent=2) + '\n', encoding='utf-8')
    print('Software-rendered graphical/input smoke passed; physical GPU acceptance is separate.')


if __name__ == '__main__':
    main()
