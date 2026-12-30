"""Original procedural interchange QA fixture. No external model/motion input.

Run in pinned existing Blender:
  blender --background --factory-startup --threads 1 --python generate-owned-interchange.py -- OUT
Only OUT is written. Outputs are candidates until independent readers qualify them.
The Mixamo namespace is a format-compatibility naming convention from the
project's mapper, not an attribution of this original synthetic robot.
"""
from pathlib import Path
import math
import sys
import hashlib
import json
import bpy
from io_scene_fbx import export_fbx_bin, parse_fbx, encode_bin

OUT = Path(sys.argv[sys.argv.index("--") + 1]).resolve(strict=True)
assert OUT.is_dir()
# Absolute authored coordinates in Blender metres. Independent geometric
# test rig; no source rig, source transforms, meshes or animation read.
spec = []
def add(name, parent, head, tail):
    spec.append(("mixamorig:" + name, None if parent is None else "mixamorig:" + parent, head, tail))
def chain(names, points, parent=None):
    for i, n in enumerate(names):
        add(n, parent, points[i], points[i+1])
        parent = n
chain(["Hips","Spine","Spine1","Spine2","Neck","Head","HeadTop_End"],
      [(0,0,z) for z in (.86,1.02,1.20,1.36,1.49,1.58,1.77,1.85)])
for side, sign in (("Left",1),("Right",-1)):
    chain([side+"Shoulder",side+"Arm",side+"ForeArm",side+"Hand"],
          [(sign*x,0,z) for x,z in ((.04,1.34),(.20,1.43),(.51,1.40),(.76,1.36),(.89,1.36))], "Spine2")
    for idx, finger in enumerate(("Thumb","Index","Middle","Ring","Pinky")):
        y=(idx-2)*.028
        chain([side+"Hand"+finger+str(i) for i in range(1,5)],
              [(sign*(.88+i*.038),y+(i*.007 if finger=="Thumb" else 0),1.36-i*.004) for i in range(5)],side+"Hand")
    chain([side+"UpLeg",side+"Leg",side+"Foot",side+"ToeBase",side+"Toe_End"],
          [(sign*.12,y,z) for y,z in ((0,.84),(.015,.47),(-.012,.12),(-.13,.07),(-.23,.07),(-.29,.07))],"Hips")
assert len(spec)==65
names=[n for n,_,_,_ in spec]
fps=30
scene_start=1
def reset():
    bpy.ops.wm.read_factory_settings(use_empty=True)
    s=bpy.context.scene
    s.render.fps=fps
    s.render.fps_base=1.0
    s.frame_start=scene_start
    s.frame_end=61
def armature(end):
    reset()
    arm=bpy.data.armatures.new("OriginalFixtureJoints")
    obj=bpy.data.objects.new("SyntheticArmature",arm)
    bpy.context.collection.objects.link(obj)
    bpy.context.view_layer.objects.active=obj
    obj.select_set(True)
    bpy.ops.object.mode_set(mode="EDIT")
    for n,p,h,t in spec:
        bone=arm.edit_bones.new(n)
        bone.head=h
        bone.tail=t
        if p: bone.parent=arm.edit_bones[p]
    bpy.ops.object.mode_set(mode="OBJECT")
    s=bpy.context.scene;s.frame_end=end
    # Analytic independent, varied multi-axis channels at known source times.
    # No mocap or imported animation. Every bone receives explicit nonzero
    # test rotations, including functional end-joint compatibility names.
    frames=[scene_start, (scene_start+end)//2, end]
    for i, pbone in enumerate(obj.pose.bones):
        pbone.rotation_mode="XYZ"
        a=(i%7+1)*.025
        for j, f in enumerate(frames):
            pbone.rotation_euler=(0,0,0) if j==0 else (a*j,(-1)**i*a*j/3, a/4*(j%2))
            pbone.keyframe_insert(data_path="rotation_euler",frame=f,group=pbone.name)
            if i==0:
                pbone.location=[(0,0,0),(.07,.025,.02),(.13,-.018,.04)][j]
                pbone.keyframe_insert(data_path="location",frame=f,group=pbone.name)
    action=obj.animation_data.action
    action.name="AnalyticJointMotion"
    # Set authored linear interpolation on Blender 4.x/5.x action stacks.
    # Refuse unknown API rather than silently exporting Bezier.
    curves=[]
    if hasattr(action,"fcurves"):
        curves=list(action.fcurves)
    else:
        for layer in action.layers:
            for strip in layer.strips:
                for bag in strip.channelbags:
                    curves.extend(bag.fcurves)
    assert curves
    for curve in curves:
        for key in curve.keyframe_points:key.interpolation="LINEAR"
    bpy.context.scene.frame_set(scene_start)
    return obj

def meshes(arm, textured):
    # Two distinct mesh surfaces both share the same 65-joint hierarchy.
    # Geometry is original low-poly bent plates, not human model data.
    # Every joint influences a face; mixed weights on one corner per plate.
    for index,name in enumerate(("AuthoredPanelsA","AuthoredPanelsB")):
        vs=[]; faces=[]; groups=[]
        for i,(bone,_,h,t) in enumerate(spec):
            z=(index*2-1)*.016
            k=len(vs);x,y,hz=h
            # A folded quadrilateral (two planes) and adjacent triangle
            # exercise indexing, UV seams, flat corner normals, triangulation.
            d=.008+(i%4)*.001
            vs.extend([(x,y+z,hz),(x+d,y+z,hz+.006),(x+d,y+z+d,hz+.017),
                       (x,y+z+d,hz+.004),(x-d,y+z,hz+.008)])
            faces.extend([(k,k+1,k+2,k+3),(k,k+3,k+4)])
            groups.append((bone,list(range(k,k+5))))
        data=bpy.data.meshes.new(name)
        data.from_pydata(vs,[],faces);data.update()
        ob=bpy.data.objects.new(name,data)
        bpy.context.collection.objects.link(ob)
        uv=data.uv_layers.new(name="AuthoredUV")
        for p in data.polygons:
            p.use_smooth=False
            for j,li in enumerate(p.loop_indices):uv.data[li].uv=((j%2)*.75+.1,(j//2)*.7+.1)
        for n in names:ob.vertex_groups.new(name=n)
        for i,(n,rows) in enumerate(groups):
            ob.vertex_groups[n].add(rows[:-1],1.,"REPLACE")
            ob.vertex_groups[n].add(rows[-1:],.75,"REPLACE")
            ob.vertex_groups[names[(i+1)%len(names)]].add(rows[-1:],.25,"REPLACE")
        mod=ob.modifiers.new("OriginalFixtureSkin","ARMATURE");mod.object=arm
        mat=bpy.data.materials.new(name+"Color")
        mat.diffuse_color=(.2,.6,.35,1) if index==0 else (.75,.15,.4,1)
        if textured:
            mat.use_nodes=True
            image=bpy.data.images.new(name+"ColorTest",2,2,alpha=True)
            image.pixels[:]=[1,.2,.1,1,.1,1,.2,1,.2,.1,1,1,.5,.6,.7,1]
            image.filepath_raw=str(OUT/(name+"ColorTest.png"))
            image.file_format="PNG";image.save();image.pack()
            tex=mat.node_tree.nodes.new("ShaderNodeTexImage");tex.image=image
            mat.node_tree.links.new(tex.outputs["Color"],mat.node_tree.nodes.get("Principled BSDF").inputs["Base Color"])
        data.materials.append(mat)

def export_fbx(path, skinned):
    # Same independently authored no-associate ordinary-LBS fixture seam as
    # generate-generic-textured-skin.py; no production decoder change.
    original=export_fbx_bin.elem_data_single_float64_array
    count=0
    def omit(parent,name,*args,**kwargs):
        nonlocal count
        if name==b"TransformAssociateModel":
            count+=1
            return None
        return original(parent,name,*args,**kwargs)
    export_fbx_bin.elem_data_single_float64_array=omit
    try:
        bpy.ops.export_scene.fbx(filepath=str(path), add_leaf_bones=False,
            bake_anim=True, bake_anim_use_all_bones=True, bake_anim_use_nla_strips=False,
            bake_anim_use_all_actions=False, bake_anim_force_startend_keying=True,
            bake_anim_step=1.0, bake_anim_simplify_factor=0.0, apply_scale_options="FBX_SCALE_ALL",
            axis_forward="-Z",axis_up="Y",path_mode="COPY",embed_textures=skinned)
    finally:export_fbx_bin.elem_data_single_float64_array=original
    assert (count==0 if not skinned else count>0),count

# Pure binary FBX record cloning helper uses only newly generated synthetic
# files. It explicitly does not read or retain any existing fixture bytes.
METHODS = dict(zip("BCZYILFDRSilfdbc", (
    "add_bool", "add_char", "add_int8", "add_int16", "add_int32", "add_int64",
    "add_float32", "add_float64", "add_bytes", "add_string", "add_int32_array",
    "add_int64_array", "add_float32_array", "add_float64_array", "add_bool_array",
    "add_byte_array",
), strict=True))
def convert(node):
    out=encode_bin.FBXElem(node.id)
    for tag,val in zip(node.props_type,node.props,strict=True):
        getattr(out,METHODS[chr(tag)])(val)
    out.elems.extend(convert(c) for c in node.elems)
    return out
def first(n,name):return next(e for e in n.elems if e.id==name)
def rewrite(source,dest,mode=None,step=False):
    raw,ver=parse_fbx.parse(str(source));d=convert(raw)
    if mode is not None:
        settings=first(first(d,b"GlobalSettings"),b"Properties70")
        originals=first(first(raw,b"GlobalSettings"),b"Properties70")
        for i,p in enumerate(originals.elems):
            if p.props[0]==b"TimeMode":
                replacement=encode_bin.FBXElem(b"P")
                for val in p.props[:4]:replacement.add_string(val)
                replacement.add_int32(mode)
                settings.elems[i]=replacement
    if step:
        count=0
        for source_curve,curve in zip(first(raw,b"Objects").elems,first(d,b"Objects").elems,strict=True):
            if source_curve.id==b"AnimationCurve":
                source_flags=first(source_curve,b"KeyAttrFlags")
                flags=first(curve,b"KeyAttrFlags")
                # Uniform constant-previous (FBX eInterpolationConstant=2);
                # preserve exact authored tick/value arrays. New array has
                # same number of reference records, no copied third-party data.
                flags.props.clear();flags.props_type.clear()
                flags.add_int32_array([2]*len(source_flags.props[0]))
                count+=1
        assert count>0
    encode_bin.write(str(dest),d,ver)
    check,_=parse_fbx.parse(str(dest))
    # Confirm intended clone scope; no geometry/animation data changes in
    # clock variants. This is a genuine fixture generator, not a held asset
    # sanitizer.
    if mode is not None and not step:
        assert all(a==b for a,b in zip(raw.elems,check.elems,strict=True) if a.id not in {b"GlobalSettings",b"FileId",b"CreationTime"})

BASENAMES={b'AuthoredPanelsAColorTest.png',b'AuthoredPanelsBColorTest.png'}
def changes(n,path):
 # Full exact record scopes, not global text substitution.
 if path in [(b'',b'Objects',b'Texture',b'FileName'),(b'',b'Objects',b'Texture',b'RelativeFilename'),(b'',b'Objects',b'Video',b'Filename'),(b'',b'Objects',b'Video',b'RelativeFilename')]:
  assert len(n.props)==1
  i=0
 elif path==(b'',b'Objects',b'Video',b'Properties70',b'P') and n.props[:4]==[b'Path',b'KString',b'Url',b'']:
  assert len(n.props)==5
  i=4
 else:return {}
 old=n.props[i];assert isinstance(old,bytes)
 new=old.replace(b'\\',b'/').rsplit(b'/',1)[-1];assert new in BASENAMES
 return {i:new}
def convert_paths(n,path=()):
 path=path+(n.id,)
 new=encode_bin.FBXElem(n.id);m=changes(n,path)
 for i,(tag,value) in enumerate(zip(n.props_type,n.props,strict=True)):
  getattr(new,METHODS[chr(tag)])(m.get(i,value))
 new.elems.extend(convert_paths(c,path) for c in n.elems)
 return new
def compare(a,b,path=(),diff=None):
 path=path+(a.id,);assert a.id==b.id and a.props_type==b.props_type
 changed=changes(a,path)
 assert len(a.props)==len(b.props)
 for i,(old,new) in enumerate(zip(a.props,b.props,strict=True)):
  assert new==changed.get(i,old),(path,i)
  if old!=new:
   diff.append({'record':'/'.join(x.decode() for x in path),'property_index':i,'old_sha256':hashlib.sha256(old).hexdigest(),'new_basename':new.decode()})
 assert len(a.elems)==len(b.elems)
 for x,y in zip(a.elems,b.elems,strict=True):compare(x,y,path,diff)
def relative_paths(src,dst):
    a,ver=parse_fbx.parse(str(src));assert ver==7400
    encode_bin.write(str(dst),convert_paths(a),ver)
    c,ver2=parse_fbx.parse(str(dst));assert ver2==ver
    diff=[];compare(a,c,diff=diff)
    assert len(diff)==10
    before=src.read_bytes();after=dst.read_bytes()
    assert b'/home/' not in after
    return {"input_sha256":hashlib.sha256(before).hexdigest(),
            "output_sha256":hashlib.sha256(after).hexdigest(),
            "exact_tree_equal_outside_ten_path_strings":True,
            "changes":diff}

# Raw original generated bytes remain in temporary private fixture witness
# directory until the relative-path proof completes. Public output never
# contains the host path or intermediate raw file.
import tempfile
with tempfile.TemporaryDirectory(prefix="owned-fbx-authored-",dir=OUT) as tmp:
    raw=Path(tmp)/"owned-multijoint-textured.fbx"
    arm=armature(61);meshes(arm,True);export_fbx(raw,True)
    texture_path_provenance=relative_paths(raw,OUT/"owned-multijoint-textured.fbx")

linear=OUT/"owned-multijoint-linear.fbx"
armature(61);export_fbx(linear,False)
rewrite(linear,OUT/"owned-multijoint-step.fbx",step=True)
rewrite(linear,OUT/"owned-multijoint-rate-ntsc.fbx",mode=9)
rewrite(linear,OUT/"owned-multijoint-rate-ntsc120.fbx",mode=18)
# Distinct synthetic no-image GLB for Three/jsdom retarget diagnostics.
# Preserve existing short 2/30 s actual bake fixture contract; 65 mapper
# functional names, all independently authored transforms and motion.
arm=armature(3);meshes(arm,False)
bpy.ops.export_scene.gltf(filepath=str(OUT/"owned-multijoint-retarget.glb"),
    export_format="GLB",export_animations=True,export_skins=True,
    export_force_sampling=True,export_frame_range=True)
# Source-only declared values, not verified production decoder results.
report={"origin":"Original procedural fixture; no external source inputs",
        "bone_names":names,"bones":len(names),"rest_geometry":"two manually constructed plates per joint",
        "authored_fbx_source_fps":fps,"authored_fbx_frame_range":[1,61],
        "authored_glb_frame_range":[1,3],"declared_clock_modes":{"ntsc":9,"ntsc120":18},
        "texture_path_provenance":texture_path_provenance,"files":{}}
for p in sorted(OUT.iterdir()):
    if p.suffix in {".fbx",".glb",".png"}:
        report["files"][p.name]={"bytes":p.stat().st_size,"sha256":hashlib.sha256(p.read_bytes()).hexdigest()}
# Independently read the exact integer FBX time rows: Blender rounds a few
# frame positions one tick below their ideal rational clock. The test oracle
# must preserve those source ticks, not substitute a mathematical grid.
raw_tick_rows=[]
for suffix in ("linear", "step", "rate-ntsc", "rate-ntsc120"):
    tree,_=parse_fbx.parse(str(OUT/f"owned-multijoint-{suffix}.fbx"))
    rows=[tuple(first(curve,b"KeyTime").props[0]) for curve in first(tree,b"Objects").elems if curve.id==b"AnimationCurve"]
    assert len(rows)==594 and len(set(rows))==1 and len(rows[0])==61
    raw_tick_rows.append(rows[0])
assert len(set(raw_tick_rows))==1
report["raw_curve_key_ticks"]=list(raw_tick_rows[0])
report["raw_curve_key_ticks_provenance"]="Blender independent raw FBX parse, all 594 KeyTime arrays identical in each of four skeleton-only sources; exact exporter rounding retained"
(OUT/"owned-fixtures-source-manifest.json").write_text(json.dumps(report,indent=2)+"\n")
