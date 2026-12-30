"""Generate new, non-allowlisted static FBX fixtures and independent Blender
world point/normal/UV receipts. Each shape authored here, then read back by
Blender from exact exported FBX bytes. No Rust output is used by this oracle.
"""
import bpy
import sys
import json
import hashlib
from pathlib import Path
out=Path(sys.argv[sys.argv.index("--")+1])
out.mkdir(parents=True,exist_ok=True)
profiles=[("metre-y",1.0,"-Z","Y",30),("centimetre-y",0.01,"-Z","Y",25),("decimetre-z",0.1,"Y","Z",24)]
receipts={}
for label,unit,forward,up,fps in profiles:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bscene=bpy.context.scene
    bscene.unit_settings.system="METRIC"
    bscene.unit_settings.scale_length=unit
    bscene.render.fps=fps
    mesh=bpy.data.meshes.new("IndependentWedge")
    mesh.from_pydata([(0.,0.,0.),(.85,.12,.02),(.12,1.1,.1),(.1,.2,1.25)],[],[(0,2,1),(0,1,3),(1,2,3),(2,0,3)])
    mesh.update()
    uv=mesh.uv_layers.new(name="AuthoredSeams")
    for poly in mesh.polygons:
        poly.use_smooth=False
        for i,li in enumerate(poly.loop_indices):
            uv.data[li].uv=((poly.index+1)*0.103+i*0.117,(poly.index+1)*0.081+i*0.163)
    a=bpy.data.objects.new("WedgeParent",mesh);bscene.collection.objects.link(a)
    a.location=(1.12,-.77,.33);a.rotation_euler=(.29,-.47,.36);a.scale=(1.23,.78,1.11)
    b=a.copy();b.name="WedgeInstance";bscene.collection.objects.link(b)
    b.parent=a;b.location=(-.37,1.04,.61);b.rotation_euler=(-.23,.19,-.32);b.scale=(.77,.91,1.13)
    # Nested mesh instance and genuinely shared geometry (not a synthetic
    # empty parent). No material, skin, animation or external image.
    bpy.context.view_layer.update()
    path=out/(label+".fbx")
    bpy.ops.export_scene.fbx(filepath=str(path),use_selection=False,apply_scale_options="FBX_SCALE_ALL",
                             axis_forward=forward,axis_up=up,bake_anim=False,add_leaf_bones=False)
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=str(path))
    bpy.context.view_layer.update()
    meshes=[]
    for obj in bpy.data.objects:
        if obj.type!="MESH":continue
        m=obj.data;uv=m.uv_layers[0]
        normal_xform=obj.matrix_world.to_3x3().inverted().transposed()
        corners=[]
        for p in m.polygons:
            for li in p.loop_indices:
                pos=obj.matrix_world@m.vertices[m.loops[li].vertex_index].co
                n=(normal_xform@m.corner_normals[li].vector).normalized()
                value=uv.data[li].uv
                corners.append([float(x) for x in (*pos,*n,*value)])
        meshes.append({"name":obj.name,"parent":obj.parent.name if obj.parent else None,
                       "uv":uv.name,"material_count":len(m.materials),"corners":sorted(corners)})
    receipts[label]={"sha256":hashlib.sha256(path.read_bytes()).hexdigest(),"author_unit":unit,"forward":forward,"up":up,"fps":fps,"meshes":sorted(meshes,key=lambda m:m["name"])}
(out/"blender-receipts.json").write_text(json.dumps(receipts,indent=2,sort_keys=True))
print("Independent Blender FBX oracle generated",[(k,v["sha256"]) for k,v in receipts.items()])
