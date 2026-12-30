#!/usr/bin/env python3
"""Generate public QA animation documents; never read saved or private motion."""
import hashlib
import json
import math
import struct
import sys
from pathlib import Path

RIG_SHA = "53d1cef900c9e6d7dc8b17bade5b89096923c5ad3e9cbea6718919c09551395a"
FINGERPRINT = "e02f544092433209e1360d242ed35e969bb50688d12cdc7136c5a51b61e4280a"
CHANNELS = (
    (0, "position"), (1, "position"), (2, "quaternion"), (3, "quaternion"),
    (4, "quaternion"), (5, "quaternion"), (6, "quaternion"), (7, "quaternion"),
    (8, "quaternion"), (9, "quaternion"), (13, "quaternion"), (18, "quaternion"),
    (28, "quaternion"), (40, "quaternion"), (1, "scale"), (4, "scale"),
)
SCENARIOS = (
    ("current", "Synthetic Current Motion", 19, 16, True, 1),
    ("legacy", "Synthetic Legacy Motion", 1, 11, False, -1),
    ("legacy-compatible", "Synthetic Legacy Motion - Rest", 13, 13, True, 1),
)

def f64(bits):
    return struct.unpack(">d", bytes.fromhex(bits))[0]

def rotate_z(q, t):
    # Compose with normalized rational local Z rotation, with no imported motion.
    s, c = 2*t/(1+t*t), (1-t*t)/(1+t*t)
    x, y, z, w = q
    v = [x*c+y*s, y*c-x*s, z*c+w*s, w*c-z*s]
    n = math.sqrt(sum(x*x for x in v))
    return [x/n for x in v]

def make_documents(oracle):
    raw = oracle.read_bytes()
    assert hashlib.sha256(raw).hexdigest() == RIG_SHA
    source = next(c for c in json.loads(raw)["cases"] if c["name"] == "native-human")
    assert source["fingerprint"] == FINGERPRINT
    assert hashlib.sha256(source["signature"].encode()).hexdigest() == FINGERPRINT
    bones = source["identities"]
    rest = [{p: [f64(x) for x in b["rest"][p]] for p in ("position", "quaternion", "scale")} for b in source["bones"]]
    assert len(bones) == len(rest) == 66
    for filename, title, revision, count, include_rest, direction in SCENARIOS:
        channels = []
        for j, (index, prop) in enumerate(CHANNELS[:count]):
            frames = []
            for k in range(17):
                # Newly authored triangle pulse, 17 samples over two seconds.
                pulse = direction * (min(k,16-k)/8) * (1 if j%2==0 else -1)
                base = rest[index][prop]
                if prop == "quaternion":
                    values = rotate_z(base, pulse/128) if pulse else base[:]
                    interp = "slerp"
                else:
                    values = base.copy()
                    axis = j % 3
                    values[axis] += pulse / (128 if prop == "position" else 256)
                    interp = "linear"
                # A deterministic hold case also exercises STEP without
                # introducing discontinuous authoring-driven geometry.
                if k == 16:
                    interp = "step"
                frames.append({"time_seconds": k/8, "values": values, "interpolation": interp})
            channels.append({"bone_id": bones[index]["id"], "property": prop, "keyframes": frames})
        doc = {"schema_version": "animation-document/v1",
               "rig": {"identifier": "human", "fingerprint": FINGERPRINT},
               "bones": bones}
        if include_rest:
            doc["rest_transforms"] = rest
        doc.update({"clip": {"name": title, "duration_seconds": 2},
                    "channels": channels, "revision": revision,
                    "validation": {"state": "valid", "errors": []}})
        yield filename + ".animation-document.json", doc

if __name__ == "__main__":
    oracle, out = map(Path, sys.argv[1:])
    assert out.is_dir()
    for name, doc in make_documents(oracle):
        with (out / name).open("x", encoding="utf-8") as f:
            f.write(json.dumps(doc, ensure_ascii=False, allow_nan=False, separators=(",", ":"))+"\n")
