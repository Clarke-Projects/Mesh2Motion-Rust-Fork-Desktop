import bpy,sys,json
from pathlib import Path
src=Path(sys.argv[sys.argv.index('--')+1])
for filename in ['fixture-transformed.fbx','fixture-instanced.fbx']:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=str(src/filename))
    result={}
    for obj in bpy.data.objects:
        if obj.type!='MESH': continue
        mesh=obj.data
        uv=mesh.uv_layers[0]
        normal_xform=obj.matrix_world.to_3x3().inverted().transposed()
        corners=[]
        for poly in mesh.polygons:
            for loop_index in poly.loop_indices:
                p=obj.matrix_world@mesh.vertices[mesh.loops[loop_index].vertex_index].co
                n=(normal_xform@mesh.corner_normals[loop_index].vector).normalized()
                u=uv.data[loop_index].uv
                corners.append([round(x,6) for x in (*p,*n,*u)])
        result[obj.name]={'corners': sorted(corners),'polygons':[len(p.loop_indices) for p in mesh.polygons],'uv_name':uv.name,'materials':len(mesh.materials)}
    print('STATIC_ORACLE '+json.dumps({'fixture':filename,'objects':result},sort_keys=True))
