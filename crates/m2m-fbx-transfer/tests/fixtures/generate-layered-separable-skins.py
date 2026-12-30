"""Generate or verify six independent, full-coverage synthetic FBX examples.

Run through Blender --background --python-exit-code 1 --python this.py --
<generate|verify> <output directory>. No Mesh2Motion writer or shader used.
Only layer modes/alphas and shared Video bytes are changed; the prior real
skinned fixture provides geometry, source chart, named UVs and binding.
"""
import hashlib
import json
import runpy
import struct
import sys
import zlib
from pathlib import Path

from io_scene_fbx import encode_bin, parse_fbx

MODE, OUT = sys.argv[sys.argv.index("--") + 1:]
OUT = Path(OUT)
ROOT = Path(__file__).resolve().parents[4]
HELPER = runpy.run_path(str(ROOT / "crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert, first = HELPER["convert"], HELPER["first"]
SOURCE = Path(__file__).with_name("generic-layered-skin.fbx")
MODES = (2, 7, 11, 12, 22, 23)
BASE, TOP = (128, 64, 192, 255), (64, 192, 128, 255)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def chunk(kind, payload):
    return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload))


def png():
    # PNG rows are top-down; the independently authored UV centroids sample
    # the bottom row at .25 and .75 with V=.25 (Three flipY=true).
    pixels = bytes((0, 34, 123, 255, 25, 82, 155, 255))
    bottom = bytes(BASE + TOP)
    return b"\x89PNG\r\n\x1a\n" + chunk(
        b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 6, 0, 0, 0)
    ) + chunk(b"IDAT", zlib.compress(b"\0" + pixels + b"\0" + bottom)) + chunk(b"IEND", b"")


def linear(c):
    n = c / 255
    return n / 12.92 if n <= .04045 else ((n + .055) / 1.055) ** 2.4


def expected(mode):
    # Independent reference, normalized RGB. Full coverage only.
    b, s = tuple(map(linear, BASE[:3])), tuple(map(linear, TOP[:3]))
    fn = {
        2: lambda x, y: x * y,
        7: min,
        11: max,
        12: lambda x, y: x + y - x * y,
        22: lambda x, y: max(x, y) - min(x, y),
        23: lambda x, y: x * (1 - y) + y * (1 - x),
    }[mode]
    return [fn(x, y) for x, y in zip(b, s, strict=True)]


def eq_tree(a, b):
    # Blender raw types use array.array for array payloads, equality compares
    # exact element values and shape; bytes remain exact.
    return a.id == b.id and a.props_type == b.props_type and a.props == b.props and len(a.elems) == len(b.elems) and all(
        eq_tree(x, y) for x, y in zip(a.elems, b.elems, strict=True)
    )


def replace(node, name, method, value):
    element = encode_bin.FBXElem(name)
    getattr(element, method)(value)
    index = next(i for i, x in enumerate(node.elems) if x.id == name)
    node.elems[index] = element


def verify(source, path, mode, png_bytes):
    parsed, _ = parse_fbx.parse(str(path))
    original = first(source, b"Objects")
    result = first(parsed, b"Objects")
    assert len(original.elems) == len(result.elems)
    for a, b in zip(original.elems, result.elems, strict=True):
        assert a.id == b.id and a.props == b.props and a.props_type == b.props_type
        if a.id in (b"LayeredTexture", b"Video"):
            assert len(a.elems) == len(b.elems)
            changed = {b"BlendModes", b"Alphas"} if a.id == b"LayeredTexture" else {b"Content"}
            for x, y in zip(a.elems, b.elems, strict=True):
                assert x.id == y.id
                if x.id not in changed:
                    assert eq_tree(x, y)
            if a.id == b"LayeredTexture":
                assert list(first(b, b"BlendModes").props[0]) == [0, mode]
                assert list(first(b, b"Alphas").props[0]) == [1., 1.]
            else:
                assert first(b, b"Content").props[0] == png_bytes
        else:
            assert eq_tree(a, b)
    assert eq_tree(first(source, b"Connections"), first(parsed, b"Connections"))
    # Decode the PNG payload independently: valid chunk CRCs, no adaptive
    # filtering, bottom row exact RGBA. No production decoder involved.
    pos, compressed = 8, b""
    while pos < len(png_bytes):
        n = struct.unpack_from(">I", png_bytes, pos)[0]
        kind, payload = png_bytes[pos+4:pos+8], png_bytes[pos+8:pos+8+n]
        assert zlib.crc32(kind+payload) == struct.unpack_from(">I", png_bytes, pos+8+n)[0]
        if kind == b"IDAT":
            compressed += payload
        pos += 12+n
    assert pos == len(png_bytes)
    rows = zlib.decompress(compressed)
    assert len(rows) == 18 and rows[0] == rows[9] == 0 and rows[10:] == bytes(BASE+TOP)
    return {"mode": mode, "sha256": sha(path.read_bytes()), "image_sha256": sha(png_bytes),
            "linear_base": list(map(linear, BASE[:3])), "linear_top": list(map(linear, TOP[:3])),
            "expected_linear_rgb": expected(mode), "uv_centroids": [[.25, .25], [.75, .25]]}


def main():
    source, version = parse_fbx.parse(str(SOURCE))
    content = png()
    entries = []
    for mode in MODES:
        output = OUT / f"generic-layered-mode-{mode}.fbx"
        if MODE == "generate":
            target = convert(source)
            objects = first(target, b"Objects")
            layer = first(objects, b"LayeredTexture")
            replace(layer, b"BlendModes", "add_int32_array", [0, mode])
            replace(layer, b"Alphas", "add_float64_array", [1., 1.])
            video = first(objects, b"Video")
            replace(video, b"Content", "add_bytes", content)
            encode_bin.write(str(output), target, version)
        entries.append(verify(source, output, mode, content))
    manifest = {"source_sha256": sha(SOURCE.read_bytes()), "source_mode_alpha": [0, 1],
                "full_coverage": True, "base_rgba8": list(BASE), "top_rgba8": list(TOP), "cases": entries}
    path = OUT / "generic-layered-separable.json"
    if MODE == "generate":
        path.write_text(json.dumps(manifest, indent=2) + "\n")
    else:
        assert MODE == "verify" and json.loads(path.read_text()) == manifest
    print("PASS independent six-mode raw graph, unchanged skin/UV, exact pixels and source color oracle")


if __name__ == "__main__":
    main()
