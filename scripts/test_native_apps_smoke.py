"""Independent protocol verifier fixtures. No Rust or graphical device needed."""
import struct
import unittest

from native_apps_smoke import ENVELOPE, HEADER, WIDTH, HEIGHT, command, configure, frames, pixel, metadata_bytes, DEFAULT_METADATA


def packet(seq, kind, w, h, rect, data, surface=1, opened=0, metadata='auto', event=False):
    if metadata == 'auto':
        metadata = DEFAULT_METADATA if kind == 128 else None
    return ENVELOPE.pack(b'WYE7' if event else b'WYM7', surface, opened) + metadata_bytes(metadata) + HEADER.pack(b'WYAP', 4, kind, 0, seq, w, h, *rect, len(data)) + data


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
            with self.subTest(bad=bad[:ENVELOPE.size + HEADER.size]):
                with self.assertRaises(RuntimeError):
                    list(frames(self.full + bad, [configure(1), command(2, 1)]))
        with self.assertRaises(RuntimeError):
            list(frames(self.full, [command(1, 1)]))
        with self.assertRaises(RuntimeError):
            list(frames(self.full + b'x', [configure(1)]))
        header_offset = ENVELOPE.size + len(metadata_bytes(DEFAULT_METADATA))
        huge = bytearray(self.full[:header_offset + HEADER.size])
        struct.pack_into('<I', huge, header_offset + 36, 0xffffffff)
        with self.assertRaises(RuntimeError):
            list(frames(huge, [configure(1)]))

    def test_surface_lifecycle_and_cross_surface_rejection(self):
        def ack(seq, surface=1, opened=0):
            return packet(seq, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'', surface, opened)
        aux = packet(3, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), bytes([7, 8, 9, 255]) * (WIDTH * HEIGHT), 2)
        inputs = [configure(1), command(2, 4, 1, 1), configure(3, surface=2),
                  command(4, 1), command(5, 7, surface=2), command(6, 4, 1, 1)]
        wire = self.full + ack(2, opened=2) + aux + ack(4) + ack(5, surface=2) + ack(6, opened=3)
        result = list(frames(wire, inputs))
        self.assertEqual(result[0][0], result[3][0])
        self.assertEqual(pixel(result[2][0], 0, 0), (7, 8, 9, 255))
        self.assertEqual(result[4][0], b'')
        self.assertEqual(result[5][1]['opened'], 3)
        with self.assertRaises(RuntimeError):
            list(frames(wire, inputs, allow_auxiliary=False))
        with self.assertRaises(RuntimeError):
            list(frames(wire[:-ENVELOPE.size-1-HEADER.size] + ack(6, opened=2), inputs))
        with self.assertRaises(RuntimeError):
            list(frames(self.full + ack(2, surface=2), [configure(1), command(2, 1)]))

    def test_multiple_live_surfaces_and_capacity(self):
        def ack(seq, surface=1, opened=0):
            return packet(seq, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'', surface, opened)
        inputs = [configure(1)]
        replies = [self.full]
        for target in range(2, 6):
            seq = len(inputs) + 1
            inputs.extend([command(seq, 4, 1, 1), configure(seq + 1, surface=target)])
            replies.extend([ack(seq, opened=target), packet(seq + 1, 128, WIDTH, HEIGHT,
                           (0, 0, WIDTH, HEIGHT), bytes([target, 0, 0, 255]) * (WIDTH * HEIGHT), target)])
        seq = len(inputs) + 1
        with self.assertRaises(RuntimeError):
            list(frames(b''.join(replies) + ack(seq, opened=6), inputs + [command(seq, 4, 1, 1)]))
        inputs.extend([command(seq, 7, surface=3), command(seq + 1, 4, 1, 1, surface=2), configure(seq + 2, surface=6)])
        replies.extend([ack(seq, surface=3), ack(seq + 1, surface=2, opened=6),
                        packet(seq + 2, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), bytes(WIDTH * HEIGHT * 4), 6)])
        decoded = list(frames(b''.join(replies), inputs))
        self.assertEqual(decoded[-2][1]['opened'], 6)
        self.assertEqual(pixel(decoded[-2][0], 0, 0), (2, 0, 0, 255))
        self.assertEqual(decoded[-1][1]['surface'], 6)

    def test_keyboard_announcement_requires_pressed_key_or_text(self):
        ack = packet(2, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'', opened=2)
        for cmd in [command(2, 8, 0x28, 1), command(2, 9, ord('h'))]:
            self.assertEqual(list(frames(self.full + ack, [configure(1), cmd]))[-1][1]['opened'], 2)
        for cmd in [command(2, 8, 0x28, 0), command(2, 10, 0, -120), command(2, 11, 1)]:
            with self.assertRaises(RuntimeError):
                list(frames(self.full + ack, [configure(1), cmd]))

    def test_metadata_bounds_and_immutable_per_surface(self):
        full = lambda seq, meta: packet(seq, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), bytes(WIDTH * HEIGHT * 4), metadata=meta)
        self.assertEqual(list(frames(self.full, [configure(1)]))[0][1]['metadata'], DEFAULT_METADATA)
        for invalid in (None, dict(DEFAULT_METADATA, title='A' * 21),
                        dict(DEFAULT_METADATA, title='bad\ntitle'),
                        dict(DEFAULT_METADATA, limits=[90, 80, 55, 155]),
                        dict(DEFAULT_METADATA, limits=[74, 155, 55, 155])):
            with self.subTest(invalid=invalid):
                with self.assertRaises(RuntimeError):
                    list(frames(full(1, invalid), [configure(1)]))
        with self.assertRaises(RuntimeError):
            list(frames(self.full + full(2, dict(DEFAULT_METADATA, title='Different')), [configure(1), configure(2)]))
        with self.assertRaises(RuntimeError):
            list(frames(self.full + packet(2, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'', metadata=DEFAULT_METADATA), [configure(1), command(2, 1)]))

    def test_nested_surface_must_retire_children_first(self):
        def ack(seq, surface=1, opened=0):
            return packet(seq, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'', surface, opened)
        def full(seq, surface):
            return packet(seq, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), bytes(WIDTH * HEIGHT * 4), surface)
        inputs = [configure(1), command(2, 5, 1, 1), configure(3, surface=2),
                  command(4, 5, 1, 1, surface=2), configure(5, surface=3)]
        wire = self.full + ack(2, opened=2) + full(3, 2) + ack(4, 2, opened=3) + full(5, 3)
        self.assertEqual(list(frames(wire, inputs))[-1][1]['parent'], 2)
        with self.assertRaises(RuntimeError):
            list(frames(wire + ack(6, 2), inputs + [command(6, 7, surface=2)]))
        decoded = list(frames(wire + ack(6, 3) + ack(7, 2), inputs + [command(6, 7, surface=3), command(7, 7, surface=2)]))
        self.assertTrue(decoded[-1][1]['closed'])

    def test_resync_is_full_current_raster_without_metadata(self):
        damage = packet(1, 129, WIDTH, HEIGHT, (0, 0, 1, 1), bytes([9, 8, 7, 255]), event=True)
        pixels = bytes([9, 8, 7, 255]) + bytes(WIDTH * HEIGHT * 4 - 4)
        full = packet(2, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), pixels, metadata=None)
        next_delta = packet(2, 129, WIDTH, HEIGHT, (1, 0, 1, 1), bytes([1, 2, 3, 255]), event=True)
        inputs = [configure(1), command(2, 12)]
        wire = self.full + damage
        records = list(frames(wire + full + next_delta, inputs))
        self.assertEqual(records[1][0], records[2][0])
        self.assertEqual(pixel(records[3][0], 1, 0), (1, 2, 3, 255))
        for bad in (packet(2, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b''),
                    packet(2, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), bytes(WIDTH * HEIGHT * 4), metadata=None),
                    packet(2, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), pixels, metadata=DEFAULT_METADATA),
                    packet(2, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), pixels, opened=2, metadata=None)):
            with self.assertRaises(RuntimeError):
                list(frames(wire + bad, inputs))
        with self.assertRaises(RuntimeError):
            list(frames(packet(1, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), pixels, metadata=None), [command(1, 12)]))

    def test_events_have_independent_sequence_and_share_baseline(self):
        delta = packet(1, 129, WIDTH, HEIGHT, (7, 8, 1, 1), bytes([1, 2, 3, 255]), event=True)
        ack = packet(2, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'')
        announced = packet(2, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'', opened=2, event=True)
        configured = packet(3, 128, WIDTH, HEIGHT, (0, 0, WIDTH, HEIGHT), bytes(WIDTH * HEIGHT * 4), surface=2)
        records = list(frames(self.full + delta + ack + announced + configured,
                              [configure(1), command(2, 1), configure(3, surface=2)]))
        self.assertTrue(records[1][1]['event'])
        self.assertFalse(records[2][1]['event'])
        self.assertEqual(pixel(records[2][0], 7, 8), (1, 2, 3, 255))
        self.assertEqual(records[3][1]['opened'], 2)
        for wire in [delta + self.full, self.full + delta + delta, self.full + announced,
                     self.full + packet(1, 130, WIDTH, HEIGHT, (0, 0, 0, 0), b'', event=True),
                     self.full + packet(1, 129, WIDTH, HEIGHT, (7, 8, 1, 1), bytes(4), surface=2, event=True)]:
            with self.assertRaises(RuntimeError):
                list(frames(wire, [configure(1)]))



if __name__ == '__main__':
    unittest.main()
