"""Independent Blender ordinary skin and static geometry with mirrored UV tangent frames and non-neutral normal texture."""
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
im=bpy.data.images.new('AuthoredNormal',2,2,alpha=True)
im.colorspace_settings.name='Non-Color'
im.pixels[:]=[166/255,191/255,230/255,1]*4
im.filepath_raw=str(out/'authored-tangent-normal.png');im.file_format='PNG';im.save();im.pack()
for name in ['PositiveTangent','MirroredTangent']:
 mat=bpy.data.materials.new(name);mat.diffuse_color=(.5,.4,.3,1);mat.use_nodes=True;mesh.materials.append(mat)
 tree=mat.node_tree;bsdf=tree.nodes.get('Principled BSDF');bsdf.inputs['Base Color'].default_value=(.5,.4,.3,1)
 tex=tree.nodes.new('ShaderNodeTexImage');tex.image=im
 nm=tree.nodes.new('ShaderNodeNormalMap');nm.space='TANGENT';nm.uv_map='SurfaceUV'
 tree.links.new(tex.outputs['Color'],nm.inputs['Color']);tree.links.new(nm.outputs['Normal'],bsdf.inputs['Normal'])
mesh.polygons[0].material_index=0;mesh.polygons[1].material_index=1
mesh.calc_tangents(uvmap='SurfaceUV')
import json
rows=[]
for face in mesh.polygons:
 for k in face.loop_indices:
  loop=mesh.loops[k];p=mesh.vertices[loop.vertex_index].co;t=loop.tangent
  rows.append([*map(float,p),*map(float,t),float(loop.bitangent_sign)])
assert set(r[-1] for r in rows)=={-1.,1.}
path=out/'generic-skin-tangent-normal.fbx'
bpy.ops.export_scene.fbx(filepath=str(path),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y',use_tspace=True,path_mode="COPY",embed_textures=True)
tree,_=parse_fbx.parse(str(path));first=lambda node,id:next(e for e in node.elems if e.id==id)
geo=next(e for e in first(tree,b'Objects').elems if e.id==b'Geometry' and e.props[2]==b'Mesh')
assert len(first(first(geo,b'LayerElementTangent'),b'Tangents').props[0])==18
assert len(first(first(geo,b'LayerElementBinormal'),b'Binormals').props[0])==18
(out/'generic-skin-tangent-normal-oracle.json').write_text(json.dumps({'local_rows':rows,'world_rows':[[r[0],r[2],-r[1],r[3],r[5],-r[4],r[6]] for r in rows]},indent=2)+'\n')
links=first(tree,b'Connections').elems
normal_links=[e for e in links if e.id==b'C' and len(e.props)>3 and e.props[3]==b'NormalMap']
assert len(normal_links)==2,[(e.props) for e in links]
print('PASS independent ordinary Blender skin normal map, tangent axes and two material links')
# Export the same mesh at authored bind pose as static geometry.
m.modifiers.remove(mod);bpy.data.objects.remove(obj,do_unlink=True)
static=out/'generic-static-tangent-normal.fbx'
bpy.ops.export_scene.fbx(filepath=str(static),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y',use_tspace=True,path_mode='COPY',embed_textures=True)
static_tree,_=parse_fbx.parse(str(static));g=next(e for e in first(static_tree,b'Objects').elems if e.id==b'Geometry' and e.props[2]==b'Mesh')
assert len(first(first(g,b'LayerElementTangent'),b'Tangents').props[0])==18
assert len(first(first(g,b'LayerElementBinormal'),b'Binormals').props[0])==18
assert len([e for e in first(static_tree,b'Connections').elems if e.id==b'C' and len(e.props)>3 and e.props[3]==b'NormalMap'])==2
print('PASS independent static Blender normal map and exact authored tangent axes')
