"""Exercise private framing without requiring a real OS thumbnail cache."""
import io
import struct
import unittest
from bridge import serve
from PIL import Image


def request(path):
    raw = path.encode('utf-8')
    return struct.pack('<I', len(raw)) + raw


class BridgeTests(unittest.TestCase):
    def test_multiple_requests_and_non_ascii(self):
        seen = []
        def lookup(path, size):
            seen.append((path, size))
            if path == 'hit ü.png':
                return Image.new('RGB', (512, 128), (10, 20, 30))
            if path == 'error':
                raise RuntimeError('backend error')
            return None
        sink = io.BytesIO()
        serve(io.BytesIO(b''.join(map(request, ['hit ü.png', 'miss', 'error']))), sink, lookup)
        data = sink.getvalue()
        self.assertEqual(seen, [(p, (256, 256)) for p in ['hit ü.png', 'miss', 'error']])
        self.assertEqual(struct.unpack('<HH', data[:4]), (256, 64))
        self.assertEqual(data[4:8], bytes([10, 20, 30, 255]))
        self.assertEqual(len(data), 4 + 256 * 64 * 4 + 8)
        self.assertEqual(data[-8:], b'\0' * 8)

    def test_larger_cache_only_request(self):
        seen = []
        def lookup(path, size):
            seen.append((path, size))
            return Image.new('RGBA', (1024, 512))
        sink = io.BytesIO()
        serve(io.BytesIO(request('photo.png')), sink, lookup, 768)
        self.assertEqual(seen, [('photo.png', (768, 768))])
        self.assertEqual(struct.unpack('<HH', sink.getvalue()[:4]), (768, 384))
        self.assertEqual(len(sink.getvalue()), 4 + 768 * 384 * 4)
        with self.assertRaises(ValueError):
            serve(io.BytesIO(), io.BytesIO(), lookup, 1024)

    def test_truncated_request_never_calls_lookup(self):
        packet = request('a.png')
        for n in range(len(packet)):
            with self.subTest(n=n):
                sink = io.BytesIO()
                serve(io.BytesIO(packet[:n]), sink, lambda *_: self.fail('truncated request admitted'))
                self.assertEqual(sink.getvalue(), b'')

    def test_invalid_lengths(self):
        for size in (0, 32769, 2**32 - 1):
            with self.subTest(size=size), self.assertRaises(ValueError):
                serve(io.BytesIO(struct.pack('<I', size)), io.BytesIO(), lambda *_: None)


if __name__ == '__main__':
    unittest.main()
