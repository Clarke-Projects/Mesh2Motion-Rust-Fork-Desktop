"""Independent actual Blender animated two-target FBX and GLB reference."""
import sys,json
from pathlib import Path
import bpy
from io_scene_fbx import parse_fbx
folder=Path(sys.argv[sys.argv.index('--')+1]);out=folder/'animated';out.mkdir(exist_ok=True)
def first(obj,key): return next(e for e in obj.elems if e.id==key)
for kind in ['static','skinned']:
 bpy.ops.wm.read_factory_settings(use_empty=True);bpy.ops.import_scene.fbx(filepath=str(folder/f'{kind}-morph-nonzero.fbx'));obj,=[o for o in bpy.context.scene.objects if o.type=='MESH'];keys=obj.data.shape_keys.key_blocks;scene=bpy.context.scene
 scene.render.fps=24;scene.frame_start=1;scene.frame_end=25
 for frame,b,w in [(1,.25,.75),(13,.75,.25),(25,.25,.75)]:
  keys['BendCorner'].value=b;keys['BendCorner'].keyframe_insert(data_path='value',frame=frame);keys['WidenEdge'].value=w;keys['WidenEdge'].keyframe_insert(data_path='value',frame=frame)
 action=obj.data.shape_keys.animation_data.action
 for layer in action.layers:
  for strip in layer.strips:
   for bag in strip.channelbags:
    for curve in bag.fcurves:
     for key in curve.keyframe_points:key.interpolation='LINEAR'
 oracle=[]
 for frame in [1,4,7,10,13,16,19,22,25]:
  scene.frame_set(frame);e=obj.evaluated_get(bpy.context.evaluated_depsgraph_get());oracle.append({'frame':frame,'seconds':(frame-1)/24,'weights':[keys['BendCorner'].value,keys['WidenEdge'].value],'positions':[list(e.matrix_world@v.co) for v in e.data.vertices]})
 scene.frame_set(1)
 fp=out/f'{kind}-animated-morph.fbx'; gp=out/f'{kind}-animated-morph.glb'
 bpy.ops.export_scene.fbx(filepath=str(fp),add_leaf_bones=False,bake_anim=True,bake_anim_use_all_actions=False,bake_anim_use_nla_strips=False,bake_anim_step=1.0,bake_anim_simplify_factor=0.0,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y')
 bpy.ops.export_scene.gltf(filepath=str(gp),export_format='GLB',export_animations=True,export_morph=True,export_morph_normal=True)
 tree,_=parse_fbx.parse(str(fp));objs=first(tree,b'Objects').elems;conns=first(tree,b'Connections').elems;channels=[o for o in objs if o.id==b'Deformer' and o.props[2]==b'BlendShapeChannel'];ids={o.props[0]:o.props[1].decode(errors='replace') for o in channels};curve_targets=[e.props for e in conns if e.props[0]==b'OP' and e.props[2] in ids];assert len(curve_targets)==2,curve_targets
 (out/f'{kind}-animated-morph-oracle.json').write_text(json.dumps({'samples':oracle,'raw_channel_targets':[(str(x[1]),str(x[2]),str(x[3])) for x in curve_targets]},indent=2))
 print('PASS independently authored animation shape targets',kind,curve_targets,flush=True)
