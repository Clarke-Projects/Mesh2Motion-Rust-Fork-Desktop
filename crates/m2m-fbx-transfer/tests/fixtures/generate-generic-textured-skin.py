import sys
from pathlib import Path

import bpy

out=Path(sys.argv[sys.argv.index('--')+1])
bpy.ops.wm.read_factory_settings(use_empty=True)
arm=bpy.data.armatures.new('Rig')
obj=bpy.data.objects.new('TextureRig',arm)
bpy.context.collection.objects.link(obj)
bpy.context.view_layer.objects.active=obj
obj.select_set(True)
bpy.ops.object.mode_set(mode='EDIT')
b=arm.edit_bones.new('Root');b.head=(0,0,0);b.tail=(0,1,0)
child=arm.edit_bones.new('Child');child.head=(0,1,0);child.tail=(0,2,0);child.parent=b;child.use_connect=True
bpy.ops.object.mode_set(mode='OBJECT')
mesh=bpy.data.meshes.new('TexturedTriangle');mesh.from_pydata([(0,0,0),(0,1,0),(1,1,0)],[],[(0,1,2)]);mesh.update()
m=bpy.data.objects.new('TexturedTriangle',mesh);bpy.context.collection.objects.link(m)
uv=mesh.uv_layers.new(name='TextureUV')
for loop,xy in zip(uv.data,[(0,0),(0,1),(1,1)]):loop.uv=xy
m.vertex_groups.new(name='Root').add([0],1,'REPLACE')
m.vertex_groups.new(name='Child').add([1],1,'REPLACE')
m.vertex_groups['Root'].add([2],.5,'REPLACE');m.vertex_groups['Child'].add([2],.5,'REPLACE')
mod=m.modifiers.new('Skin','ARMATURE');mod.object=obj
im=bpy.data.images.new('AuthoredColors',2,2,alpha=True)
im.pixels[:]=[1,0,0,1,0,1,0,1,0,0,1,1,1,1,0,1]
im.filepath_raw=str(out/'authored.png');im.file_format='PNG';im.save();im.pack()
mat=bpy.data.materials.new('AuthoredDiffuse');mat.use_nodes=True
tree=mat.node_tree;tex=tree.nodes.new('ShaderNodeTexImage');tex.image=im
tree.links.new(tex.outputs['Color'],tree.nodes.get('Principled BSDF').inputs['Base Color'])
mesh.materials.append(mat)
bpy.context.scene.render.fps=30
bpy.ops.export_scene.fbx(filepath=str(out/'skin-authored-associate.fbx'),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y',path_mode='COPY',embed_textures=True)
# Independently authored ordinary-LBS fixture variant. Blender's default
# exporter writes an associate transform even for non-additive ordinary LBS.
# Do NOT change the production decoder to silently ignore it. Keep the intact
# source above and create a deliberate no-associate test variant instead.
from io_scene_fbx import export_fbx_bin

original=export_fbx_bin.elem_data_single_float64_array
removed=[]
def without_associate(parent,name,*args,**kwargs):
    if name==b'TransformAssociateModel':
        removed.append(name)
        return None
    return original(parent,name,*args,**kwargs)
export_fbx_bin.elem_data_single_float64_array=without_associate
try:
    bpy.ops.export_scene.fbx(filepath=str(out/'skin.fbx'),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y',path_mode='COPY',embed_textures=True)
finally:export_fbx_bin.elem_data_single_float64_array=original
assert len(removed)==2,removed
print('Independent Blender authored ordinary-LBS texture fixture variant, omitted explicitly unqualified associate records:',len(removed))
