"""Independent SDR conversion controls and fail-closed partial-stage resume."""

import json
import subprocess
import tempfile
import unittest
from fractions import Fraction
from pathlib import Path
from unittest.mock import patch

from convert_animated_previews import (
    HEIGHT,
    LEGACY_TO_SRGB,
    WIDTH,
    color_policy,
    digest,
    encode_animation,
    frame_milliseconds,
    presentation_intervals,
    verified_resume,
    verify_animation,
)
from PIL import Image

# Independent SMPTE-C/D65 -> BT709/D65 linear RGB matrix derived from
# chromaticities R(.630,.340),G(.310,.595),B(.155,.070), BT709
# R(.640,.330),G(.300,.600),B(.150,.060), D65(.3127,.3290).
MATRIX = (
    (0.93954206, 0.05018136, 0.01027658),
    (0.01777222, 0.96579286, 0.01643491),
    (-0.00162160, -0.00436975, 1.00599135),
)


def expected_srgb(y, u, v):
    y, u, v = (y - 16) / 219, (u - 128) / 224, (v - 128) / 224
    r, b = y + 2 * (1 - 0.299) * v, y + 2 * (1 - 0.114) * u
    g = (y - 0.299 * r - 0.114 * b) / 0.587
    # Display-referred BT.1886 gamma 2.4 EOTF, not inverse camera OETF.
    linear = [max(x, 0) ** 2.4 for x in (r, g, b)]
    transformed = [
        sum(a * b for a, b in zip(row, linear, strict=True)) for row in MATRIX
    ]
    encoded = [
        12.92 * x if x <= 0.0031308 else 1.055 * x ** (1 / 2.4) - 0.055
        for x in transformed
    ]
    return [round(max(0, min(1, x)) * 255) for x in encoded]


def legacy_stream():
    return {
        "codec_name": "h264",
        "pix_fmt": "yuv420p",
        "color_range": "tv",
        "color_space": "smpte170m",
        "color_primaries": "smpte170m",
        "color_transfer": "smpte170m",
        "chroma_location": "left",
        "sample_aspect_ratio": "1:1",
        "field_order": "progressive",
    }


class LegacyColorResumeTests(unittest.TestCase):
    def test_exact_metadata_classes_and_unknown_refusal(self):
        legacy = legacy_stream()
        self.assertEqual(
            color_policy(legacy), ("smpte170m-bt1886-to-srgb/v1", LEGACY_TO_SRGB)
        )
        for field in (
            "chroma_location",
            "color_transfer",
            "color_range",
            "color_primaries",
            "color_space",
            "pix_fmt",
            "sample_aspect_ratio",
            "field_order",
        ):
            with self.assertRaises(ValueError):
                color_policy({**legacy, field: "unknown"})

    def test_real_zscale_display_referred_uniform_controls(self):
        args = [
            "ffmpeg",
            "-v",
            "error",
            "-nostdin",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "yuv420p",
            "-s",
            "2x2",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-vf",
            LEGACY_TO_SRGB,
            "-pix_fmt",
            "rgb24",
            "-threads",
            "1",
            "-f",
            "rawvideo",
            "pipe:1",
        ]
        largest = 0
        for y, u, v in [
            (16, 128, 128),
            (235, 128, 128),
            (126, 128, 128),
            (100, 90, 160),
            (160, 160, 90),
            (190, 110, 110),
            (75, 150, 150),
            (128, 128, 170),
        ]:
            raw = subprocess.run(
                args,
                input=bytes([y] * 4 + [u, v]),
                check=True,
                capture_output=True,
                timeout=10,
            ).stdout
            self.assertEqual(len(raw), 12)
            expected = expected_srgb(y, u, v) * 4
            error = max(abs(a - b) for a, b in zip(raw, expected, strict=True))
            largest = max(largest, error)
            self.assertLessEqual(error, 1)
        self.assertEqual(expected_srgb(126, 128, 128), [121] * 3)
        self.assertLessEqual(largest, 1)

    def test_exact_positive_presentation_gap_independent_of_color_and_rate(self):
        time_base = Fraction(1, 30000)
        frames = [{"pts": 0, "duration": 999}, {"pts": 1047, "duration": 999}]
        packets = [
            {"codec_type": "video", "pts": 1047, "duration": 999},
            {"codec_type": "video", "pts": 0, "duration": 999},
        ]
        self.assertEqual(
            presentation_intervals(frames, packets, [0, 1047, 2046], time_base),
            ([999, 999], [48, 0]),
        )
        with self.assertRaisesRegex(
            ValueError, "unqualified presentation endpoint gap"
        ):
            presentation_intervals(frames, packets, [0, 1047, 2047], time_base)
        # Actual modern-color Human Salute has a larger positive VFR gap:
        # adjacent presentation PTS are authoritative; no arbitrary cap.
        large_frames = [{"pts": 0, "duration": 999}, {"pts": 1555, "duration": 999}]
        large_packets = [
            {"codec_type": "video", "pts": 1555, "duration": 999},
            packets[1],
        ]
        self.assertEqual(
            presentation_intervals(
                large_frames, large_packets, [0, 1555, 2554], time_base
            ),
            ([999, 999], [556, 0]),
        )
        bad = [{"pts": 0, "duration": 1048}, frames[1]]
        with self.assertRaisesRegex(ValueError, "overlapping"):
            presentation_intervals(
                bad,
                [packets[0], {"codec_type": "video", "pts": 0, "duration": 1048}],
                [0, 1047, 2046],
                time_base,
            )

    def test_resume_revalidates_exact_receipt_and_rejects_orphan_or_tampered_output(
        self,
    ):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            original = root / "original"
            original.mkdir()
            stage = root / "stage"
            stage.mkdir(mode=0o700)
            (stage / "rig").mkdir(mode=0o700)
            key = "rig/sample.mp4"
            target = stage / "rig/sample.anim.webp"
            source = original / "sample.mp4"
            poster = original / "sample.webp"
            source.write_bytes(b"synthetic snapshot")
            poster.write_bytes(b"synthetic poster")
            time_base = Fraction(1, 30000)
            bounds = [0, 999, 1992]
            delays, error = frame_milliseconds(bounds, time_base)
            frame = Image.new("RGB", (WIDTH, HEIGHT), (23, 45, 67)).tobytes()
            frames = [frame, frame]
            encoded = encode_animation(frames, delays)
            target.write_bytes(encoded)
            record = {
                "source": key,
                "output": "rig/sample.anim.webp",
                "source_sha256": digest(source.read_bytes()),
                "source_bytes": source.stat().st_size,
                "poster_sha256": digest(poster.read_bytes()),
                "output_sha256": digest(encoded),
                "output_bytes": len(encoded),
                "source_audio_streams": 0,
                "source_codec": "h264",
                "width": WIDTH,
                "height": HEIGHT,
                "source_color_policy": "smpte170m-bt1886-to-srgb/v1",
                "source_time_base": str(time_base),
                "source_boundaries_ticks": bounds,
                "source_duration_seconds": str(bounds[-1] * time_base),
                "webp_frame_durations_ms": delays,
                "max_boundary_quantization_ms": str(error),
                **verify_animation(encoded, frames, delays),
            }
            (stage / "verified.ndjson").write_text(json.dumps(record) + "\n")
            with patch(
                "convert_animated_previews.probe",
                return_value=(
                    time_base,
                    bounds,
                    delays,
                    error,
                    {
                        **legacy_stream(),
                        "qualified_packet_duration_ticks": [999, 993],
                        "qualified_display_hold_gap_ticks": [0, 0],
                    },
                ),
            ):
                self.assertEqual(
                    verified_resume(stage, [key], {key: (source, poster)}), [record]
                )
                orphan = stage / "rig/orphan.anim.webp"
                orphan.write_bytes(encoded)
                with self.assertRaisesRegex(ValueError, "unreceipted staged file"):
                    verified_resume(stage, [key], {key: (source, poster)})
                orphan.unlink()
                target.write_bytes(encoded + b"x")
                with self.assertRaisesRegex(ValueError, "hash mismatch"):
                    verified_resume(stage, [key], {key: (source, poster)})


if __name__ == "__main__":
    unittest.main()
