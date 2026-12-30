import bpy, sys, json, math
args=sys.argv[sys.argv.index('--')+1:]
mode,path=args[:2]
bpy.ops.wm.read_factory_settings(use_empty=True)
if mode=='make':
    arm=bpy.data.armatures.new('TwoBoneRig'); obj=bpy.data.objects.new('TwoBoneRig',arm); bpy.context.collection.objects.link(obj); bpy.context.view_layer.objects.active=obj; obj.select_set(True); obj.location=(3,2,1)
    bpy.ops.object.mode_set(mode='EDIT'); root=arm.edit_bones.new('Root'); root.head=(0,0,0); root.tail=(0,1,0); child=arm.edit_bones.new('Child'); child.head=(0,1,0); child.tail=(0,2,0); child.parent=root; child.use_connect=True; bpy.ops.object.mode_set(mode='OBJECT')
    mesh=bpy.data.meshes.new('ThreePointMesh'); mesh.from_pydata([(0,0,0),(0,1,0),(1,1,0)],[],[(0,1,2)]); mesh.update(); m=bpy.data.objects.new('ThreePointMesh',mesh); bpy.context.collection.objects.link(m); m.location=(3,3,1)
    m.vertex_groups.new(name='Root').add([0],1,'REPLACE')
    m.vertex_groups.new(name='Child').add([1],1,'REPLACE'); m.vertex_groups['Root'].add([2],0.5,'REPLACE'); m.vertex_groups['Child'].add([2],0.5,'REPLACE')
    mod=m.modifiers.new('Skin','ARMATURE'); mod.object=obj
    bpy.context.scene.render.fps=30
    bpy.ops.export_scene.fbx(filepath=path,add_leaf_bones=False,bake_anim=False,apply_scale_options='FBX_SCALE_ALL',axis_forward='-Z',axis_up='Y')
    # inspect authored geometry via same world-space evaluation.
else:
    bpy.ops.import_scene.fbx(filepath=path)
    obj=next(o for o in bpy.data.objects if o.type=='ARMATURE'); m=next(o for o in bpy.data.objects if o.type=='MESH')

def sample():
    bpy.context.view_layer.update(); ev=m.evaluated_get(bpy.context.evaluated_depsgraph_get()); return sorted(set(tuple(round(x,4) for x in ev.matrix_world@v.co) for v in ev.data.vertices))
rest=sample()
child=next(b for b in obj.pose.bones if b.name=='Child'); child.rotation_mode='XYZ'; child.rotation_euler=(0,0,math.pi/2)
posed=sample()
print('ANALYTIC_ORACLE '+json.dumps({'path':path,'rest':rest,'posed':posed,'mesh_world':[list(r) for r in m.matrix_world],'arm_world':[list(r) for r in obj.matrix_world],'root_rest':list(obj.data.bones['Root'].head_local),'child_rest':list(obj.data.bones['Child'].head_local)}))
