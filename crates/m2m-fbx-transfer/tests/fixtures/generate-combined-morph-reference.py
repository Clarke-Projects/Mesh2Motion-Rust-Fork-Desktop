"""Actual Blender source skeletal and shape animation, one combined take."""
import bpy,sys,json,math
from pathlib import Path
out=Path(sys.argv[sys.argv.index('--')+1]);out.mkdir(exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.fbx(filepath=str(out.parent/'skinned-morph-nonzero.fbx'))
obj,=[o for o in bpy.context.scene.objects if o.type=='MESH'];arm,=[o for o in bpy.context.scene.objects if o.type=='ARMATURE']
keys=obj.data.shape_keys.key_blocks;scene=bpy.context.scene
scene.render.fps=24;scene.frame_start=1;scene.frame_end=25
bone=arm.pose.bones['Child'];bone.rotation_mode='XYZ'
for frame,b,w,angle in [(1,.25,.75,0.),(13,.75,.25,math.pi/3),(25,.25,.75,0.)]:
 keys['BendCorner'].value=b;keys['BendCorner'].keyframe_insert(data_path='value',frame=frame);keys['WidenEdge'].value=w;keys['WidenEdge'].keyframe_insert(data_path='value',frame=frame)
 bone.rotation_euler=(0.,0.,angle);bone.keyframe_insert(data_path='rotation_euler',frame=frame)
for action in [obj.data.shape_keys.animation_data.action,arm.animation_data.action]:
 for layer in action.layers:
  for strip in layer.strips:
   for bag in strip.channelbags:
    for curve in bag.fcurves:
     for k in curve.keyframe_points:k.interpolation='LINEAR'
samples=[]
for frame in range(1,26):
 scene.frame_set(frame);e=obj.evaluated_get(bpy.context.evaluated_depsgraph_get());samples.append({'frame':frame,'seconds':(frame-1)/24,'weights':[keys['BendCorner'].value,keys['WidenEdge'].value],'positions':[list(e.matrix_world@v.co) for v in e.data.vertices]})
scene.frame_set(1)
bpy.ops.export_scene.fbx(filepath=str(out/'skinned-combined-morph.fbx'),add_leaf_bones=False,bake_anim=True,bake_anim_use_all_actions=False,bake_anim_use_nla_strips=False,bake_anim_step=1.0,bake_anim_simplify_factor=0.0,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y')
bpy.ops.export_scene.gltf(filepath=str(out/'skinned-combined-morph.glb'),export_format='GLB',export_animations=True,export_animation_mode='SCENE',export_anim_scene_split_object=False,export_morph=True,export_morph_normal=True)
(out/'skinned-combined-morph-oracle.json').write_text(json.dumps({'samples':samples},indent=2))
print('PASS actual authored simultaneous skeleton and shape animation',flush=True)
