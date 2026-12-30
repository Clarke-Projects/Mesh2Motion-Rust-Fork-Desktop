"""Independent raw FBX clock fixtures and Blender readback; no project decoder."""
from pathlib import Path
import json
import sys
import bpy
from io_scene_fbx import encode_bin, parse_fbx, fbx_utils
project, out = map(Path, sys.argv[sys.argv.index("--") + 1:])
METHODS = dict(zip("BCZYILFDRSilfdbc", (
    "add_bool", "add_char", "add_int8", "add_int16", "add_int32", "add_int64",
    "add_float32", "add_float64", "add_bytes", "add_string", "add_int32_array",
    "add_int64_array", "add_float32_array", "add_float64_array", "add_bool_array",
    "add_byte_array",
), strict=True))

def convert(src):
    elem = encode_bin.FBXElem(src.id)
    for tag, value in zip(src.props_type, src.props, strict=True):
        getattr(elem, METHODS[chr(tag)])(value)
    elem.elems.extend(convert(child) for child in src.elems)
    return elem

def first(root, name):
    return next(e for e in root.elems if e.id == name)

fixtures = project / "crates/m2m-fbx-transfer/tests/fixtures"

def authored(source, name, mode, custom):
    src, version = parse_fbx.parse(str(fixtures / source))
    dst = convert(src)
    raw = first(first(src, b"GlobalSettings"), b"Properties70")
    settings = first(first(dst, b"GlobalSettings"), b"Properties70")
    for prop_name, value, method in [(b"TimeMode", mode, "add_int32"), (b"CustomFrameRate", custom, "add_float64")]:
        i = next(i for i, p in enumerate(raw.elems) if p.props[0] == prop_name)
        old = raw.elems[i]
        p = encode_bin.FBXElem(b"P")
        for v in old.props[:4]:
            p.add_string(v)
        getattr(p, method)(value)
        settings.elems[i] = p
    path = out / name
    encode_bin.write(str(path), dst, version)
    check, _ = parse_fbx.parse(str(path))
    for old, new in zip(src.elems, check.elems, strict=True):
        if old.id != b"GlobalSettings":
            assert old == new, old.id
        else:
            a = first(old, b"Properties70")
            b = first(new, b"Properties70")
            for x, y in zip(a.elems, b.elems, strict=True):
                if x.props[0] not in {b"TimeMode", b"CustomFrameRate"}:
                    assert x == y
                else:
                    assert y.props[:4] == x.props[:4]
                    assert y.props[4] == (mode if x.props[0] == b"TimeMode" else custom)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=str(path))
    scene = bpy.context.scene
    observed = scene.render.fps / scene.render.fps_base
    expected = dict((mode, fps) for fps, mode in fbx_utils.FBX_FRAMERATES[1:]).get(mode, custom)
    assert abs(observed - expected) < 1e-5, (name, observed, expected)
    record = dict(mode=mode, raw_custom=custom, blender_fps=scene.render.fps,
                  blender_fps_base=scene.render.fps_base, expected=expected)
    assert sum(o.type == "MESH" for o in scene.objects) == 1
    assert all(o.type != "ARMATURE" for o in scene.objects)
    print("PASS independent Blender raw clock, preserved all other source records:", name, record, flush=True)
    return record

records = {}
for mode, label, custom in [(8,"ntsc-drop",24.),(9,"ntsc",24.),(13,"film-ntsc",24.),
                            (17,"ntsc60",24.),(14,"custom-decimal",25.5),(18,"ntsc120",120.),(19,"unsupported-mode19",24.)]:
    name=f"generic-static-rate-{label}.fbx"
    records[name]=authored("generic-static-textured.fbx", name, mode, custom)
# Original synthetic skeleton fixtures are generated separately by
# owned-interchange/generate-owned-interchange.py. No held asset source.
(out/"source-time-rates.json").write_text(json.dumps(records,indent=2)+"\n")
