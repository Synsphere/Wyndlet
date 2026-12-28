"""Tests for evidence handling without launching any GUI or sending input."""
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from PIL import Image, ImageDraw

from gui_smoke import layout_signature, saved_layout_matches, DesktopSmoke, binary_sha256, changed_pixels, check_camera_switch, check_dock_slot, check_group_translation, check_tiling, projected_shell_bounds, check_unlit_content, content_present, content_region

from gui_smoke import groups_match, reopened_scene_ready, stable_frame_count


class SmokeEvidenceTests(unittest.TestCase):
    def test_group_membership_tracks_all_window_slots(self):
        for count in (4, 6, 10):
            trace = {'windows': [{} for _ in range(count)],
                     'groups': [[0, 1], [0, 1]] + [[] for _ in range(count - 2)]}
            self.assertTrue(groups_match(trace, [0, 1]))
            self.assertFalse(groups_match(trace, []))
            self.assertFalse(groups_match(trace, [0, 1, count]))
            trace['groups'][-1] = [0, 1]
            self.assertFalse(groups_match(trace, [0, 1]))
            trace['groups'] = [[] for _ in range(count)]
            self.assertTrue(groups_match(trace, []))
            trace['groups'].pop()
            self.assertFalse(groups_match(trace, []))

    def test_reopened_scene_accepts_advanced_revision_but_rejects_stale_or_failed(self):
        trace = {'settled': True, 'windows': [{}, {'mode': 'Normal'}],
                 'spatialApp': [123, 2, 2, 32, False, False]}
        self.assertTrue(reopened_scene_ready(trace, 1))
        self.assertFalse(reopened_scene_ready(trace, 2))
        for invalid in ([None, 2, 2, 32, False, False],
                        [123, 2, 0, 32, False, False],
                        [123, 2, 2, 0, False, False],
                        [123, 2, 2, 32, True, False],
                        [123, 2, 2, 32, False, True]):
            self.assertFalse(reopened_scene_ready(dict(trace, spatialApp=invalid), 1))
        self.assertFalse(reopened_scene_ready(dict(trace, settled=False), 1))
        self.assertFalse(reopened_scene_ready(dict(trace, windows=[{}, {'mode': 'Closed'}]), 1))

    def test_layout_evidence_checks_persistent_state_not_pointer_state(self):
        keys = ('terminal', 'files', 'monitor', 'notes')
        trace = {'focused': 3, 'order': [0, 1, 2, 3], 'groups': [[0, 1], [0, 1], [], []],
                 'cameraMode': 'Orthographic', 'cameraOrbits': [[.1, .04], [-.12, .02]],
                 'cameraZoom': 13.5, 'selection': [0], 'grabbed': -1,
                 'windows': [{'id': i, 'mode': 'Normal', 'pose': [0., 0., 0., 0., 1., 1.],
                              'dockSlot': None} for i in range(4)]}
        wire = {'profile': 'wyndlet.layout/1', 'focused': 'notes', 'back_to_front': list(keys),
                'groups': [['terminal', 'files']],
                'camera': {'mode': 'Orthographic', 'perspective_orbit': [.1, .04],
                           'orthographic_orbit': [-.12, .02], 'radius': 13.5},
                'windows': [{'id': name, 'mode': 'Normal', 'pose': [0., 0., 0., 0., 1., 1.],
                             'dock': None} for name in keys]}
        self.assertTrue(saved_layout_matches(wire, trace))
        changed = dict(trace, selection=[], grabbed=1)
        self.assertEqual(layout_signature(trace), layout_signature(changed))
        wire['camera']['radius'] = 14.0
        self.assertFalse(saved_layout_matches(wire, trace))
        wire['camera']['radius'] = 13.5
        wire['groups'] = []
        self.assertFalse(saved_layout_matches(wire, trace))
        wire['groups'] = [['terminal', 'files']]
        wire['windows'][0]['pose'][0] = .4
        self.assertFalse(saved_layout_matches(wire, trace))

    def test_blank_region_is_not_application_content(self):
        image = Image.new('RGB', (200, 150), (22, 33, 40))
        trace = {'points': {'0:Surface': [100, 80], '0:Title': [100, 30], '0:Close': [145, 30]}}
        region = content_region(trace, 0)
        self.assertFalse(content_present(image, region))
        draw = ImageDraw.Draw(image)
        for i in range(15):
            draw.rectangle((70 + i * 4, 55, 73 + i * 4, 105), fill=(i * 17, 140, 230))
        self.assertTrue(content_present(image, region))
        self.assertFalse(content_present(image, (-1, 0, 100, 100)))

    def test_changed_pixels_requires_real_change(self):
        a = Image.new('RGB', (100, 100), 'black')
        b = a.copy()
        self.assertEqual(changed_pixels(a, b), 0)
        ImageDraw.Draw(b).rectangle((0, 0, 49, 99), fill='white')
        self.assertAlmostEqual(changed_pixels(a, b), .5)
        with self.assertRaisesRegex(RuntimeError, 'size'):
            changed_pixels(a, Image.new('RGB', (90, 90)))

    def test_stable_capture_restarts_when_renderer_changes(self):
        a = Image.new('RGB', (120, 100), 'black')
        b = a.copy()
        ImageDraw.Draw(b).rectangle((30, 20, 100, 80), fill='white')
        self.assertEqual(stable_frame_count(None, a, 0), 1)
        self.assertEqual(stable_frame_count(a, a.copy(), 1), 2)
        self.assertEqual(stable_frame_count(a, b, 4), 1)
        self.assertEqual(stable_frame_count(b, b.copy(), 4), 5)
        self.assertEqual(stable_frame_count(a, Image.new('RGB', (60, 50)), 4), 1)

    def test_unlit_content_comparison_excludes_edges(self):
        a = Image.new('RGB', (120, 100), 'black')
        b = a.copy()
        ImageDraw.Draw(b).rectangle((0, 0, 30, 99), fill='white')
        check_unlit_content(a, b, [(30, 20, 100, 80)])
        ImageDraw.Draw(b).rectangle((50, 35, 80, 65), fill='white')
        with self.assertRaisesRegex(RuntimeError, 'unlit application interior'):
            check_unlit_content(a, b, [(30, 20, 100, 80)])
        with self.assertRaisesRegex(RuntimeError, 'outside'):
            check_unlit_content(a, b, [(-1, 0, 100, 80)])

    def test_camera_switch_requires_real_projection_and_unchanged_window_state(self):
        before = {'cameraMode': 'Perspective', 'cameraTarget': 'Perspective',
                  'cameraTransition': False, 'cameraZoom': 12.8,
                  'windows': [{'pose': [1, 2], 'mode': 'Normal'}], 'focused': 0,
                  'keyShadows': True}
        after = dict(before, cameraMode='Orthographic', cameraTarget='Orthographic')
        check_camera_switch(before, after, 'Orthographic')
        for change in (
            {'cameraMode': 'Perspective'}, {'cameraTarget': 'Perspective'},
            {'cameraTransition': True}, {'cameraZoom': 13.0},
            {'windows': [{'pose': [1, 3], 'mode': 'Normal'}]},
            {'focused': 1}, {'keyShadows': False},
        ):
            with self.assertRaises(RuntimeError):
                check_camera_switch(before, dict(after, **change), 'Orthographic')

    def test_spatial_bounds_and_docking_reject_wrong_region(self):
        left, right, bottom, top = projected_shell_bounds([0., 0., 0., 0., 1., 1.])
        self.assertAlmostEqual(left, -2.24)
        self.assertAlmostEqual(right, 2.24)
        self.assertAlmostEqual(top, 1.46)
        self.assertAlmostEqual(bottom, -1.46)
        window = {'pose': [-2.65, .8, 0., 0., 1., 1.], 'mode': 'Normal', 'dockSlot': 'Left'}
        check_dock_slot({'windows': [window]}, 0, 'Left')
        with self.assertRaises(RuntimeError):
            check_dock_slot({'windows': [dict(window, dockSlot='Right')]}, 0, 'Right')
        with self.assertRaises(RuntimeError):
            check_dock_slot({'windows': [dict(window, pose=[-2.65, .8, .1, 0., 1., 1.])]}, 0, 'Left')

    def test_group_evidence_requires_rigid_and_scoped_translation(self):
        before = {'windows': [{'mode': 'Normal', 'pose': [float(i), 0., .1, 0., 1., 1.]}
                              for i in range(4)]}
        after = json.loads(json.dumps(before))
        for i in (0, 1):
            after['windows'][i]['pose'][0] += .25
        check_group_translation(before, after, [0, 1])
        after['windows'][1]['pose'][1] += .1
        with self.assertRaisesRegex(RuntimeError, 'not rigid'):
            check_group_translation(before, after, [0, 1])
        after['windows'][1]['pose'][1] -= .1
        after['windows'][2]['pose'][0] += .1
        with self.assertRaisesRegex(RuntimeError, 'unrelated'):
            check_group_translation(before, after, [0, 1])

    def test_tiling_evidence_rejects_overlap(self):
        trace = {'windows': [{'mode': 'Normal', 'pose': [x, 0., 0., 0., 1., 1.]}
                             for x in (-2.4, 2.4)]}
        check_tiling(trace, [0, 1])
        trace['windows'][1]['pose'][0] = -2.4
        with self.assertRaisesRegex(RuntimeError, 'overlap'):
            check_tiling(trace, [0, 1])

    def test_binary_evidence_digest(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / 'fixture'
            path.write_bytes(b'abc')
            self.assertEqual(binary_sha256(path),
                             'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad')

    def test_optional_recording_missing_encoder(self):
        run = DesktopSmoke.__new__(DesktopSmoke)
        with tempfile.TemporaryDirectory() as folder:
            run.out = Path(folder)
            run.record = True
            run.recording = {'requested': True, 'available': False}
            run.recorder = run.record_log = None
            with patch('gui_smoke.shutil.which', return_value=None):
                run.start_recording()
            run.finish_recording()
            self.assertEqual(run.recording['reason'], 'ffmpeg unavailable')
            self.assertFalse(run.recording['available'])

    def test_incomplete_video_is_not_retained_as_evidence(self):
        run = DesktopSmoke.__new__(DesktopSmoke)
        with tempfile.TemporaryDirectory() as folder:
            run.out = Path(folder)
            video = run.out / 'demonstration.mp4'
            video.write_bytes(b'incomplete')
            run.recorder = SimpleNamespace(poll=lambda: 1, returncode=1)
            run.record_log = None
            run.recording = {'requested': True, 'available': False}
            run.finish_recording()
            self.assertFalse(run.recording['available'])
            self.assertFalse(video.exists())

    def test_rapid_drag_sends_one_burst_without_waiting_for_capture(self):
        run = DesktopSmoke.__new__(DesktopSmoke)
        run.window = '42'
        run.pointer_bursts = []
        before = {'windows': [{'pose': [0., 0., 0., 0., 1., 1.]}]}
        after = {'windows': [{'pose': [.25, 0., 0., 0., 1., 1.]}],
                 'grabbed': -1, 'pressed': None}
        with patch.object(run, 'position', return_value=(100, 80)), \
                patch.object(run, 'move'), \
                patch.object(run, 'state', return_value=before), \
                patch.object(run, 'command') as command, \
                patch.object(run, 'wait', side_effect=lambda label, check, **kwargs: after if check(after) else None):
            self.assertEqual(run.burst_drag(0, 'Title', 1, 30, 12), after)
        command.assert_called_once_with('mousedown', 1, 'mousemove', '--window', '42',
                                        130, 92, 'mouseup', 1)
        self.assertEqual(run.pointer_bursts[0]['requestedDeltaPixels'], [30, 12])
        self.assertFalse(run.pointer_bursts[0]['inputToPhotonMeasured'])

    def test_trace_waits_for_complete_lines_and_detects_exit(self):
        with tempfile.TemporaryDirectory() as folder:
            run = DesktopSmoke.__new__(DesktopSmoke)
            run.log = Path(folder) / 'viewer.log'
            run.log.write_bytes(b'normal log\nWYNDLET_TRACE {"focused":')
            run.proc = SimpleNamespace(poll=lambda: None)
            run.offset = 0
            run.last = None
            run.motion_seen = set()
            self.assertIsNone(run.state())
            with run.log.open('ab') as stream:
                stream.write(b'3}\n')
            self.assertEqual(run.state(), {'focused': 3})
            with run.log.open('ab') as stream:
                stream.write(b'WYNDLET_TRACE ' + json.dumps({'focused': 1}).encode() + b'\n')
            self.assertEqual(run.state(), {'focused': 1})
            with run.log.open('ab') as stream:
                stream.write(b'WYNDLET_TRACE ' + json.dumps({'windows': [
                    {'id': 0, 'mode': 'Minimised', 'animating': True},
                    {'id': 1, 'mode': 'Normal', 'animating': False},
                ]}).encode() + b'\n')
            run.state()
            self.assertEqual(run.motion_seen, {(0, 'Minimised')})
            run.proc = SimpleNamespace(poll=lambda: 2, returncode=2)
            with self.assertRaisesRegex(RuntimeError, 'exited early'):
                run.state()


if __name__ == '__main__':
    unittest.main()
