"""Independent Blender ordinary skin with positive and mirrored UV tangent frames."""
import sys
from pathlib import Path
import bpy
from io_scene_fbx import parse_fbx
out=Path(sys.argv[sys.argv.index('--')+1]);out.mkdir(parents=True,exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
arm=bpy.data.armatures.new('Rig');obj=bpy.data.objects.new('TangentRig',arm);bpy.context.collection.objects.link(obj)
bpy.context.view_layer.objects.active=obj;obj.select_set(True);bpy.ops.object.mode_set(mode='EDIT')
b=arm.edit_bones.new('Root');b.head=(0,0,0);b.tail=(0,1,0)
c=arm.edit_bones.new('Child');c.head=(0,1,0);c.tail=(0,2,0);c.parent=b;c.use_connect=True
bpy.ops.object.mode_set(mode='OBJECT')
mesh=bpy.data.meshes.new('TangentSkinQuad');mesh.from_pydata([(0,0,0),(1,0,0),(1,1,0),(0,1,0)],[],[(0,1,2),(0,2,3)]);mesh.update()
m=bpy.data.objects.new('TangentSkinQuad',mesh);bpy.context.collection.objects.link(m)
uv=mesh.uv_layers.new(name='SurfaceUV')
for loop,xy in zip(uv.data,[(0,0),(1,0),(1,1),(0,0),(0,1),(1,1)]):loop.uv=xy
m.vertex_groups.new(name='Root').add([0,1],1,'REPLACE');m.vertex_groups.new(name='Child').add([3],1,'REPLACE');m.vertex_groups['Root'].add([2],.5,'REPLACE');m.vertex_groups['Child'].add([2],.5,'REPLACE')
mod=m.modifiers.new('Skin','ARMATURE');mod.object=obj
for name in ['PositiveTangent','MirroredTangent']:
 mat=bpy.data.materials.new(name);mat.diffuse_color=(1,1,1,1);mesh.materials.append(mat)
mesh.polygons[0].material_index=0;mesh.polygons[1].material_index=1
mesh.calc_tangents(uvmap='SurfaceUV')
import json
rows=[]
for face in mesh.polygons:
 for k in face.loop_indices:
  loop=mesh.loops[k];p=mesh.vertices[loop.vertex_index].co;t=loop.tangent
  rows.append([*map(float,p),*map(float,t),float(loop.bitangent_sign)])
assert set(r[-1] for r in rows)=={-1.,1.}
path=out/'generic-skin-tangent.fbx'
bpy.ops.export_scene.fbx(filepath=str(path),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y',use_tspace=True)
tree,_=parse_fbx.parse(str(path));first=lambda node,id:next(e for e in node.elems if e.id==id)
geo=next(e for e in first(tree,b'Objects').elems if e.id==b'Geometry' and e.props[2]==b'Mesh')
assert len(first(first(geo,b'LayerElementTangent'),b'Tangents').props[0])==18
assert len(first(first(geo,b'LayerElementBinormal'),b'Binormals').props[0])==18
(out/'generic-skin-tangent-oracle.json').write_text(json.dumps({'local_rows':rows,'world_rows':[[r[0],r[2],-r[1],r[3],r[5],-r[4],r[6]] for r in rows]},indent=2)+'\n')
print('PASS independent ordinary Blender skin with two material tangent UV signs and exact raw pair')
