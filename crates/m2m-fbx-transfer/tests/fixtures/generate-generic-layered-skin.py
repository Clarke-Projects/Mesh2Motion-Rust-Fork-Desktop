"""Independently author a two-layer synthetic FBX skinned diffuse fixture.

Use Blender's raw FBX tree writer, never Mesh2Motion's decoder/exporter.
Preserve the original synthetic skin, geometry and single embedded Video.
Only extend UV/material graph. Explicit SDK semantics, not Blender's shader
preview (which lacks native layered FBX rendering).
"""
import runpy
import sys
from pathlib import Path

from io_scene_fbx import encode_bin, parse_fbx

source, output = map(Path, sys.argv[sys.argv.index("--") + 1:])
root = Path(__file__).resolve().parents[4]
helper = runpy.run_path(str(root / "crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert, first, connection = (helper[name] for name in ("convert", "first", "connection"))
parsed, version = parse_fbx.parse(str(source))
target = convert(parsed)
src_objects, dst_objects = first(parsed, b"Objects"), first(target, b"Objects")
original_texture = next(n for n in src_objects.elems if n.id == b"Texture")
assert sum(n.id == b"Texture" for n in src_objects.elems) == 1
original_video = next(n for n in src_objects.elems if n.id == b"Video")
assert sum(n.id == b"Video" for n in src_objects.elems) == 1
original_material = next(n for n in src_objects.elems if n.id == b"Material")
base_id = original_texture.props[0]
top_id = max(n.props[0] for n in src_objects.elems) + 1
layer_id = top_id + 1

def node(name, method, value):
    n = encode_bin.FBXElem(name)
    getattr(n, method)(value)
    return n

def uv_layer(index, name, values):
    n = node(b"LayerElementUV", "add_int32", index)
    n.elems.extend([
        node(b"Version", "add_int32", 101),
        node(b"Name", "add_string", name),
        node(b"MappingInformationType", "add_string", b"ByPolygonVertex"),
        node(b"ReferenceInformationType", "add_string", b"IndexToDirect"),
        node(b"UV", "add_float64_array", values),
        node(b"UVIndex", "add_int32_array", [0, 1, 2]),
    ])
    return n

geo = next(n for n in dst_objects.elems if n.id == b"Geometry")
original_geo = next(n for n in src_objects.elems if n.id == b"Geometry")
assert len(first(original_geo, b"PolygonVertexIndex").props[0]) == 3
uv_index = next(i for i, n in enumerate(geo.elems) if n.id == b"LayerElementUV")
# Deliberately nondegenerate UVs. Barycentric centroid samples red and
# green texel centers precisely, with independent per-child UV channels.
geo.elems[uv_index] = uv_layer(0, b"TextureUV", [.2, .2, .2, .3, .35, .25])
geo.elems.insert(uv_index + 1, uv_layer(1, b"DetailUV", [.7, .2, .7, .3, .85, .25]))
extra = node(b"Layer", "add_int32", 1)
element = encode_bin.FBXElem(b"LayerElement")
element.elems.extend([node(b"Type", "add_string", b"LayerElementUV"), node(b"TypedIndex", "add_int32", 1)])
extra.elems.extend([node(b"Version", "add_int32", 100), element])
geo.elems.append(extra)

def file_texture(original, ident, label, uv):
    n = encode_bin.FBXElem(b"Texture")
    n.add_int64(ident)
    n.add_string(label + b"\x00\x01Texture")
    n.add_string(original.props[2])
    n.elems.extend(convert(e) for e in original.elems)
    old, new = first(original, b"Properties70"), first(n, b"Properties70")
    keys = {b"UVSet", b"WrapModeU", b"WrapModeV"}
    new.elems[:] = [d for o,d in zip(old.elems,new.elems,strict=True) if o.id != b"P" or o.props[0] not in keys]
    p = encode_bin.FBXElem(b"P")
    for value in (b"UVSet",b"KString",b"",b"",uv):
        p.add_string(value)
    new.elems.append(p)
    for k in (b"WrapModeU",b"WrapModeV"):
        p = encode_bin.FBXElem(b"P")
        for value in (k,b"enum",b"",b""):
            p.add_string(value)
        p.add_int32(1)
        new.elems.append(p)
    return n

base = file_texture(original_texture,base_id,b"LayerBase",b"TextureUV")
top = file_texture(original_texture,top_id,b"LayerTop",b"DetailUV")
where = next(i for i,n in enumerate(dst_objects.elems) if n.id == b"Texture")
dst_objects.elems[where] = base
dst_objects.elems.append(top)
layer = encode_bin.FBXElem(b"LayeredTexture")
layer.add_int64(layer_id)
layer.add_string(b"LayeredDiffuse\x00\x01LayeredTexture")
layer.add_string(b"")
layer.elems.extend([node(b"BlendModes","add_int32_array",[0,4]),node(b"Alphas","add_float64_array",[1.,.35])])
dst_objects.elems.append(layer)

old, new = first(parsed,b"Connections"),first(target,b"Connections")
found = [c for c in old.elems if c.props[0]==b"OP" and c.props[1]==base_id and c.props[2]==original_material.props[0]]
assert len(found)==1 and found[0].props[3]==b"DiffuseColor"
new.elems[:] = [d for o,d in zip(old.elems,new.elems,strict=True) if o is not found[0]]
new.elems.extend([
    connection(b"OO",original_video.props[0],top_id),
    connection(b"OO",base_id,layer_id),
    connection(b"OO",top_id,layer_id),
    connection(b"OP",layer_id,original_material.props[0],b"DiffuseColor"),
])
definitions,new_defs=first(parsed,b"Definitions"),first(target,b"Definitions")
for o,d in zip(definitions.elems,new_defs.elems,strict=True):
    if o.id==b"Count":
        new_defs.elems[new_defs.elems.index(d)]=node(b"Count","add_int32",o.props[0]+2)
    if o.id==b"ObjectType" and o.props[0]==b"Texture":
        i=next(i for i,n in enumerate(d.elems) if n.id==b"Count")
        d.elems[i]=node(b"Count","add_int32",2)
typ=node(b"ObjectType","add_string",b"LayeredTexture")
typ.elems.append(node(b"Count","add_int32",1))
new_defs.elems.append(typ)
encode_bin.write(str(output),target,version)
print("Independent layered skinned fixture authored, one shared Video and distinct UV sets")
