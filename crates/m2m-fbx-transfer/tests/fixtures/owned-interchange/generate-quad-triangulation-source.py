"""Independent, bounded source-only oracle for the owned nonplanar FBX panels.

Usage: python3 generate-quad-triangulation-source.py FBX THREE_WITNESS BLENDER_FBX_ADDON
Prints JSON. Uses Blender's independently implemented read-only FBX parser
from its installed addon (not vendored). Never reads the Rust projection.
"""

import collections
import hashlib
import importlib
import json
import math
import pathlib
import sys
import types

fbx, witness, addon = map(pathlib.Path, sys.argv[1:])


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


assert fbx.stat().st_size < 1_000_000 and witness.stat().st_size < 2_000_000
source_sha = sha(fbx)
assert source_sha == "9a63ff3ddc0bb64ab4ea0c6adf18d5644e2b574c752cb9afd2306044d7c1685c"
witness_sha = sha(witness)
assert witness_sha == "6e13092ab5794504f4580f4cd336fb033a818bcc35c7781889c9385acca443e4"
package = types.ModuleType("io_scene_fbx")
package.__path__ = [str(addon.resolve(strict=True))]
sys.modules[package.__name__] = package
parse_fbx = importlib.import_module("io_scene_fbx.parse_fbx")
root, version = parse_fbx.parse(str(fbx))
assert version == 7400
previous = json.loads(witness.read_text())
assert previous["sourceSha256"] == source_sha and previous["threeRevision"] == "187"


def one(element, label):
    values = [e for e in element.elems if e.id == label]
    assert len(values) == 1
    return values[0]


def triples(values):
    assert len(values) % 3 == 0
    return [tuple(values[i : i + 3]) for i in range(0, len(values), 3)]


def delta(a, b):
    return tuple(x - y for x, y in zip(a, b))


def dot(a, b):
    return sum(x * y for x, y in zip(a, b))


def cross(a, b):
    return (
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    )


def norm(v):
    return math.sqrt(dot(v, v))


def midpoint(a, b):
    return tuple((x + y) / 2 for x, y in zip(a, b))


def name(e):
    return e.props[1].split(b"\x00")[0].decode("ascii")


out = []
objects = one(root, b"Objects").elems
for geometry in (n for n in objects if n.id == b"Geometry"):
    label = name(geometry)
    model = next(n for n in objects if n.id == b"Model" and name(n) == label)
    props = {p.props[0]: p.props[4:] for p in one(model, b"Properties70").elems}
    assert not any(
        k in props
        for k in (
            b"PreRotation",
            b"PostRotation",
            b"Lcl Translation",
            b"Lcl Scaling",
            b"RotationOrder",
            b"GeometricRotation",
            b"GeometricTranslation",
            b"GeometricScaling",
        )
    )
    angle, y, z = props[b"Lcl Rotation"]
    assert y == z == 0 and abs(angle + 90) < 0.00002
    c, s = math.cos(math.radians(angle)), math.sin(math.radians(angle))
    cp = triples(one(geometry, b"Vertices").props[0])
    assert len(cp) == 325
    world = [(x, c * y - s * z, s * y + c * z) for x, y, z in cp]
    rest = next(m for m in previous["rest"] if m["name"] == label)
    legacy = []
    for v in rest["vertices"]:
        found = [
            i
            for i, u in enumerate(world)
            if max(abs(x - y) for x, y in zip(v, u)) < 2e-6
        ]
        assert len(found) == 1
        legacy.append(found[0])
    faces = []
    f = []
    for i in one(geometry, b"PolygonVertexIndex").props[0]:
        f.append(i if i >= 0 else -i - 1)
        if i < 0:
            faces.append(f)
            f = []
    assert (
        not f
        and len(faces) == 130
        and collections.Counter(map(len, faces)) == {4: 65, 3: 65}
    )
    native = []
    gaps = []
    distances = []
    offset = 0
    for face in faces:
        assert len(set(face)) == len(face)
        actual_legacy = legacy[offset : offset + 3 * (len(face) - 2)]
        if len(face) == 3:
            assert actual_legacy == face
            native.extend(face)
        else:
            a, b, c0, d = [cp[i] for i in face]
            # Each polygon of this authored fixture is strictly convex in XY
            # and both possible triangulations have coherent adjacent normals.
            # Thus the independently checked shortest-diagonal contract of
            # pinned ufbx 0.23.1 unambiguously applies. No native DTO read.
            edges = [delta(v, u) for u, v in zip([a, b, c0, d], [b, c0, d, a])]
            assert all(cross(edges[i], edges[(i + 1) % 4])[2] > 0 for i in range(4))
            n1, n2, n3, n4 = (
                cross(delta(b, a), delta(c0, a)),
                cross(delta(c0, a), delta(d, a)),
                cross(delta(c0, b), delta(d, b)),
                cross(delta(a, d), delta(b, d)),
            )
            assert dot(n1, n2) > 0 and dot(n3, n4) > 0
            assert norm(delta(b, d)) < norm(delta(a, c0))
            native.extend([face[i] for i in [1, 2, 3, 3, 0, 1]])
            assert actual_legacy == [face[i] for i in [2, 3, 0, 0, 1, 2]]
            m02, m13 = midpoint(a, c0), midpoint(b, d)
            assert abs(m02[0] - m13[0]) < 1e-10 and abs(m02[1] - m13[1]) < 1e-10
            gap = norm(delta(m02, m13))
            plane = abs(dot(n1, delta(d, a))) / norm(n1)
            assert 0.00349 < gap < 0.00351 and plane > 0.0037
            gaps.append(gap)
            distances.append(plane)
        offset += 3 * (len(face) - 2)
    assert offset == 585 and set(native) == set(legacy) == set(range(325))
    assert (
        sum((collections.Counter(native) - collections.Counter(legacy)).values()) == 130
    )
    out.append(
        {
            "name": label,
            "positions": cp,
            "restWorld": world,
            "faces": faces,
            "canonicalCorners": native,
            "legacyCorners": legacy,
            "gapMin": min(gaps),
            "gapMax": max(gaps),
            "nonplanarityMin": min(distances),
        }
    )
assert len(out) == 2
print(
    json.dumps(
        {
            "sourceSha256": source_sha,
            "legacyWitnessSha256": witness_sha,
            "triangulationPolicy": "ufbx-0.23.1-convex-shortest-diagonal",
            "threeRevision": "187",
            "meshes": sorted(out, key=lambda x: x["name"]),
        },
        separators=(",", ":"),
        sort_keys=True,
    )
)
