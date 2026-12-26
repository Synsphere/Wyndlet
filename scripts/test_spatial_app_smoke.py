import io
import struct
import tempfile
import unittest
from pathlib import Path
from spatial_app_smoke import HEAD, NODE, decode, fixture


def valid_node(id_=1, *, w=100, yaw=0, elevation=0, iw=0, ih=0):
    label = b'CARD'
    return NODE.pack(id_,1,100,100,w,100,20,elevation,yaw,30,40,50,len(label)) + label + struct.pack('<HH',iw,ih) + bytes(iw*ih*4)


class SpatialWireTests(unittest.TestCase):
    def test_real_depth_and_preview(self):
        revision, nodes = decode(io.BytesIO(HEAD.pack(b'WYS1',4,1)+valid_node(iw=2,ih=3)))
        self.assertEqual(revision,4)
        self.assertEqual(nodes[1]['depth'],20)
        self.assertEqual(len(nodes[1]['image'][2]),24)

    def test_invalid_scenes_rejected(self):
        for payload, count in [(valid_node()+valid_node(),2),(valid_node(w=999),1),(valid_node(yaw=25),1),(valid_node(iw=257,ih=1),1),(valid_node()[:-1],1)]:
            with self.subTest(count=count, length=len(payload)), self.assertRaises(ValueError):
                decode(io.BytesIO(HEAD.pack(b'WYS1',1,count)+payload))

    def test_fixture_has_real_png(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)/'root'
            fixture(root)
            self.assertTrue((root/'01.png').read_bytes().startswith(b'\x89PNG\r\n\x1a\n'))
            self.assertTrue((root/'Album'/'inside.txt').is_file())
