"""Static left-handed FBX authored basis witness.
Blender's importer assumes right-handed FBX axes. Load the independently
authored right-handed originals in Blender, then apply the exact signed basis
matrix ourselves to generate the left-handed world/UV oracle; never ask
Blender to guess the left-handed format or use the project decoder.
"""
import json
import runpy
import sys
from pathlib import Path
import bpy
from io_scene_fbx import encode_bin, parse_fbx
project, out = map(Path, sys.argv[sys.argv.index("--") + 1:])
helper=runpy.run_path(str(project/"crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert,first=helper["convert"],helper["first"]
fixtures=project/"crates/m2m-fbx-transfer/tests/fixtures"
cases=[
 ("generic-static-textured.fbx","generic-static-left-x.fbx",{b"CoordAxisSign":-1},[(0,-1),(1,1),(2,1)]),
 ("generic-static-textured.fbx","generic-static-left-z.fbx",{b"FrontAxisSign":-1},[(0,1),(1,1),(2,-1)]),
 ("generic-static-textured.fbx","generic-static-left-xz.fbx",{b"CoordAxis":2,b"FrontAxis":0},[(2,1),(1,1),(0,1)]),
 ("generic-static-reflected-attachment.fbx","generic-static-left-local-reflected.fbx",{b"CoordAxisSign":-1},[(0,-1),(1,1),(2,1)]),
]
oracle={}
for original,name,changes,axis_map in cases:
 src,version=parse_fbx.parse(str(fixtures/original));dst=convert(src)
 a=first(first(src,b"GlobalSettings"),b"Properties70")
 b=first(first(dst,b"GlobalSettings"),b"Properties70")
 props={x.props[0]:x.props[4] for x in a.elems if len(x.props)==5}
 assert [props[x] for x in (b"CoordAxis",b"CoordAxisSign",b"UpAxis",b"UpAxisSign",b"FrontAxis",b"FrontAxisSign")]==[0,1,1,1,2,1]
 for k,v in changes.items():
  i=next(i for i,x in enumerate(a.elems) if x.props[0]==k)
  elm=encode_bin.FBXElem(b"P")
  for item in a.elems[i].props[:4]:elm.add_string(item)
  elm.add_int32(v);b.elems[i]=elm
 path=out/name;encode_bin.write(str(path),dst,version)
 check,_=parse_fbx.parse(str(path))
 for x,y in zip(src.elems,check.elems,strict=True):
  if x.id!=b"GlobalSettings":assert x==y,x.id
  else:
   for old,new in zip(first(x,b"Properties70").elems,first(y,b"Properties70").elems,strict=True):
    if old.props[0] not in changes:assert old==new
    else:assert old.props[:4]==new.props[:4] and new.props[4]==changes[old.props[0]]
 bpy.ops.wm.read_factory_settings(use_empty=True)
 bpy.ops.import_scene.fbx(filepath=str(fixtures/original))
 bpy.context.view_layer.update()
 corners=[]
 for obj in bpy.context.scene.objects:
  if obj.type!="MESH":continue
  mesh=obj.data;mesh.calc_loop_triangles();uv=mesh.uv_layers.get("SurfaceUV")
  assert uv is not None
  for tri in mesh.loop_triangles:
   for i in tri.loops:
    p=obj.matrix_world@mesh.vertices[mesh.loops[i].vertex_index].co
    xyz=[p.x,p.z,-p.y] # Blender's Z-up to canonical source RH Y-up
    expected=[xyz[c]*sign for c,sign in axis_map]
    corners.append([*map(float,expected),*map(float,uv.data[i].uv)])
 assert len(corners)==6
 oracle[name]=sorted(corners)
 print("PASS independent Blender RH original, exact raw basis patch and analytic reflected world/UV",name,flush=True)
(out/"static-left-handed-oracle.json").write_text(json.dumps(oracle,indent=2)+"\n")
