"""Independent Blender negative source: a static shape mesh plus authored node motion.
The new static skin route must refuse this instead of silently baking the node
motion into unrelated replacement bones or dropping it from the exported take.
"""
import sys
from pathlib import Path
import bpy
from io_scene_fbx import parse_fbx
folder=Path(sys.argv[sys.argv.index('--')+1]);out=Path(sys.argv[sys.argv.index('--')+2])
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.fbx(filepath=str(folder/'static-morph-nonzero.fbx'))
scene=bpy.context.scene
obj,=[o for o in scene.objects if o.type=='MESH'];keys=obj.data.shape_keys.key_blocks
scene.render.fps=24;scene.frame_start=1;scene.frame_end=25
start=obj.location.copy()
for frame,side,b,w in [(1,0.,.25,.75),(13,.4,.75,.25),(25,0.,.25,.75)]:
 obj.location=start;obj.location.x+=side;obj.keyframe_insert(data_path='location',frame=frame)
 for name,value in [('BendCorner',b),('WidenEdge',w)]:
  keys[name].value=value;keys[name].keyframe_insert(data_path='value',frame=frame)
for anim in (obj.animation_data, obj.data.shape_keys.animation_data):
 for layer in anim.action.layers:
  for strip in layer.strips:
   for bag in strip.channelbags:
    for curve in bag.fcurves:
     for key in curve.keyframe_points:key.interpolation='LINEAR'
scene.frame_set(1)
fp=out/'static-animated-moving-morph.fbx';gp=out/'static-animated-moving-morph.glb'
bpy.ops.export_scene.fbx(filepath=str(fp),add_leaf_bones=False,bake_anim=True,bake_anim_use_all_actions=False,bake_anim_use_nla_strips=False,bake_anim_step=1.0,bake_anim_simplify_factor=0.0,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y')
bpy.ops.export_scene.gltf(filepath=str(gp),export_format='GLB',export_animations=True,export_morph=True,export_morph_normal=True,export_animation_mode='SCENE',export_anim_scene_split_object=False)
# Actual authored source has exact movement at peak and independent scalar shape motion.
scene.frame_set(13);assert abs(obj.location.x-start.x-.4)<1e-6 and abs(keys['BendCorner'].value-.75)<1e-6
print('PASS independent moving-node + scalar shape source',fp,gp,flush=True)
