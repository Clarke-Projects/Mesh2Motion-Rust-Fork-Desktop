"""Independent raw Blender author of static FBX attachment/reflection and layered scene.
Never use the application importer to manufacture the raw source or its oracle.
"""
import json
import runpy
import sys
from pathlib import Path
import bpy
from io_scene_fbx import encode_bin, parse_fbx
project, out = map(Path, sys.argv[sys.argv.index("--")+1:])
helper=runpy.run_path(str(project/"crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert,first=helper["convert"],helper["first"]
fixtures=project/"crates/m2m-fbx-transfer/tests/fixtures"
def prop(parent,raw_parent,name,kind,values):
    n=encode_bin.FBXElem(b"P")
    for v in [name,kind,b"",b"A"]: n.add_string(v)
    for v in values:n.add_float64(v)
    idx=[i for i,x in enumerate(raw_parent.elems) if x.id==b"P" and x.props and x.props[0]==name]
    assert len(idx)<=1
    if idx:parent.elems[idx[0]]=n
    else:parent.elems.append(n)
def snap(file):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=str(file))
    bpy.context.view_layer.update()
    corners=[]
    for obj in bpy.context.scene.objects:
        if obj.type!="MESH":continue
        mesh=obj.data
        mesh.calc_loop_triangles()
        uv=mesh.uv_layers.get("SurfaceUV")
        assert uv is not None
        for tri in mesh.loop_triangles:
            for i in tri.loops:
                p=obj.matrix_world@mesh.vertices[mesh.loops[i].vertex_index].co
                # Blender world Z-up -> canonical right-handed Y-up.
                xyz=[p.x,p.z,-p.y]
                corners.append([*[float(x) for x in xyz],*[float(x) for x in uv.data[i].uv]])
    assert len(corners)==6
    return sorted(corners)
oracle={}
for name,negative in [("generic-static-geometric-attachment.fbx",False),("generic-static-reflected-attachment.fbx",True)]:
    src,v=parse_fbx.parse(str(fixtures/"generic-static-textured.fbx"));dst=convert(src)
    raw,objects=first(src,b"Objects"),first(dst,b"Objects")
    old=next(x for x in raw.elems if x.id==b"Model" and x.props[2]==b"Mesh")
    obj=next(y for x,y in zip(raw.elems,objects.elems,strict=True) if x.props[0]==old.props[0]);p=first(obj,b"Properties70")
    prop(p,first(old,b"Properties70"),b"GeometricTranslation",b"Vector3D",[.3,.2,.1])
    prop(p,first(old,b"Properties70"),b"GeometricRotation",b"Vector3D",[10.,20.,30.])
    prop(p,first(old,b"Properties70"),b"GeometricScaling",b"Vector3D",[1.2,.7,1.4])
    if negative:prop(p,first(old,b"Properties70"),b"Lcl Scaling",b"Lcl Scaling",[-1.,1.,1.])
    path=out/name;encode_bin.write(str(path),dst,v)
    check,_=parse_fbx.parse(str(path))
    for a,b in zip(raw.elems,first(check,b"Objects").elems,strict=True):
        if a.props[0]==old.props[0]:
            assert [x for x in a.elems if x.id!=b"Properties70"]==[x for x in b.elems if x.id!=b"Properties70"]
            expected={b"GeometricTranslation",b"GeometricRotation",b"GeometricScaling",b"Lcl Scaling"}
            for x,y in [(a,b)]:
                pa={z.props[0]:z for z in first(x,b"Properties70").elems}
                pb={z.props[0]:z for z in first(y,b"Properties70").elems}
                assert {k:z for k,z in pa.items() if k not in expected}=={k:z for k,z in pb.items() if k not in expected}
        else: assert a==b
    assert first(src,b"Connections")==first(check,b"Connections")
    oracle[name]=snap(path)
    print("PASS independent Blender geometric source and actual world/UV oracle",name)
# Independent static Lambert layered source: discard only skin/armature records.
src,v=parse_fbx.parse(str(fixtures/"generic-lambert-layered-skin.fbx"));dst=convert(src)
raw,objects=first(src,b"Objects"),first(dst,b"Objects")
remove={x.props[0] for x in raw.elems if x.id in (b"Deformer",b"Pose",b"AnimationStack",b"AnimationLayer",b"AnimationCurveNode",b"AnimationCurve") or (x.id in (b"Model",b"NodeAttribute") and x.props[2] in (b"LimbNode",b"Limb"))}
assert remove
objects.elems[:]=[y for x,y in zip(raw.elems,objects.elems,strict=True) if x.props[0] not in remove]
oldc,newc=first(src,b"Connections"),first(dst,b"Connections")
newc.elems[:]=[y for x,y in zip(oldc.elems,newc.elems,strict=True) if x.props[1] not in remove and x.props[2] not in remove]
od,defs=first(src,b"Definitions"),first(dst,b"Definitions")
removed={}
for x in raw.elems:
    if x.props[0] in remove:removed[x.id]=removed.get(x.id,0)+1
newdefs=[]
for x,y in zip(od.elems,defs.elems,strict=True):
    if x.id==b"Count":
        e=encode_bin.FBXElem(b"Count");e.add_int32(x.props[0]-len(remove));newdefs.append(e)
    elif x.id==b"ObjectType" and x.props[0] in removed:
        idx=next(i for i,e in enumerate(x.elems) if e.id==b"Count")
        n=x.elems[idx].props[0]-removed[x.props[0]]
        if n>0:
            e=encode_bin.FBXElem(b"Count");e.add_int32(n);y.elems[idx]=e;newdefs.append(y)
    else:newdefs.append(y)
defs.elems[:]=newdefs
path=out/"generic-static-lambert-layered.fbx";encode_bin.write(str(path),dst,v)
check,_=parse_fbx.parse(str(path));expected={x.props[0]:x for x in raw.elems if x.props[0] not in remove}
for x in first(check,b"Objects").elems:assert expected[x.props[0]]==x
bpy.ops.wm.read_factory_settings(use_empty=True)
bpy.ops.import_scene.fbx(filepath=str(path))
assert sum(o.type=="MESH" for o in bpy.context.scene.objects)==1
assert all(o.type!="ARMATURE" for o in bpy.context.scene.objects)
(out/"static-geometry-attachments.json").write_text(json.dumps(oracle,indent=2)+"\n")
print("PASS independent static Lambert layered source, exact retained raw objects")
