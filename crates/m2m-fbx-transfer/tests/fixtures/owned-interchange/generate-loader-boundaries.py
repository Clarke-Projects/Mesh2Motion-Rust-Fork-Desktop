"""Generate two independent boundary fixtures from the authored owned FBX.
Requires the installed Blender io_scene_fbx Python modules; no bpy/model inputs.
Usage: python generate-loader-boundaries.py <Blender addon directory> <owned input> <existing output dir>
Outputs are raw-record-verified candidates, not native-qualified fixtures.
"""
import hashlib
import importlib
import json
from pathlib import Path
import sys
import types

module = types.ModuleType("io_scene_fbx")
module.__path__ = [str(Path(sys.argv[1]).resolve(strict=True))]
sys.modules[module.__name__] = module
parse = importlib.import_module("io_scene_fbx.parse_fbx")
encode = importlib.import_module("io_scene_fbx.encode_bin")
source = Path(sys.argv[2]).resolve(strict=True)
out = Path(sys.argv[3]).resolve(strict=True)
assert out.is_dir()
assert hashlib.sha256(source.read_bytes()).hexdigest() == "9a63ff3ddc0bb64ab4ea0c6adf18d5644e2b574c752cb9afd2306044d7c1685c"
raw, version = parse.parse(str(source))
assert version == 7400
methods = dict(zip("BCZYILFDRSilfdbc", (
    "add_bool", "add_char", "add_int8", "add_int16", "add_int32", "add_int64",
    "add_float32", "add_float64", "add_bytes", "add_string", "add_int32_array",
    "add_int64_array", "add_float32_array", "add_float64_array", "add_bool_array",
    "add_byte_array",
), strict=True))
def child(n, name):
    return next(e for e in n.elems if e.id == name)
def node(name, values=(), elems=()):
    props, tags = [], bytearray()
    for tag, value in values:
        tags.append(ord(tag)); props.append(value)
    return parse.FBXElem(name, props, tags, list(elems))
def prop(n, i, value):
    values = list(n.props); values[i] = value
    return n._replace(props=values)
def children(n, elems):
    return n._replace(elems=list(elems))
def replace(n, ident, replacement):
    assert sum(x.id == ident for x in n.elems) == 1
    return children(n, [replacement if x.id == ident else x for x in n.elems])
def convert(n):
    v = encode.FBXElem(n.id)
    for t, value in zip(n.props_type, n.props, strict=True):
        getattr(v, methods[chr(t)])(value)
    v.elems.extend(convert(e) for e in n.elems)
    return v
def save_check(tree, version, name):
    target = out / name
    assert not target.exists()
    encode.write(str(target), convert(tree), version)
    check, ver = parse.parse(str(target))
    assert ver == version
    # Encoder's fixed header timestamp/FileId serialization may differ; all
    # Objects, Definitions, Connections, GlobalSettings must be equal to
    # the explicitly authored variant byte-for-byte at raw property level.
    for ident in (b"Objects", b"Definitions", b"Connections", b"GlobalSettings"):
        assert child(check, ident) == child(tree, ident), ident
    assert child(child(check,b"FBXHeaderExtension"),b"FBXVersion").props == [version]
    return {"file":name,"sha256":hashlib.sha256(target.read_bytes()).hexdigest(),"version":version,"bytes":target.stat().st_size}

objects = child(raw, b"Objects")
headtip = next(n for n in objects.elems if n.id == b"Model" and n.props[1] == b"mixamorig:HeadTop_End\x00\x01Model").props[0]
# 7700 header + exact removal of only tip entries in both existing bind poses.
# This stresses both wide headers and reported derived leaf bind placement.
pose_count = 0
updated=[]
for obj in objects.elems:
    if obj.id == b"Pose":
        gone = [e for e in obj.elems if e.id == b"PoseNode" and child(e,b"Node").props == [headtip]]
        assert len(gone) == 1
        obj = children(obj, [e for e in obj.elems if e not in gone])
        n = child(obj, b"NbPoseNodes")
        obj = replace(obj, b"NbPoseNodes", prop(n, 0, n.props[0]-1))
        assert child(obj,b"NbPoseNodes").props[0] == sum(e.id==b"PoseNode" for e in obj.elems)
        pose_count += 1
    updated.append(obj)
assert pose_count == 2
header = child(raw,b"FBXHeaderExtension")
wide = replace(raw,b"FBXHeaderExtension",replace(header,b"FBXVersion",prop(child(header,b"FBXVersion"),0,7700)))
wide = replace(wide,b"Objects",children(objects,updated))
a = save_check(wide,7700,"owned-loader-wide-missing-leaf.fbx")
a["removed_tip_pose_nodes"]=2
a["negative_control"]="No other pose, cluster, geometry, animation or metadata changed"

# A second known empty stack/layer, no linked animation curve nodes, leaves
# meaningful Scene animation records intact. First stack in authored order.
ids = {x.props[0] for x in objects.elems}
stack_id, layer_id = max(ids)+1, max(ids)+2
assert stack_id not in ids and layer_id not in ids
stack = next(x for x in objects.elems if x.id == b"AnimationStack")
layer = next(x for x in objects.elems if x.id == b"AnimationLayer")
new_stack = prop(prop(stack,0,stack_id),1,b"EmptyOwnedTake\x00\x01AnimStack")
new_layer = prop(prop(layer,0,layer_id),1,b"EmptyOwnedTake\x00\x01AnimLayer")
empty_objects = children(objects,[new_stack,new_layer,*objects.elems])
connections = child(raw,b"Connections")
new_con = node(b"C",[("S",b"OO"),("L",layer_id),("L",stack_id)])
defs = child(raw,b"Definitions")
new_defs=[]
for n in defs.elems:
    if n.id==b"Count": n=prop(n,0,n.props[0]+2)
    if n.id==b"ObjectType" and n.props[0] in (b"AnimationStack",b"AnimationLayer"):
        count=child(n,b"Count")
        n=replace(n,b"Count",prop(count,0,count.props[0]+1))
    new_defs.append(n)
empty=replace(raw,b"Definitions",children(defs,new_defs))
empty=replace(empty,b"Objects",empty_objects)
empty=replace(empty,b"Connections",children(connections,[new_con,*connections.elems]))
assert not any(c.props[2] == layer_id for c in connections.elems)
b=save_check(empty,7400,"owned-loader-empty-take.fbx")
b["added_stack"]="EmptyOwnedTake"
b["added_layers"]=1
b["added_layer_curve_nodes"]=0
(out/"loader-boundary-manifest.json").write_text(json.dumps({"input_sha256":hashlib.sha256(source.read_bytes()).hexdigest(),"variants":[a,b],"status":"Raw record verified only; native qualification pending"},indent=2)+"\n")
