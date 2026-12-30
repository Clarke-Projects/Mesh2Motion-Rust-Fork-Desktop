"""Independent Blender contained GLB with exact authored nonzero defaults."""
import sys
from pathlib import Path
import bpy
folder=Path(sys.argv[sys.argv.index('--')+1]);source=folder/'static-morph-nonzero.fbx'
bpy.ops.wm.read_factory_settings(use_empty=True);bpy.ops.import_scene.fbx(filepath=str(source));bpy.context.view_layer.update()
obj,=[o for o in bpy.context.scene.objects if o.type=='MESH'];keys=obj.data.shape_keys.key_blocks;assert len(keys)==3 and abs(keys['BendCorner'].value-.25)<1e-6 and abs(keys['WidenEdge'].value-.75)<1e-6
bpy.ops.export_scene.gltf(filepath=str(folder/'static-morph-nonzero.glb'),export_format='GLB',export_animations=False,export_morph=True,export_morph_normal=True)
print('PASS independent Blender contained static GLB with two nonzero-default morph targets')
