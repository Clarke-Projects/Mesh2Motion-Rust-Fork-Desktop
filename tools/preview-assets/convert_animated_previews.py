#!/usr/bin/env python3
"""Deterministic CPU-only lossless animated WebP candidate for bundled previews.

No app assets overwritten: all outputs go under an exclusive NEW staging dir.
Exact MP4 bytes, poster and frame PTS retained in receipt. WebP duration ticks
are integer milliseconds; source timing is retained as rational ticks with
bounded nearest-millisecond cumulative quantization. No audio accepted.
"""

import argparse
import hashlib
import io
import itertools
import json
import os
import resource
import stat
import struct
import subprocess
import tempfile
from fractions import Fraction
from pathlib import Path

from PIL import Image, ImageChops, features

PROJECT = Path(__file__).resolve().parents[2]
SOURCE_ROOT = PROJECT / "native-assets/animpreviews"
WIDTH, HEIGHT = 100, 120
MAX_SOURCE = 4 * 1024 * 1024
MAX_OUTPUT = 32 * 1024 * 1024
MAX_FRAMES = 1200
MAX_PROBE = 4 * 1024 * 1024
MAX_MANIFEST = 32 * 1024 * 1024


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def read_regular(path, limit):
    require(path.parent.resolve(strict=True) == path.parent, "symlink parent")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    with os.fdopen(fd, "rb") as file:
        info = os.fstat(file.fileno())
        require(
            stat.S_ISREG(info.st_mode) and 0 < info.st_size <= limit, "file size/type"
        )
        data = file.read(limit + 1)
    require(len(data) == info.st_size <= limit, "source changed or too large")
    return data


def inventory():
    require(SOURCE_ROOT.resolve(strict=True) == SOURCE_ROOT, "source root symlink")
    rows = {}
    for folder in sorted(SOURCE_ROOT.iterdir()):
        require(
            folder.is_dir() and not folder.is_symlink(), "unexpected asset root entry"
        )
        mp4 = set()
        posters = set()
        for path in folder.iterdir():
            require(path.is_file() and not path.is_symlink(), "unexpected asset entry")
            if path.suffix == ".mp4":
                mp4.add(path.stem)
            elif path.suffix == ".webp" and not path.name.endswith(".anim.webp"):
                posters.add(path.stem)
            else:
                raise ValueError(f"unexpected file: {path.relative_to(SOURCE_ROOT)}")
        require(mp4 == posters, f"poster pairing mismatch: {folder.name}")
        for stem in sorted(mp4):
            source = folder / (stem + ".mp4")
            key = source.relative_to(SOURCE_ROOT).as_posix()
            rows[key] = (source, folder / (stem + ".webp"))
    require(bool(rows), "no bundled previews")
    return rows


def rounded_positive(value):
    require(value >= 0, "negative time")
    # Exact half-up, no floating-point drift, no independent frame rounding.
    return (2 * value.numerator + value.denominator) // (2 * value.denominator)


def frame_milliseconds(boundaries, time_base):
    require(len(boundaries) >= 3 and boundaries[0] == 0, "not animated")
    require(all(b > a for a, b in itertools.pairwise(boundaries)), "nonincreasing PTS")
    rational_ms = [tick * time_base * 1000 for tick in boundaries]
    quantized = [rounded_positive(x) for x in rational_ms]
    error = max(
        abs(Fraction(x) - y) for x, y in zip(quantized, rational_ms, strict=True)
    )
    require(error <= Fraction(1, 2), "unrepresentable timing")
    durations = [b - a for a, b in itertools.pairwise(quantized)]
    require(all(0 < ms < (1 << 24) for ms in durations), "invalid WebP delay")
    return durations, error


def run_bounded(args, source_dir, limit, timeout):
    # The converter runs single-threaded and source_dir is private. Per-child
    # RLIMIT_FSIZE prevents malformed input writing unbounded probe/decode
    # output. No user-manager or process-global limits are changed.
    def cap_output():
        resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))

    with (
        tempfile.TemporaryFile(dir=source_dir) as stdout,
        tempfile.TemporaryFile(dir=source_dir) as stderr,
    ):
        subprocess.run(
            args,
            check=True,
            stdout=stdout,
            stderr=stderr,
            timeout=timeout,
            preexec_fn=cap_output,
        )
        stdout.seek(0)
        data = stdout.read(limit + 1)
    require(len(data) <= limit, "subprocess output limit")
    return data


# Explicitly qualified legacy display transform (SDR BT.1886 gamma 2.4,
# SMPTE-C/D65 primaries to BT709/sRGB; independently checked uniform YUV math).
LEGACY_TO_SRGB = "zscale=matrixin=smpte170m:primariesin=smpte170m:transferin=smpte170m:rangein=limited:chromalin=left:matrix=gbr:primaries=bt709:transfer=iec61966-2-1:range=full:dither=none:filter=bilinear,format=gbrp"
COLOR_FIELDS = (
    "pix_fmt",
    "color_range",
    "color_space",
    "color_primaries",
    "color_transfer",
    "chroma_location",
)


def color_policy(stream):
    fields = tuple(stream.get(k) for k in COLOR_FIELDS)
    if fields[:5] == ("yuvj420p", "pc", "bt709", "bt709", "iec61966-2-1"):
        return "native-srgb-decoded-rgb/v1", None
    if (
        fields == ("yuv420p", "tv", "smpte170m", "smpte170m", "smpte170m", "left")
        and stream.get("sample_aspect_ratio") == "1:1"
        and stream.get("field_order") == "progressive"
    ):
        return "smpte170m-bt1886-to-srgb/v1", LEGACY_TO_SRGB
    raise ValueError(f"unqualified color metadata: {fields!r}")


def presentation_intervals(frames, packets, boundaries, time_base):
    # MP4 packets and decoded presentation frames must bind one-to-one by
    # exact PTS, not by decode order. For any explicitly verified positive
    # interior gap, hold the displayed frame to the next actual PTS and
    # retain original packet duration and gap evidence. Color metadata is
    # independent of presentation timing; no arbitrary threshold. No
    # overlap or final duration gap is admitted by this initial policy.
    require(time_base > 0, "invalid packet time base")
    require(len(packets) == len(frames), "packet/frame count mismatch")
    by_pts = {}
    for packet in packets:
        require(packet.get("codec_type") == "video", "unexpected packet stream")
        pts = int(packet["pts"])
        duration = int(packet["duration"])
        require(
            pts not in by_pts and duration > 0,
            "invalid/duplicate packet PTS or duration",
        )
        by_pts[pts] = duration
    durations = []
    gaps = []
    for i, frame in enumerate(frames):
        pts = boundaries[i]
        require(int(frame["pts"]) == pts and pts in by_pts, "frame/packet PTS mismatch")
        duration = by_pts.pop(pts)
        for field in ("duration", "pkt_duration"):
            if frame.get(field) not in (None, "N/A"):
                require(
                    int(frame[field]) == duration,
                    "decoded frame/packet duration mismatch",
                )
        gap = boundaries[i + 1] - pts - duration
        require(gap >= 0, "overlapping presentation packet; unsupported")
        if gap:
            require(i + 1 < len(frames), "unqualified presentation endpoint gap")
        durations.append(duration)
        gaps.append(gap)
    require(not by_pts, "unbound packet PTS")
    return durations, gaps


def probe(source):
    data = run_bounded(
        [
            "ffprobe",
            "-v",
            "error",
            "-threads",
            "1",
            "-show_streams",
            "-show_frames",
            "-show_packets",
            "-show_format",
            "-of",
            "json",
            str(source),
        ],
        source.parent,
        MAX_PROBE,
        30,
    )
    require(len(data) <= MAX_PROBE, "probe output limit")
    result = json.loads(data)
    streams = result["streams"]
    require(
        len(streams) == 1 and streams[0]["codec_type"] == "video",
        "not exactly one silent video stream",
    )
    stream = streams[0]
    require(
        stream["codec_name"] == "h264"
        and (stream["width"], stream["height"]) == (WIDTH, HEIGHT),
        "unqualified format/dimensions",
    )
    color_policy(stream)
    require(
        not stream.get("side_data_list") and "rotate" not in stream.get("tags", {}),
        "unsupported display transform",
    )
    time_base = Fraction(stream["time_base"])
    require(
        time_base > 0 and int(stream["start_pts"]) == 0, "unsupported time base/start"
    )
    end = int(stream["duration_ts"])
    entries = result["packets_and_frames"]
    frames = [row for row in entries if row.get("type") == "frame"]
    packets = [row for row in entries if row.get("type") == "packet"]
    require(
        len(frames) + len(packets) == len(entries), "unqualified packet/frame probe row"
    )
    require(2 <= len(frames) <= MAX_FRAMES, "frame count limit")
    if stream.get("nb_frames") not in (None, "N/A"):
        require(int(stream["nb_frames"]) == len(frames), "frame count mismatch")
    starts = []
    for frame in frames:
        require(
            frame["media_type"] == "video" and frame["stream_index"] == stream["index"],
            "unexpected frame stream",
        )
        require(
            (frame["width"], frame["height"]) == (WIDTH, HEIGHT)
            and not frame.get("interlaced_frame", 0)
            and not frame.get("repeat_pict", 0),
            "unsupported frame geometry",
        )
        for field in COLOR_FIELDS[:5]:
            if field in frame:
                require(
                    frame[field] == stream.get(field), "frame color metadata changes"
                )
        pts = int(frame["pts"])
        require(
            pts == int(frame["best_effort_timestamp"]),
            "unverified presentation timestamp",
        )
        starts.append(pts)
    boundaries = starts + [end]
    durations, error = frame_milliseconds(boundaries, time_base)
    packet_durations, gaps = presentation_intervals(
        frames, packets, boundaries, time_base
    )
    stream["qualified_packet_duration_ticks"] = packet_durations
    stream["qualified_display_hold_gap_ticks"] = gaps
    return time_base, boundaries, durations, error, stream


def decode_rgb(source, count, filter_graph=None):
    stride = WIDTH * HEIGHT * 3
    result = run_bounded(
        [
            "ffmpeg",
            "-v",
            "error",
            "-nostdin",
            "-hwaccel",
            "none",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-i",
            str(source),
            "-map",
            "0:v:0",
            "-an",
            "-sn",
            "-dn",
            "-fps_mode",
            "passthrough",
            *(["-vf", filter_graph] if filter_graph is not None else []),
            "-pix_fmt",
            "rgb24",
            "-threads",
            "1",
            "-f",
            "rawvideo",
            "pipe:1",
        ],
        source.parent,
        (count + 1) * stride,
        60,
    )
    require(len(result) == count * stride, "decoded frame count/size mismatch")
    return [result[i : i + stride] for i in range(0, len(result), stride)]


def u24(value):
    require(0 <= value < 1 << 24, "RIFF 24-bit field overflow")
    return value.to_bytes(3, "little")


def chunk(tag, data):
    require(len(tag) == 4 and len(data) < 1 << 32, "invalid RIFF chunk")
    return (
        tag + struct.pack("<I", len(data)) + data + (b"\x00" if len(data) % 2 else b"")
    )


def parse_chunks(data):
    offset = 0
    rows = []
    while offset < len(data):
        require(offset + 8 <= len(data), "short RIFF chunk header")
        tag, count = struct.unpack_from("<4sI", data, offset)
        end = offset + 8 + count
        require(end + count % 2 <= len(data), "short RIFF chunk")
        require(count % 2 == 0 or data[end] == 0, "nonzero RIFF padding")
        rows.append((tag, data[offset + 8 : end]))
        offset = end + count % 2
    require(offset == len(data), "RIFF trailing bytes")
    return rows


def parse_webp(data):
    require(
        len(data) >= 12 and data[:4] == b"RIFF" and data[8:12] == b"WEBP",
        "invalid WebP container",
    )
    require(struct.unpack_from("<I", data, 4)[0] == len(data) - 8, "RIFF size mismatch")
    return parse_chunks(data[12:])


def lossless_frame(image):
    buffer = io.BytesIO()
    image.save(buffer, "WEBP", lossless=True, quality=100, method=4, exact=True)
    parts = parse_webp(buffer.getvalue())
    require(len(parts) == 1 and parts[0][0] == b"VP8L", "unexpected still WebP chunk")
    return chunk(*parts[0])


def encode_animation(frames, durations, width=WIDTH, height=HEIGHT):
    require(
        len(frames) == len(durations) and 2 <= len(frames) <= MAX_FRAMES,
        "invalid animation frame count",
    )
    require(0 < width <= WIDTH and 0 < height <= HEIGHT, "invalid dimensions")
    # VP8X animation flag; opaque RGB, no ICC/EXIF/XMP or alpha.
    parts = [
        chunk(b"VP8X", b"\x02\0\0\0" + u24(width - 1) + u24(height - 1)),
        chunk(b"ANIM", b"\0\0\0\xff\0\0"),
    ]
    previous = None
    encoded_bytes = sum(map(len, parts))
    for pixels, delay in zip(frames, durations, strict=True):
        require(
            len(pixels) == width * height * 3 and 0 < delay < 1 << 24,
            "invalid RGB frame/delay",
        )
        current = Image.frombytes("RGB", (width, height), pixels)
        if previous is None:
            x, y, right, bottom = 0, 0, width, height
        else:
            # Animated WebP ANMF coordinates must be even. Preserve duplicate
            # frames as explicit identical 1x1 updates, never coalesce duration.
            difference = ImageChops.difference(previous, current).getbbox()
            if difference is None:
                x, y, right, bottom = 0, 0, 1, 1
            else:
                x, y, right, bottom = difference
                x -= x % 2
                y -= y % 2
        cropped = current.crop((x, y, right, bottom))
        # ANMF flags: no blending, no disposal. First frame covers canvas.
        header = (
            u24(x // 2)
            + u24(y // 2)
            + u24(cropped.width - 1)
            + u24(cropped.height - 1)
            + u24(delay)
            + b"\x02"
        )
        part = chunk(b"ANMF", header + lossless_frame(cropped))
        encoded_bytes += len(part)
        require(encoded_bytes + 12 <= MAX_OUTPUT, "animated output limit")
        parts.append(part)
        previous = current
    payload = b"WEBP" + b"".join(parts)
    return b"RIFF" + struct.pack("<I", len(payload)) + payload


def verify_animation(raw, frames, delays, width=WIDTH, height=HEIGHT):
    chunks = parse_webp(raw)
    require(
        chunks[:2]
        == [
            (b"VP8X", b"\x02\0\0\0" + u24(width - 1) + u24(height - 1)),
            (b"ANIM", b"\0\0\0\xff\0\0"),
        ],
        "animation header mismatch",
    )
    require(len(chunks) == len(frames) + 2, "physical frame count mismatch")
    for index, (tag, payload) in enumerate(chunks[2:]):
        require(
            tag == b"ANMF" and len(payload) >= 16 and payload[15] == 2,
            "ANMF header/flags",
        )
        x, y, w, h, delay = [
            int.from_bytes(payload[i : i + 3], "little") for i in range(0, 15, 3)
        ]
        require(
            x * 2 + w + 1 <= width
            and y * 2 + h + 1 <= height
            and delay == delays[index],
            "ANMF bounds/timing",
        )
        require(
            index != 0 or (x, y, w, h) == (0, 0, width - 1, height - 1),
            "first frame canvas mismatch",
        )
        nested = parse_chunks(payload[16:])
        require(len(nested) == 1 and nested[0][0] == b"VP8L", "not lossless frame")
    with Image.open(io.BytesIO(raw)) as image:
        require(
            image.format == "WEBP"
            and image.size == (width, height)
            and image.n_frames == len(frames)
            and image.info.get("loop") == 0,
            "decoder animation mismatch",
        )
        cumulative = 0
        for i, (frame, delay) in enumerate(zip(frames, delays, strict=True)):
            image.seek(i)
            decoded = image.convert("RGB").tobytes()
            require(decoded == frame, f"decoded RGB mismatch frame {i}")
            require(
                image.info.get("duration") == delay
                and image.info.get("timestamp") == cumulative,
                f"decoded timing mismatch frame {i}",
            )
            cumulative += delay
    return {
        "total_duration_ms": sum(delays),
        "frame_count": len(frames),
        "rgb_sha256": digest(b"".join(frames)),
        "frame_sha256": [digest(frame) for frame in frames],
    }


def convert_one(key, source, poster, output_root):
    source_bytes = read_regular(source, MAX_SOURCE)
    poster_bytes = read_regular(poster, MAX_SOURCE)
    # The exact read snapshot is the only input to both CPU decoder tools.
    with tempfile.TemporaryDirectory(prefix="source-", dir=output_root) as tmp:
        snapshot = Path(tmp) / "exact.mp4"
        with snapshot.open("xb") as file:
            file.write(source_bytes)
        time_base, boundaries, delays, error, stream = probe(snapshot)
        policy, filter_graph = color_policy(stream)
        frames = decode_rgb(snapshot, len(delays), filter_graph)
    encoded = encode_animation(frames, delays)
    proof = verify_animation(encoded, frames, delays)
    require(
        read_regular(source, MAX_SOURCE) == source_bytes
        and read_regular(poster, MAX_SOURCE) == poster_bytes,
        "source/poster changed during conversion",
    )
    target = output_root / Path(key).with_suffix(".anim.webp")
    target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with target.open("xb") as file:
        file.write(encoded)
    require(
        read_regular(target, MAX_OUTPUT) == encoded, "staged output readback mismatch"
    )
    return {
        "source": key,
        "source_sha256": digest(source_bytes),
        "source_bytes": len(source_bytes),
        "poster_sha256": digest(poster_bytes),
        "output": target.relative_to(output_root).as_posix(),
        "output_sha256": digest(encoded),
        "output_bytes": len(encoded),
        "width": WIDTH,
        "height": HEIGHT,
        "source_codec": stream["codec_name"],
        "source_color_policy": policy,
        "source_color_metadata": {k: stream.get(k) for k in COLOR_FIELDS},
        "source_audio_streams": 0,
        "source_time_base": str(time_base),
        "source_boundaries_ticks": boundaries,
        "source_packet_duration_ticks": stream["qualified_packet_duration_ticks"],
        "source_display_hold_gap_ticks": stream["qualified_display_hold_gap_ticks"],
        "source_duration_seconds": str(boundaries[-1] * time_base),
        "webp_frame_durations_ms": delays,
        "max_boundary_quantization_ms": str(error),
        **proof,
    }


def verified_resume(output, keys, rows):
    # Resume ONLY this tool's own incomplete, private, exact prefix. Never
    # overwrite an asset, truncate a receipt, or remove an orphan. Re-validate
    # all original/poster/output hashes and every decoded frame hash/timestamp
    # before appending, without expensive re-encoding completed clips.
    require(
        output.resolve(strict=True) == output
        and output.stat().st_uid == os.getuid()
        and stat.S_IMODE(output.stat().st_mode) == 0o700,
        "not private staging directory",
    )
    require(
        not (output / "manifest.json").exists()
        and not (output / "animated-preview-manifest.json").exists(),
        "completed manifest already exists",
    )
    progress = read_regular(output / "verified.ndjson", MAX_MANIFEST)
    require(progress.endswith(b"\n"), "partial receipt line; refuse resume")
    receipt = [json.loads(line) for line in progress.splitlines()]
    require(0 < len(receipt) <= len(keys), "invalid receipt prefix length")
    expected_paths = {"verified.ndjson"}
    for i, row in enumerate(receipt):
        key = keys[i]
        require(row["source"] == key, "receipt is not exact selected prefix")
        source, poster = rows[key]
        expected_output = Path(key).with_suffix(".anim.webp").as_posix()
        require(row["output"] == expected_output, "receipt output path mismatch")
        expected_paths.add(expected_output)
        source_bytes = read_regular(source, MAX_SOURCE)
        poster_bytes = read_regular(poster, MAX_SOURCE)
        raw = read_regular(output / expected_output, MAX_OUTPUT)
        require(
            len(source_bytes) == row["source_bytes"]
            and digest(source_bytes) == row["source_sha256"]
            and digest(poster_bytes) == row["poster_sha256"]
            and len(raw) == row["output_bytes"]
            and digest(raw) == row["output_sha256"],
            "completed source/poster/output hash mismatch",
        )
        require(
            row["source_audio_streams"] == 0
            and row["source_codec"] == "h264"
            and row["width"] == WIDTH
            and row["height"] == HEIGHT,
            "invalid prior stream receipt",
        )
        # Prior v1 rows missing explicit color metadata are exactly the
        # full-range sRGB class that the original probe required. Re-read
        # exact stream metadata on resume; no prior refusal relaxed silently.
        with tempfile.TemporaryDirectory(prefix="resume-source-", dir=output) as tmp:
            snapshot = Path(tmp) / "exact.mp4"
            with snapshot.open("xb") as file:
                file.write(source_bytes)
            time_base, boundaries, delays, error, stream = probe(snapshot)
        policy, _ = color_policy(stream)
        require(
            row.get("source_color_policy", "native-srgb-decoded-rgb/v1") == policy,
            "completed color policy mismatch",
        )
        if "source_color_metadata" in row:
            require(
                row["source_color_metadata"]
                == {k: stream.get(k) for k in COLOR_FIELDS},
                "completed color metadata mismatch",
            )
        require(
            row["source_time_base"] == str(time_base)
            and row["source_boundaries_ticks"] == boundaries
            and row["source_duration_seconds"] == str(boundaries[-1] * time_base)
            and row["webp_frame_durations_ms"] == delays
            and row["max_boundary_quantization_ms"] == str(error),
            "completed source rational timing mismatch",
        )
        packet_durations = stream["qualified_packet_duration_ticks"]
        gaps = stream["qualified_display_hold_gap_ticks"]
        if (
            "source_packet_duration_ticks" in row
            or "source_display_hold_gap_ticks" in row
        ):
            require(
                row.get("source_packet_duration_ticks") == packet_durations
                and row.get("source_display_hold_gap_ticks") == gaps,
                "completed packet/gap timing mismatch",
            )
        else:
            # Prior exact stage refused any gap. Re-probe confirms zero gaps
            # before treating its PTS boundaries as the packet schedule.
            require(not any(gaps), "old receipt originally refused packet gap")
        with Image.open(io.BytesIO(raw)) as image:
            require(
                image.n_frames == len(delays), "completed decoded frame count mismatch"
            )
            frames = []
            for index in range(image.n_frames):
                image.seek(index)
                frames.append(image.convert("RGB").tobytes())
        verified = verify_animation(raw, frames, delays)
        require(
            all(row[k] == v for k, v in verified.items()),
            "completed per-frame proof mismatch",
        )
    actual_paths = set()
    for entry in output.rglob("*"):
        require(not entry.is_symlink(), "unexpected staged symlink")
        if entry.is_dir():
            require(
                any(
                    Path(p).parent.as_posix() == entry.relative_to(output).as_posix()
                    for p in expected_paths
                ),
                "unexpected stage directory",
            )
        else:
            require(entry.is_file(), "unexpected staged path type")
            actual_paths.add(entry.relative_to(output).as_posix())
    require(actual_paths == expected_paths, "unreceipted staged file; refuse resume")
    print(
        f"PASS resumed and independently reverified {len(receipt)} completed assets, no re-encoding",
        flush=True,
    )
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--inventory",
        action="store_true",
        help="read-only source/poster names; no conversion",
    )
    parser.add_argument(
        "--output",
        type=Path,
        help="new exclusive staging directory outside canonical source tree",
    )
    group = parser.add_mutually_exclusive_group()
    group.add_argument(
        "--pilot",
        action="store_true",
        help="exact 18 Bird and 4 Human representative previews",
    )
    group.add_argument(
        "--all",
        action="store_true",
        help="explicitly convert the complete inventory, one CPU job",
    )
    group.add_argument(
        "--source",
        action="append",
        help="exact relative listed MP4 key; repeat for selected probes",
    )
    parser.add_argument(
        "--resume",
        action="store_true",
        help="verify and append only exact private incomplete output prefix",
    )
    args = parser.parse_args()
    rows = inventory()
    if args.inventory:
        require(
            args.output is None
            and not args.all
            and not args.pilot
            and args.source is None
            and not args.resume,
            "inventory is read-only",
        )
        print(json.dumps({"count": len(rows), "keys": list(rows)}, ensure_ascii=False))
        return
    require(
        args.output is not None and (args.all or args.pilot or args.source),
        "explicit staging output and source selection required",
    )
    require(features.check("webp"), "Pillow WebP backend unavailable")
    if args.pilot:
        keys = [key for key in rows if key.startswith("bird/")] + [
            f"human/{theme}_{name}.mp4"
            for theme in ("dark", "light")
            for name in ("Angry", "Walk")
        ]
        require(len(keys) == 22, "unexpected pilot inventory")
    else:
        keys = list(rows) if args.all else args.source
    require(
        len(keys) == len(set(keys)) and all(key in rows for key in keys),
        "unknown/duplicate source key",
    )
    output = Path(os.path.abspath(args.output))
    require(
        output.parent.resolve(strict=True) == output.parent, "output parent symlink"
    )
    require(
        not output.is_relative_to(SOURCE_ROOT)
        and not SOURCE_ROOT.is_relative_to(output),
        "never write inside or over source root",
    )
    if args.resume:
        receipt = verified_resume(output, keys, rows)
    else:
        output.mkdir(mode=0o700, exist_ok=False)
        receipt = []
    with (output / "verified.ndjson").open("a" if args.resume else "x") as progress:
        for index, key in enumerate(keys[len(receipt) :], len(receipt) + 1):
            row = convert_one(key, *rows[key], output)
            receipt.append(row)
            progress.write(
                json.dumps(row, separators=(",", ":"), ensure_ascii=False) + "\n"
            )
            progress.flush()
            print(
                f"PASS {index}/{len(keys)} {key}: {row['frame_count']} frames, {row['total_duration_ms']}ms",
                flush=True,
            )
    manifest = {
        "schema": "m2m-animated-preview-candidate/v1",
        "source_count": len(rows),
        "converted_count": len(receipt),
        "full_inventory": args.all,
        "pillow": Image.__version__,
        "libwebp": features.version("webp"),
        "timing_policy": "nearest cumulative milliseconds; source rational PTS retained; no frame coalescing; exact positive interior packet gaps are explicit held prior frames until next PTS independent of color/rate; no overlaps or endpoint gaps",
        "color_policy": "full BT709/sRGB uses exact direct CPU-decoded RGB; limited SMPTE170M uses explicit display-referred BT1886-to-sRGB zscale; v1 prefix rows without color fields were previously restricted to full BT709/sRGB and reverified",
        "rows": receipt,
    }
    data = (
        json.dumps(manifest, separators=(",", ":"), ensure_ascii=False) + "\n"
    ).encode()
    require(len(data) <= MAX_MANIFEST, "manifest size limit")
    with (output / "manifest.json").open("xb") as file:
        file.write(data)
    # Compact runtime lookup is published in staging only on complete success.
    # Full per-frame evidence remains separate and is bound by its exact SHA.
    lookup_fields = (
        "source",
        "output",
        "source_sha256",
        "output_sha256",
        "source_bytes",
        "output_bytes",
        "width",
        "height",
        "frame_count",
        "total_duration_ms",
        "source_audio_streams",
    )
    runtime = {
        "schema": manifest["schema"],
        "source_count": len(rows),
        "converted_count": len(receipt),
        "full_inventory": args.all,
        "full_manifest_sha256": digest(data),
        "rows": [{k: row[k] for k in lookup_fields} for row in receipt],
    }
    lookup = (
        json.dumps(runtime, separators=(",", ":"), ensure_ascii=False) + "\n"
    ).encode()
    require(len(lookup) <= MAX_MANIFEST, "runtime manifest size limit")
    with (output / "animated-preview-manifest.json").open("xb") as file:
        file.write(lookup)
    assert len(receipt) == len(keys)
    print(
        f"PASS verified {len(receipt)} outputs; manifest SHA256 {digest(data)}",
        flush=True,
    )


if __name__ == "__main__":
    main()
