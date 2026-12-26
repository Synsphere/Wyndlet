"""Display-free fixture and local Cog descriptor consistency tests."""
import json
from pathlib import Path
import tempfile
import unittest
from timeline_smoke import fixture, static_stem_fixture

ROOT = Path(__file__).resolve().parents[1]

class TimelineFixtures(unittest.TestCase):
    def test_stemlab_frames_and_origin(self):
        with tempfile.TemporaryDirectory() as temp:
            data = json.loads(fixture(Path(temp),'stemlab').read_text())
            self.assertEqual(data['pips_per_beat'],64)
            beats = data['beats']
            self.assertEqual(beats[data['origin_beat']]['frame'],26400)
            self.assertGreater(len({b['frame']-a['frame'] for a,b in zip(beats,beats[1:])}),1)
            self.assertLess(beats[-1]['frame'],data['source_audio']['num_frames'])

    def test_framerudiments_rational_duration_not_extended_by_transition(self):
        from fractions import Fraction
        with tempfile.TemporaryDirectory() as temp:
            data = json.loads(fixture(Path(temp),'framerudiments').read_text())
            n,d = data['fps']
            duration = sum(row.get('duration_frames',0) for row in data['tracks'][0]['items'])
            self.assertEqual(Fraction(duration*d,n),Fraction(1001,100))
            self.assertEqual(data['markers'][0]['frame'],150)

    def test_tunemoves_variable_grid_and_automation(self):
        with tempfile.TemporaryDirectory() as temp:
            data = json.loads(fixture(Path(temp),'tunemoves').read_text())
            self.assertEqual(data['schema_version'],1)
            self.assertEqual(data['revision'],3)
            times = [r['time'] for r in data['grid']]
            self.assertIn(.5,[round(b-a,3) for a,b in zip(times,times[1:])])
            self.assertIn(.6,[round(b-a,3) for a,b in zip(times,times[1:])])
            self.assertEqual(len(data['automation']['curves']),1)

    def test_static_stem_master_and_lyrics_bound_to_same_hash(self):
        with tempfile.TemporaryDirectory() as temp:
            root = static_stem_fixture(Path(temp))
            meta = json.loads((root/'data/timeline.json').read_text())
            lyrics = json.loads((root/'data/lyric-audition.json').read_text())
            wave = json.loads((root/'waveforms/a25432e2fa3d9592565f4995.json').read_text())
            self.assertEqual(meta['hash'],lyrics['source_sha256'])
            self.assertEqual(meta['duration_seconds'],wave['frames']/wave['sample_rate'])

    def test_three_cogs_one_runtime_no_automatic_authority(self):
        refs = set()
        for adapter in ('stemlab','framerudiments','tunemoves'):
            d = json.loads((ROOT/'interfaces'/f'{adapter}-timeline.json').read_text())
            self.assertEqual(d['cogTypeRef'],'syn://type/ui-interface')
            self.assertEqual(d['typeAssociations'][0]['targetRef'],d['cogRef'])
            self.assertEqual(d['typeAssociations'][0]['relationshipType'],'has-ui-interface')
            self.assertEqual(d['implementation']['builtinExecutable'],'wyndlet-timeline')
            self.assertFalse(d['invocation']['writes'])
            self.assertFalse(d['invocation']['network'])
            refs.add(d['cogRef'])
        self.assertEqual(len(refs),3)
