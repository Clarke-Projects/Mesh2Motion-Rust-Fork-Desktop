"""Independent Blender authored morph geometry, static and ordinary skin."""
import sys,json
from pathlib import Path
import bpy
from io_scene_fbx import parse_fbx
out=Path(sys.argv[sys.argv.index('--')+1]);out.mkdir(parents=True,exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
mesh=bpy.data.meshes.new('MorphSourceMesh');mesh.from_pydata([(0,0,0),(1,0,0),(1,1,0),(0,1,0)],[],[(0,1,2),(0,2,3)]);mesh.update()
obj=bpy.data.objects.new('MorphSourceMesh',mesh);bpy.context.collection.objects.link(obj)
bpy.context.view_layer.objects.active=obj;obj.select_set(True)
base=obj.shape_key_add(name='Basis',from_mix=False);a=obj.shape_key_add(name='BendCorner',from_mix=False);b=obj.shape_key_add(name='WidenEdge',from_mix=False)
a.data[2].co.z+=.25;a.data[3].co.z+=.125
b.data[1].co.x+=.125;b.data[2].co.x+=.125
# Independent authored key data and actual evaluated positions: absolute key
# offsets are converted into FBX relative and sparse form by Blender exporter.
base_rows=[list(v.co) for v in base.data]
shapes=[{'name':k.name,'local_deltas':[[float(v.co[i]-base.data[j].co[i]) for i in range(3)] for j,v in enumerate(k.data)]} for k in (a,b)]
uv=mesh.uv_layers.new(name='SurfaceUV')
for l,xy in zip(uv.data,[(0,0),(1,0),(1,1),(0,0),(1,1),(0,1)]):l.uv=xy
material=bpy.data.materials.new('MorphMaterial');material.diffuse_color=(.4,.5,.6,1);mesh.materials.append(material)
def export(name):
 path=out/name;bpy.ops.export_scene.fbx(filepath=str(path),add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y')
 d,_=parse_fbx.parse(str(path));objects=next(e for e in d.elems if e.id==b'Objects').elems
 shapes=[e for e in objects if e.id==b'Geometry' and e.props[2]==b'Shape'];assert len(shapes)==2
 assert len([e for e in objects if e.id==b'Deformer' and e.props[2]==b'BlendShapeChannel'])==2
 print('PASS Blender authored blend shapes',path.name)
a.value=0.;b.value=0.;bpy.context.view_layer.update()
export('static-morph-zero.fbx')
a.value=.25;b.value=.75;bpy.context.view_layer.update();ev=obj.evaluated_get(bpy.context.evaluated_depsgraph_get());evaluated=[list(v.co) for v in ev.data.vertices]
export('static-morph-nonzero.fbx');a.value=0.;b.value=0.
arm=bpy.data.armatures.new('MorphRig');r=bpy.data.objects.new('MorphRig',arm);bpy.context.collection.objects.link(r);obj.select_set(False);r.select_set(True);bpy.context.view_layer.objects.active=r
bpy.ops.object.mode_set(mode='EDIT');root=arm.edit_bones.new('Root');root.head=(0,0,0);root.tail=(0,1,0);child=arm.edit_bones.new('Child');child.head=(0,1,0);child.tail=(0,2,0);child.parent=root;child.use_connect=True;bpy.ops.object.mode_set(mode='OBJECT')
obj.vertex_groups.new(name='Root').add([0,1],1,'REPLACE');obj.vertex_groups.new(name='Child').add([3],1,'REPLACE');obj.vertex_groups['Root'].add([2],.5,'REPLACE');obj.vertex_groups['Child'].add([2],.5,'REPLACE');modifier=obj.modifiers.new('Skin','ARMATURE');modifier.object=r
export('skinned-morph-zero.fbx');a.value=.25;b.value=.75;export('skinned-morph-nonzero.fbx')
(out/'morph-source-oracle.json').write_text(json.dumps({'base':base_rows,'shapes':shapes,'weights':[.25,.75],'evaluated':evaluated},indent=2)+'\n')
