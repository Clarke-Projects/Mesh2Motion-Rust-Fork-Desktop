"""Verify shipped animation content identity and authored timeline metadata."""

import hashlib
import json
import math
import struct
from pathlib import Path
from typing import Any

ASSETS = Path(__file__).resolve().parents[1] / "native-assets/assets"


def glb(path: Path) -> tuple[dict[str, Any], bytes]:
    blob = path.read_bytes()
    magic, version, extent, jlen, jtype = struct.unpack_from("<5I", blob)
    assert (magic, version, extent, jtype) == (0x46546C67, 2, len(blob), 0x4E4F534A)
    blen, btype = struct.unpack_from("<2I", blob, 20 + jlen)
    binary = blob[28 + jlen :]
    assert btype == 0x004E4942 and blen == len(binary)
    return json.loads(blob[20 : 20 + jlen]), binary


def test_every_shipped_animation_has_exact_file_hash_and_timeline_extent():
    manifest = json.loads((ASSETS / "manifest.json").read_text())
    seen = set()
    for rig in manifest["rigs"].values():
        for entry in rig["animations"]:
            path = ASSETS / entry["file"]
            assert path not in seen
            seen.add(path)
            assert (
                hashlib.sha256(path.read_bytes()).hexdigest()[:16] == entry["hash"]
            ), path
            doc, _ = glb(path)
            assert len(doc["animations"]) == 1, path
            inputs = [
                doc["accessors"][sampler["input"]]
                for sampler in doc["animations"][0]["samplers"]
            ]
            assert inputs and all(x["min"][0] >= 0 for x in inputs), path
            duration = max(x["max"][0] for x in inputs)
            assert math.isfinite(duration) and duration > 0, path
            assert abs(duration - entry["duration"]) < 0.00015, path
            assert round(duration * rig["fps"]) + 1 == entry["frame_count"], path
    assert len(seen) == 326


def test_fish_rest_pose_retains_source_binary_and_exact_constant_authored_hold():
    doc, binary = glb(ASSETS / "shark/animations/rest-pose.glb")
    assert hashlib.sha256(binary[:2236]).hexdigest() == (
        "6818c8e48520d159426ce8333b7e204c1cb36374a73c7dc6bbe642bff1dffc43"
    )
    anim = doc["animations"][0]
    assert anim["name"] == "Rest Pose" and len(anim["samplers"]) == 99
    inputs = {sampler["input"] for sampler in anim["samplers"]}
    assert len(inputs) == 1
    accessor = doc["accessors"][next(iter(inputs))]
    view = doc["bufferViews"][accessor["bufferView"]]
    assert accessor["count"] == 2 and view["buffer"] == 0
    start, end = struct.unpack_from("<2f", binary, view["byteOffset"])
    assert start == 0 and abs(end - 5 / 24) < 1e-8
    for s in anim["samplers"]:
        out = doc["accessors"][s["output"]]
        v = doc["bufferViews"][out["bufferView"]]
        assert out["count"] == 2 and v["buffer"] == 0
        assert v["byteOffset"] >= 2236 and "extensions" not in v
        width = {5126: 4, 5122: 2}[out["componentType"]] * {"VEC3": 3, "VEC4": 4}[
            out["type"]
        ]
        offset = v["byteOffset"]
        assert (
            binary[offset : offset + width]
            == binary[offset + width : offset + width * 2]
        )
