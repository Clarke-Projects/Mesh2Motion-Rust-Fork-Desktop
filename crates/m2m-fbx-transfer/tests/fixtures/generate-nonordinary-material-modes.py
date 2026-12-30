"""Combine independently authored material and skin mode oracles with Blender raw FBX.
Only SkinningType, explicit cluster Mode, f64 Weights, and Blend metadata may change.
Preserve every raw texture/material, geometry/UV, bind matrix and graph connection.
"""
import sys
import runpy
from pathlib import Path
from io_scene_fbx import encode_bin, parse_fbx
project, out = map(Path, sys.argv[sys.argv.index("--") + 1:])
helper = runpy.run_path(str(project / "crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert, first = helper["convert"], helper["first"]
def replace(node, name, method, value):
    element = encode_bin.FBXElem(name)
    getattr(element, method)(value)
    old = [i for i, x in enumerate(node.elems) if x.id == name]
    assert len(old) <= 1
    if old:
        node.elems[old[0]] = element
    else:
        node.elems.append(element)
for label, filename, skin_type, mode, weights, dq in [
    ("total-one-roles", "generic-phong-roles-skin.fbx", b"Linear", b"TotalOne", [[.25,.25],[.5,.5]], None),
    ("additive-roles", "generic-phong-roles-skin.fbx", b"Linear", b"Additive", [[2.,.5],[.5,.75]], None),
    ("dual-roles", "generic-phong-roles-skin.fbx", b"DualQuaternion", b"Normalize", [[1.,.5],[1.,.5]], None),
    ("blend-roles", "generic-phong-roles-skin.fbx", b"Blend", b"Normalize", [[1.,.5],[1.,.5]], [0.,1.,.5]),
    ("total-one-layered", "generic-layered-skin.fbx", b"Linear", b"TotalOne", [[.25,.25],[.5,.5]], None),
    ("total-one-eight", "generic-layered-eight-skin.fbx", b"Linear", b"TotalOne", [[.25,.25],[.5,.5]], None),
]:
    source, version = parse_fbx.parse(str(project / "crates/m2m-fbx-transfer/tests/fixtures" / filename))
    target = convert(source)
    raw, cloned = first(source,b"Objects"), first(target,b"Objects")
    clusters = [n for n in raw.elems if n.id == b"Deformer" and n.props[2] == b"Cluster"]
    assert len(clusters)==2
    for a,b in zip(raw.elems,cloned.elems,strict=True):
        if a.id==b"Deformer" and a.props[2]==b"Skin":
            replace(b,b"SkinningType","add_string",skin_type)
            if dq is not None:
                replace(b,b"Indexes","add_int32_array",[0,1,2])
                replace(b,b"BlendWeights","add_float64_array",dq)
        elif a.id==b"Deformer" and a.props[2]==b"Cluster":
            k=next(i for i,c in enumerate(clusters) if c.props[0]==a.props[0])
            assert not any(x.id == b"TransformAssociateModel" for x in a.elems)
            assert list(first(a,b"Indexes").props[0]) == [[0,2],[1,2]][k]
            replace(b,b"Mode","add_string",mode)
            replace(b,b"Weights","add_float64_array",weights[k])
    path=out/f"nonordinary-{label}.fbx"
    encode_bin.write(str(path),target,version)
    check,_=parse_fbx.parse(str(path))
    # Assert raw source content and ordered edges survive unchanged outside the four edited records.
    for a,b in zip(raw.elems,first(check,b"Objects").elems,strict=True):
        assert a.id==b.id and a.props==b.props
        if a.id==b"Deformer" and a.props[2] in {b"Cluster",b"Skin"}:
            removed={b"Mode",b"Weights",b"SkinningType"}
            if a.props[2]==b"Skin" and dq is not None:
                removed.update([b"Indexes",b"BlendWeights"])
            assert [x for x in a.elems if x.id not in removed] == [x for x in b.elems if x.id not in removed]
        else:
            assert a==b
    assert first(check,b"Connections")==first(source,b"Connections")
    print("PASS exact isolated material/mode source",path)
