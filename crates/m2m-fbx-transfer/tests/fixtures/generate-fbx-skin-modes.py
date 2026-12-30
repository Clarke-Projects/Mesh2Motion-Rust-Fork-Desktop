"""Generate real synthetic FBX skin-mode variants for integrated editor QA.

Blender raw parser/writer only, from the independently authored ordinary
two-bone fixture. Preserve all geometry, UV, bind matrices, links and source
order. No production exporter used. Run inside the next scoped worktree;
source and exact original sparse rows are recorded for runtime tests.
"""
import hashlib
import json
import runpy
import sys
from pathlib import Path

from io_scene_fbx import encode_bin, parse_fbx

project, out = map(Path, sys.argv[sys.argv.index("--") + 1:])
helper = runpy.run_path(str(project / "crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert, first = helper["convert"], helper["first"]
base = project / "crates/m2m-fbx-transfer/tests/fixtures/generic-textured-skin.fbx"
source, version = parse_fbx.parse(str(base))
objects = first(source, b"Objects")
clusters = [n for n in objects.elems if n.id == b"Deformer" and n.props[2] == b"Cluster"]
skins = [n for n in objects.elems if n.id == b"Deformer" and n.props[2] == b"Skin"]
assert len(clusters) == 2 and len(skins) == 1
assert [list(first(c, b"Indexes").props[0]) for c in clusters] == [[0, 2], [1, 2]]
assert [list(first(c, b"Weights").props[0]) for c in clusters] == [[1., .5], [1., .5]]
assert all(not any(x.id == b"TransformAssociateModel" for x in c.elems) for c in clusters)

def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def replace(node, name, method, value):
    element = encode_bin.FBXElem(name)
    getattr(element, method)(value)
    old = [i for i, x in enumerate(node.elems) if x.id == name]
    assert len(old) <= 1
    if old:
        node.elems[old[0]] = element
    else:
        node.elems.append(element)

def fixture(label, skin_type, modes, weights, dq=None):
    target = convert(source)
    raw, cloned = first(source,b"Objects"), first(target,b"Objects")
    for a,b in zip(raw.elems,cloned.elems,strict=True):
        if a.id==b"Deformer" and a.props[2]==b"Skin":
            replace(b,b"SkinningType","add_string",skin_type)
            if dq is not None:
                replace(b,b"Indexes","add_int32_array",[0,1,2])
                replace(b,b"BlendWeights","add_float64_array",dq)
        elif a.id==b"Deformer" and a.props[2]==b"Cluster":
            k=next(i for i,c in enumerate(clusters) if c.props[0]==a.props[0])
            replace(b,b"Mode","add_string",modes[k])
            replace(b,b"Weights","add_float64_array",weights[k])
    path=out/f"generic-skin-{label}.fbx"
    encode_bin.write(str(path),target,version)
    check,_=parse_fbx.parse(str(path))
    c=[n for n in first(check,b"Objects").elems if n.id==b"Deformer" and n.props[2]==b"Cluster"]
    skin=next(n for n in first(check,b"Objects").elems if n.id==b"Deformer" and n.props[2]==b"Skin")
    assert first(skin,b"SkinningType").props[0]==skin_type
    assert [first(n,b"Mode").props[0] for n in c]==list(modes)
    assert [list(first(n,b"Weights").props[0]) for n in c]==list(map(list,weights))
    assert [list(first(n,b"Indexes").props[0]) for n in c]==[[0,2],[1,2]]
    for a,b in zip(clusters,c,strict=True):
        for name in (b"Transform",b"TransformLink",b"Indexes"):
            assert first(a,name).props==first(b,name).props
    assert [n.props for n in first(source,b"Connections").elems]==[n.props for n in first(check,b"Connections").elems]
    if dq is not None:
        assert list(first(skin,b"BlendWeights").props[0])==dq
    return {"name":label,"sha256":sha(path),"skin_type":skin_type.decode(),"modes":[m.decode() for m in modes],
            "clusters":[n.props[0] for n in c],"indices":[[0,2],[1,2]],"weights":weights,"dq":dq}

normal=(b"Normalize",)*2
cases=[
    fixture("explicit-normalize",b"Linear",normal,[[.25,2.],[.5,1.]]),
    fixture("explicit-rigid",b"Rigid",normal,[[1.,0.],[1.,1.]]),
    fixture("total-one",b"Linear",(b"TotalOne",)*2,[[.25,.25],[.5,.5]]),
    fixture("additive-order",b"Linear",(b"Additive",)*2,[[2.,.5],[.5,.75]]),
    fixture("dual-quaternion",b"DualQuaternion",normal,[[1.,.5],[1.,.5]]),
    fixture("blend-dual-linear",b"Blend",normal,[[1.,.5],[1.,.5]],[0.,1.,.5]),
    fixture("mixed-link-refuse",b"Linear",(b"Normalize",b"Additive"),[[1.,.5],[1.,.5]]),
    fixture("unknown-type-refuse",b"UnknownSkin",normal,[[1.,.5],[1.,.5]]),
]
(out/"generic-skin-mode-oracle.json").write_text(json.dumps({"base_sha256":sha(base),"cases":cases},indent=2)+"\n")
print("PASS eight independent skin-mode fixtures, exact original sparse rows and raw binding graph")
