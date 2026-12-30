import sys
from pathlib import Path
import bpy
out=Path(sys.argv[sys.argv.index("--")+1]);out.mkdir(parents=True,exist_ok=True)
bpy.ops.wm.read_factory_settings(use_empty=True)
mesh=bpy.data.meshes.new("SixDistinctCorners")
mesh.from_pydata([(0,0,0),(1,0,0),(1,1,0),(0,1,0)],[],[(0,1,2),(0,2,3)])
mesh.update()
obj=bpy.data.objects.new("SixDistinctCorners",mesh);bpy.context.collection.objects.link(obj)
uv=mesh.uv_layers.new(name="SurfaceUV")
for loop,xy in zip(uv.data,[(0,0),(1,0),(1,1),(0,0),(1,1),(0,1)]):loop.uv=xy
col=mesh.color_attributes.new(name="AuthoredCornerColors",type="FLOAT_COLOR",domain="CORNER")
for row,rgba in zip(col.data,[(1,0,0,1),(0,1,0,1),(0,0,1,1),(.1,.2,.3,1),(.4,.5,.6,1),(.7,.8,.9,1)]):row.color_srgb=rgba
for name in ["White A","White B"]:
    mat=bpy.data.materials.new(name);mat.diffuse_color=(1,1,1,1);mesh.materials.append(mat)
mesh.polygons[0].material_index=0;mesh.polygons[1].material_index=1
opts=dict(add_leaf_bones=False,bake_anim=False,apply_scale_options="FBX_SCALE_ALL",axis_forward="-Z",axis_up="Y",colors_type="SRGB")
bpy.ops.export_scene.fbx(filepath=str(out/"static-colors.fbx"),**opts)
col.data[2].color_srgb=(0,0,1,.5)
bpy.ops.export_scene.fbx(filepath=str(out/"static-colors-alpha.fbx"),**opts)
print("Independent Blender opaque and alpha source exported")
