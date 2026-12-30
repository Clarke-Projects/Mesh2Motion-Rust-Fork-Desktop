"""Independent Blender authored tangent+binormal layer with positive and mirrored UV triangles."""
import json,sys,runpy
from pathlib import Path
import bpy
from io_scene_fbx import parse_fbx,encode_bin
project,out=map(Path,sys.argv[sys.argv.index('--')+1:]);out.mkdir(parents=True,exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
mesh=bpy.data.meshes.new('TangentQuad');mesh.from_pydata([(0,0,0),(1,0,0),(1,1,0),(0,1,0)],[],[(0,1,2),(0,2,3)]);mesh.update()
obj=bpy.data.objects.new('TangentQuad',mesh);bpy.context.collection.objects.link(obj)
uv=mesh.uv_layers.new(name='SurfaceUV')
for row,xy in zip(uv.data,[(0,0),(1,0),(1,1),(0,0),(0,1),(1,1)]):row.uv=xy
for name in ['TangentPositive','TangentMirrored']:
 mat=bpy.data.materials.new(name);mat.diffuse_color=(.7,.5,.8,1);mesh.materials.append(mat)
mesh.polygons[0].material_index=0;mesh.polygons[1].material_index=1
mesh.calc_tangents(uvmap='SurfaceUV')
expected=[]
for face in mesh.polygons:
 for k in face.loop_indices:
  loop=mesh.loops[k];xyz=mesh.vertices[loop.vertex_index].co;t=loop.tangent
  expected.append([*map(float,xyz),*map(float,t),float(loop.bitangent_sign)])
assert set(r[-1] for r in expected)=={-1.,1.},expected
path=out/'static-tangent.fbx';bpy.ops.export_scene.fbx(filepath=str(path),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y',use_tspace=True)
first=lambda node,id:next(e for e in node.elems if e.id==id)
source,version=parse_fbx.parse(str(path));geo=next(e for e in first(source,b'Objects').elems if e.id==b'Geometry' and e.props[2]==b'Mesh')
for name in [b'LayerElementTangent',b'LayerElementBinormal',b'LayerElementUV']:
 assert len([e for e in geo.elems if e.id==name])==1,(name,[e.id for e in geo.elems])
for name in [b'LayerElementTangent',b'LayerElementBinormal']:
 el=first(geo,name);print(name,[(e.id,list(e.props[0]) if e.id in (b'Tangents',b'Binormals') else e.props) for e in el.elems],flush=True)
helper=runpy.run_path(str(project/'crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py'));convert=helper['convert'];clone=convert(source);g=next(new for old,new in zip(first(source,b'Objects').elems,first(clone,b'Objects').elems,strict=True) if old is geo);g.elems[:]=[e for e in g.elems if e.id!=b'LayerElementBinormal'];encode_bin.write(str(out/'static-tangent-missing-binormal.fbx'),clone,version)
(out/'static-tangent-oracle.json').write_text(json.dumps({'local_rows':expected,'world_rows':[[r[0],r[2],-r[1],r[3],r[5],-r[4],r[6]] for r in expected]},indent=2)+'\n')
print('PASS independent Blender tangent axes and mirrored UV handedness; precise missing-binormal negative fixture')
