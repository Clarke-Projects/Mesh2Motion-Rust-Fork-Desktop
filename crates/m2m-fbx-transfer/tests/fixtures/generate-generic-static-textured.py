import sys
from pathlib import Path

import bpy

out=Path(sys.argv[sys.argv.index('--')+1])
bpy.ops.wm.read_factory_settings(use_empty=True)
mesh=bpy.data.meshes.new('TwoMaterialQuad')
mesh.from_pydata([(0,0,0),(1,0,0),(1,1,0),(0,1,0)],[],[(0,1,2),(0,2,3)])
mesh.update()
obj=bpy.data.objects.new('TwoMaterialQuad',mesh);bpy.context.collection.objects.link(obj)
uv=mesh.uv_layers.new(name='SurfaceUV')
for loop,xy in zip(uv.data,[(0,0),(1,0),(1,1),(0,0),(1,1),(0,1)]):loop.uv=xy
im=bpy.data.images.new('AuthoredStaticColors',2,2,alpha=True)
im.pixels[:]=[1,0,0,1,0,1,0,1,0,0,1,1,1,1,0,1]
im.filepath_raw=str(out/'static-authored.png');im.file_format='PNG';im.save();im.pack()
mat=bpy.data.materials.new('Textured');mat.use_nodes=True
tree=mat.node_tree;tex=tree.nodes.new('ShaderNodeTexImage');tex.image=im
tree.links.new(tex.outputs['Color'],tree.nodes.get('Principled BSDF').inputs['Base Color'])
plain=bpy.data.materials.new('Solid');plain.diffuse_color=(.2,.4,.6,1)
mesh.materials.append(mat);mesh.materials.append(plain);mesh.polygons[0].material_index=0;mesh.polygons[1].material_index=1
bpy.context.scene.render.fps=30
bpy.ops.export_scene.fbx(filepath=str(out/'static.fbx'),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y',path_mode='COPY',embed_textures=True)
print('Independent Blender ordinary static two-material source exported')
