"""Independent protocol verifier fixtures. No Rust or graphical device needed."""
import struct
import unittest

from native_apps_smoke import HEADER, WIDTH, HEIGHT, command, configure, frames, pixel


def packet(seq, kind, w, h, rect, data):
    return HEADER.pack(b'WYAP', 2, kind, 0, seq, w, h, *rect, len(data)) + data


class NativeSurfaceTests(unittest.TestCase):
    def setUp(self):
        self.full = packet(1, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), bytes(WIDTH * HEIGHT * 4))

    def test_delta_reconstruction_and_noop(self):
        delta = packet(2, 129, WIDTH, HEIGHT, (7, 8, 2, 2), bytes([5, 6, 7, 255]) * 4)
        no_change = packet(3, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'')
        results = list(frames(self.full + delta + no_change, [configure(1), command(2, 1), command(3, 1)]))
        self.assertEqual(pixel(results[1][0], 8, 9), (5, 6, 7, 255))
        self.assertEqual(pixel(results[1][0], 9, 9), (0, 0, 0, 0))
        self.assertEqual(results[1][0], results[2][0])
        self.assertEqual(results[2][1]['payloadBytes'], 0)

    def test_configuration_replaces_baseline(self):
        w, h = WIDTH * 2, HEIGHT * 2
        high = packet(2, 128, w, h, (0, 0, w, h), bytes([1, 2, 3, 255]) * (w * h))
        results = list(frames(self.full + high, [configure(1), configure(2, 2)]))
        self.assertEqual(results[1][1]['size'], [960, 560])
        self.assertEqual(pixel(results[1][0], 479, 279, 2), (1, 2, 3, 255))
        with self.assertRaises(RuntimeError):
            list(frames(self.full + high, [configure(1), command(2, 1)]))

    def test_invalid_rect_size_and_missing_baseline(self):
        malformed = [packet(2, 129, WIDTH, HEIGHT, (WIDTH - 1, 0, 2, 1), bytes(8)),
                     packet(2, 129, WIDTH, HEIGHT, (1, 1, 1, 1), bytes(3)),
                     packet(2, 130, WIDTH, HEIGHT, (0, 0, 1, 0), b''),
                     packet(2, 129, WIDTH, HEIGHT, (0, 0, 1, 1), bytes(4))[:-1]]
        for bad in malformed:
            with self.subTest(bad=bad[:HEADER.size]):
                with self.assertRaises(RuntimeError):
                    list(frames(self.full + bad, [configure(1), command(2, 1)]))
        with self.assertRaises(RuntimeError):
            list(frames(self.full, [command(1, 1)]))
        with self.assertRaises(RuntimeError):
            list(frames(self.full + b'x', [configure(1)]))
        huge = bytearray(self.full[:HEADER.size])
        struct.pack_into('<I', huge, 36, 0xffffffff)
        with self.assertRaises(RuntimeError):
            list(frames(huge, [configure(1)]))


if __name__ == '__main__':
    unittest.main()
