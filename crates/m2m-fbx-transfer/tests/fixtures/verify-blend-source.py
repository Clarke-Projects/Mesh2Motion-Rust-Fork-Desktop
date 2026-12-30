"""Independent actual Blender readback of authored FBX shape geometry and defaults."""
import json,sys
from pathlib import Path
import bpy
from io_scene_fbx import parse_fbx
folder=Path(sys.argv[sys.argv.index('--')+1]);oracle=json.loads((folder/'morph-source-oracle.json').read_text())
def distance(a,b):return max(abs(x-y) for x,y in zip(a,b))
def first(o,name):return next(e for e in o.elems if e.id==name)
for name in ('static-morph-zero.fbx','static-morph-nonzero.fbx','skinned-morph-zero.fbx','skinned-morph-nonzero.fbx'):
    path=folder/name;tree,_=parse_fbx.parse(str(path));objects=first(tree,b'Objects').elems
    raw_shapes=[o for o in objects if o.id==b'Geometry' and o.props[2]==b'Shape'];assert len(raw_shapes)==2
    for shape in raw_shapes:
        idxs=list(first(shape,b'Indexes').props[0]);positions=list(first(shape,b'Vertices').props[0]);assert len(positions)==3*len(idxs)
        n=next((x for x in shape.elems if x.id==b'Normals'),None)
        print(name,shape.props[1],idxs,positions,'normal offsets',None if n is None else list(n.props[0]))
    bpy.ops.wm.read_factory_settings(use_empty=True);bpy.ops.import_scene.fbx(filepath=str(path));bpy.context.view_layer.update()
    m,=[o for o in bpy.context.scene.objects if o.type=='MESH'];keys=m.data.shape_keys.key_blocks;assert len(keys)==3
    for k in keys[1:]:
        expected=next(v for v in oracle['shapes'] if v['name']==k.name)
        for i,v in enumerate(k.data):
            base=m.matrix_world@keys[0].data[i].co
            cp=min(range(len(oracle['base'])),key=lambda j:distance(base,oracle['base'][j]))
            assert distance(base,oracle['base'][cp])<2e-5,(name,base,oracle['base'])
            delta=m.matrix_world.to_3x3()@(v.co-keys[0].data[i].co)
            assert distance(delta,expected['local_deltas'][cp])<2e-5,(name,k.name,delta,expected['local_deltas'][cp])
    weights=[0.,0.] if 'zero.fbx' in name and 'nonzero' not in name else oracle['weights']
    expected_weights=dict(zip([v['name'] for v in oracle['shapes']],weights))
    assert all(abs(k.value-expected_weights[k.name])<2e-5 for k in keys[1:]),(name,[(k.name,k.value) for k in keys[1:]])
    evaluated=m.evaluated_get(bpy.context.evaluated_depsgraph_get());points=[evaluated.matrix_world@v.co for v in evaluated.data.vertices];expected=oracle['base'] if weights==[0.,0.] else oracle['evaluated']
    for p in points:assert min(distance(p,v) for v in expected)<2e-5,(name,p,expected)
    print('PASS actual Blender morph source',name,[(k.name,k.value) for k in keys[1:]],flush=True)
