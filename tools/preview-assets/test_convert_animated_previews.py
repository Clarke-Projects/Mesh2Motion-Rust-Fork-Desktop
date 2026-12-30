"""Tiny synthetic tests: no bundled MP4 conversion or app/GPU access."""

import json
import unittest
from fractions import Fraction
from pathlib import Path
from unittest.mock import patch

from convert_animated_previews import (
    encode_animation,
    frame_milliseconds,
    parse_webp,
    probe,
    verify_animation,
)
from PIL import Image


class AnimatedPreviewTests(unittest.TestCase):
    def test_exact_cumulative_24fps_timing(self):
        delay, error = frame_milliseconds(list(range(42)), Fraction(1, 24))
        self.assertEqual(len(delay), 41)
        self.assertEqual(delay[:6], [42, 41, 42, 42, 41, 42])
        self.assertEqual(sum(delay), 1708)
        self.assertLessEqual(error, Fraction(1, 2))
        for boundaries in ([0, 0, 1], [1, 2, 3], [0, 2, 1]):
            with self.assertRaises(ValueError):
                frame_milliseconds(boundaries, Fraction(1, 24))
        with self.assertRaises(ValueError):
            frame_milliseconds([0, 1, 2], Fraction(1, 100000))

    def test_identical_frame_odd_crop_and_exact_rgb_timing(self):
        a = Image.new("RGB", (6, 8), (17, 33, 99))
        b = a.copy()
        b.putpixel((3, 5), (250, 1, 19))
        c = b.copy()
        c.putpixel((0, 0), (12, 14, 16))
        frames = [a.tobytes(), a.tobytes(), b.tobytes(), c.tobytes()]
        delays, _ = frame_milliseconds([0, 1, 2, 3, 4], Fraction(1, 24))
        data = encode_animation(frames, delays, 6, 8)
        self.assertEqual(data, encode_animation(frames, delays, 6, 8))
        proof = verify_animation(data, frames, delays, 6, 8)
        self.assertEqual(proof["frame_count"], 4)
        self.assertEqual(proof["frame_sha256"][0], proof["frame_sha256"][1])
        self.assertNotEqual(proof["frame_sha256"][1], proof["frame_sha256"][2])
        rows = parse_webp(data)
        self.assertEqual([tag for tag, _ in rows], [b"VP8X", b"ANIM"] + [b"ANMF"] * 4)
        unchanged = rows[3][1]
        self.assertEqual(unchanged[:12], b"\0" * 12)  # explicit 1x1 duplicate
        changed = rows[4][1]
        self.assertEqual(int.from_bytes(changed[:3], "little"), 1)  # x=2
        self.assertEqual(int.from_bytes(changed[3:6], "little"), 2)  # y=4
        with self.assertRaises(ValueError):
            verify_animation(data, frames, [d + 1 for d in delays], 6, 8)
        broken = bytearray(data)
        broken[4] ^= 1
        with self.assertRaises(ValueError):
            parse_webp(bytes(broken))

    def test_any_audio_or_extra_stream_refused_before_frame_decode(self):
        for codec in ("audio", "data", "subtitle", "video"):
            evidence = {"streams": [{"codec_type": "video"}, {"codec_type": codec}]}
            with (
                patch(
                    "convert_animated_previews.run_bounded",
                    return_value=json.dumps(evidence).encode(),
                ),
                self.assertRaisesRegex(ValueError, "exactly one silent video stream"),
            ):
                probe(Path("test.mp4"))


if __name__ == "__main__":
    unittest.main()
