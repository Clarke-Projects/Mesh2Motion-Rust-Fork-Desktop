"""Independent Blender contained GLB morph reference from the verified FBX fixture."""
import sys
from pathlib import Path
import bpy
folder=Path(sys.argv[sys.argv.index('--')+1]);source=folder/'static-morph-zero.fbx'
bpy.ops.wm.read_factory_settings(use_empty=True);bpy.ops.import_scene.fbx(filepath=str(source));bpy.context.view_layer.update()
obj,=[o for o in bpy.context.scene.objects if o.type=='MESH'];keys=obj.data.shape_keys.key_blocks;assert len(keys)==3 and all(k.value==0. for k in keys[1:]);
bpy.ops.export_scene.gltf(filepath=str(folder/'static-morph-zero.glb'),export_format='GLB',export_animations=False,export_morph=True,export_morph_normal=True)
print('PASS independent Blender contained static GLB with two zero-default morph targets')
