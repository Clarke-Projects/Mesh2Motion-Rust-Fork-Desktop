"""Author independent raw SDK-degree placement on existing synthetic skin.
Run via Blender background Python; preserve all geometry, bind and PNG bytes.
"""
import runpy
import sys
from pathlib import Path

from io_scene_fbx import encode_bin, parse_fbx

source, output = map(Path, sys.argv[sys.argv.index("--") + 1:])
root = Path(__file__).resolve().parents[4]
helper = runpy.run_path(str(root / "crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert, first = helper["convert"], helper["first"]
parsed, version = parse_fbx.parse(str(source))
target = convert(parsed)
s = next(n for n in first(parsed, b"Objects").elems if n.id == b"Texture")
d = next(n for n in first(target, b"Objects").elems if n.id == b"Texture")
fields = {
    b"Translation": (0.125, -0.25, 0.),
    b"Scaling": (0.5, 2., 1.),
    b"Rotation": (0., 0., 90.),
    b"TextureScalingPivot": (0.25, 0.5, 0.),
    b"TextureRotationPivot": (0.25, 0.5, 0.),
}
sp, dp = first(s, b"Properties70"), first(d, b"Properties70")
dp.elems[:] = [
    a for n, a in zip(sp.elems, dp.elems, strict=True)
    if n.id != b"P" or n.props[0] not in fields
]
for name, values in fields.items():
    p = encode_bin.FBXElem(b"P")
    for value in (name, b"Vector3D", b"Vector", b""):
        p.add_string(value)
    for value in values:
        p.add_float64(value)
    dp.elems.append(p)
encode_bin.write(str(output), target, version)
print("Independent SDK degree mapping fixture generated")
