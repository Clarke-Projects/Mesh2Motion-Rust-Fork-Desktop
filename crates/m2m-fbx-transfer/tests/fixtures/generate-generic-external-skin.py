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
im.filepath_raw=str(out/'external-authored.png');im.file_format='PNG';im.save()
mat=bpy.data.materials.new('AuthoredDiffuse');mat.use_nodes=True
tree=mat.node_tree;tex=tree.nodes.new('ShaderNodeTexImage');tex.image=im
tree.links.new(tex.outputs['Color'],tree.nodes.get('Principled BSDF').inputs['Base Color'])
mesh.materials.append(mat)
bpy.context.scene.render.fps=30

# Preserve the genuine ordinary Blender associate metadata; no monkey patch.
export_options={'add_leaf_bones':False,'apply_scale_options':'FBX_SCALE_ALL','axis_forward':'-Z','axis_up':'Y','path_mode':'RELATIVE','embed_textures':False}
bpy.ops.export_scene.fbx(filepath=str(out/'skin-external.fbx'),bake_anim=False,**export_options)
bpy.context.scene.frame_start=0
bpy.context.scene.frame_end=30
root=obj.pose.bones['Root']
root.location=(0,0,0)
root.keyframe_insert(data_path='location',frame=0)
root.location=(.1,0,0)
root.keyframe_insert(data_path='location',frame=30)
# The exporter bakes the actual pose samples at 30Hz. Source old/new
# qualification compares the independent Blender evaluated deformation.
bpy.context.scene.frame_set(0)
bpy.ops.export_scene.fbx(filepath=str(out/'skin-external-animated.fbx'),bake_anim=True,bake_anim_use_all_actions=False,bake_anim_use_nla_strips=False,bake_anim_simplify_factor=0,**export_options)
print('Independent external-textured skin and animated skin fixtures')
