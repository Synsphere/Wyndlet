import io
import struct
import tempfile
import unittest
from pathlib import Path
from spatial_app_smoke import HEAD, NODE, NODE2, GROUP, POLL_NODE, decode, fixture, placed_corners, settle_previews


def valid_node(id_=1, *, w=100, yaw=0, elevation=0, iw=0, ih=0):
    label = b'CARD'
    return NODE.pack(id_,1,100,100,w,100,20,elevation,yaw,30,40,50,len(label)) + label + struct.pack('<HH',iw,ih) + bytes(iw*ih*4)


def group(id_, parent=0, *, pivot=(500,280,40), translation=(0,0,0), angles=(0,0,0)):
    return GROUP.pack(id_,parent,*pivot,*translation,*angles)


def node2(id_=1,parent=0,**kwargs):
    raw = valid_node(id_,**kwargs)
    return raw[:4]+struct.pack('<I',parent)+raw[4:]


def scene2(groups,nodes):
    return io.BytesIO(HEAD.pack(b'WYS2',1,len(nodes))+bytes([len(groups)])+b''.join(groups)+b''.join(nodes))


class SpatialWireTests(unittest.TestCase):
    def test_preview_poll_waits_for_advertised_completion(self):
        pending = {POLL_NODE: {'label': 'PREVIEWS - PAGE 1/1', 'action': False}}
        ready = {101: {'image': (1, 1, b'\x01\x02\x03\xff')}}
        calls = []

        def exchange(revision, node):
            calls.append((revision, node))
            return revision + 1, pending if revision == 1 else ready, {}

        result = settle_previews((1, pending, {}), exchange, delay=0)
        self.assertEqual(calls, [(1, POLL_NODE), (2, POLL_NODE)])
        self.assertEqual(result, (3, ready, {}))
        self.assertEqual(settle_previews(result, exchange, delay=0), result)
        self.assertEqual(len(calls), 2)

    def test_preview_poll_rejects_timeout_actionable_and_stale(self):
        pending = {POLL_NODE: {'label': 'PREVIEWS - PAGE 1/1', 'action': False}}
        with self.assertRaisesRegex(RuntimeError, 'deadline'):
            settle_previews((1, pending, {}), lambda *_: self.fail('expired poll'), timeout=0)
        with self.assertRaisesRegex(RuntimeError, 'uncorrelated'):
            settle_previews((1, pending, {}), lambda *_: (1, pending, {}), delay=0)
        pending[POLL_NODE]['action'] = True
        with self.assertRaisesRegex(RuntimeError, 'actionable'):
            settle_previews((1, pending, {}), lambda *_: self.fail('invalid poll'), delay=0)

    def test_real_depth_and_preview(self):
        revision, nodes = decode(io.BytesIO(HEAD.pack(b'WYS1',4,1)+valid_node(iw=2,ih=3)))
        self.assertEqual(revision,4)
        self.assertEqual(nodes[1]['depth'],20)
        self.assertEqual(len(nodes[1]['image'][2]),24)

    def test_invalid_scenes_rejected(self):
        for payload, count in [(valid_node()+valid_node(),2),(valid_node(w=999),1),(valid_node(yaw=25),1),(valid_node(iw=257,ih=1),1),(valid_node()[:-1],1)]:
            with self.subTest(count=count, length=len(payload)), self.assertRaises(ValueError):
                decode(io.BytesIO(HEAD.pack(b'WYS1',1,count)+payload))

    def test_nested_scene_and_composed_corner_oracle(self):
        data=scene2([group(10,translation=(10,0,0)),group(20,10,translation=(0,0,30))],[node2(parent=20)])
        revision,nodes,groups=decode(data,with_groups=True)
        self.assertEqual(revision,1)
        self.assertEqual(nodes[1]['parent'],20)
        corners=placed_corners(groups,20,(100,100,100,100),20,0,0)
        self.assertAlmostEqual(min(p[2] for p in corners),30)
        self.assertAlmostEqual(min(p[0] for p in corners),-390)

    def test_bad_group_graph_or_world_bounds_rejected(self):
        cases=[([group(10,20),group(20,10)],[node2(parent=10)]),
               ([group(10),group(10)],[node2(parent=10)]),
               ([group(10)],[node2(id_=10)]),
               ([],[node2(parent=10)]),
               ([group(10,translation=(0,0,-25))],[node2(parent=10)]),
               ([group(10,translation=(0,0,129))],[node2(parent=10)]),
               ([group(i,i-1) for i in range(1,6)],[node2(parent=5)])]
        for groups,nodes in cases:
            with self.subTest(groups=len(groups)), self.assertRaises(ValueError):
                decode(scene2(groups,nodes))

    def test_mediaslide_nested_cards_enclosed_for_every_selection(self):
        # Independent bound oracle over the layout's six visible positions.
        for mode in ('thumbnails','slide'):
            for selection in range(6):
                for tilt in (False,True):
                    pitched = tilt and mode == 'slide'
                    groups = {1000:(0,(500,418 if mode=='slide' else 295,35),(0,0,12 if pitched else 0),(0,12 if pitched else 0,0),1)}
                    for i in range(6):
                        chosen = i==selection
                        if mode=='slide':
                            rect=(10+i*165,370,155,96)
                            depth=38 if chosen else 18
                            elevation=3 if chosen else 25
                            yaw=0 if chosen else (15 if selection>i else -15)
                        else:
                            rect=(10+i%3*330,130+i//3*170,320,160)
                            depth=45 if chosen else 25
                            elevation,yaw=3,0
                        x,y,w,h=rect
                        groups[1100+i]=(1000,(x+w//2,y+h//2,25),(0,0,24 if chosen else 0),(0,-6 if chosen else 0,0),2)
                        corners=placed_corners(groups,1100+i,rect,depth,elevation,yaw)
                        self.assertTrue(all(-500.001<=x<=500.001 and -280.001<=y<=280.001 and -.001<=z<=180.001 for x,y,z in corners), (mode,selection,tilt,i,corners))

    def test_mediaslide_fractional_local_poses_are_enclosed(self):
        # Independently sample group-local interpolation, not just endpoints.
        def geometry(mode, selection, tilt):
            groups = {1000:(0,(500,418 if mode=='slide' else 295,35),(0,0,12 if tilt else 0),(0,12 if tilt else 0,0),1)}
            leaves = {}
            for i in range(6):
                chosen = i == selection
                if mode == 'slide':
                    rect = (10+i*165,370,155,96)
                    depth, elevation = (38,3) if chosen else (18,25)
                    yaw = 0 if chosen else (15 if selection>i else -15)
                else:
                    rect = (10+i%3*330,130+i//3*170,320,160)
                    depth, elevation, yaw = (45 if chosen else 25),3,0
                x,y,w,h = rect
                groups[1100+i] = (1000,(x+w//2,y+h//2,25),(0,0,24 if chosen else 0),(0,-6 if chosen else 0,0),2)
                leaves[i] = rect,(depth,elevation,yaw)
            return groups, leaves
        for mode in ('slide','thumbnails'):
            tilts = (False,True) if mode == 'slide' else (False,)
            for first in range(6):
                for second in range(6):
                    for ta in tilts:
                        for tb in tilts:
                            ga,la = geometry(mode,first,ta)
                            gb,lb = geometry(mode,second,tb)
                            for frame in range(21):
                                t = frame/20
                                mix = lambda a,b: tuple(x+(y-x)*t for x,y in zip(a,b))
                                groups = {k:(g[0],g[1],mix(g[2],gb[k][2]),mix(g[3],gb[k][3]),g[4]) for k,g in ga.items()}
                                for i,(rect,local) in la.items():
                                    corners = placed_corners(groups,1100+i,rect,*mix(local,lb[i][1]))
                                    self.assertTrue(all(-500.001<=x<=500.001 and -280.001<=y<=280.001 and -.001<=z<=180.001 for x,y,z in corners), (mode,first,second,ta,tb,frame,i))

    def test_fixture_has_real_png(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp)/'root'
            fixture(root)
            self.assertTrue((root/'01.png').read_bytes().startswith(b'\x89PNG\r\n\x1a\n'))
            self.assertTrue((root/'Album'/'inside.txt').is_file())
