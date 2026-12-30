"""Independent extended FBX texture oracle (Blender 5.3.1).

make <base.fbx> <output-dir>; compare <source.fbx> <candidate.fbx>
Use --python-exit-code 1 to turn a failed assertion into shell failure.
The base is the synthetic independent-material fixture, never owner data.
"""
import bpy
from bpy_extras.node_shader_utils import PrincipledBSDFWrapper
from collections import Counter
from hashlib import sha256
from io_scene_fbx import encode_bin, parse_fbx
import json
from math import cos, sin, floor
from pathlib import Path
import sys

METHODS = dict(zip("BCZYILFDRSilfdbc", (
    "add_bool", "add_char", "add_int8", "add_int16", "add_int32", "add_int64",
    "add_float32", "add_float64", "add_bytes", "add_string", "add_int32_array",
    "add_int64_array", "add_float32_array", "add_float64_array", "add_bool_array",
    "add_byte_array",
), strict=True))


def convert(src):
    elem = encode_bin.FBXElem(src.id)
    for tag, value in zip(src.props_type, src.props, strict=True):
        getattr(elem, METHODS[chr(tag)])(value)
    elem.elems.extend(convert(child) for child in src.elems)
    return elem


def first(root, name):
    return next(e for e in root.elems if e.id == name)


def name(obj):
    return obj.props[1].decode('utf-8', 'replace').split('\x00')[0]


def patch_named_uv(parsed, uv_by_texture):
    """Blender exporter explicitly omits named UVSet; insert exact authored names."""
    root = convert(parsed)
    src_obj = first(parsed, b'Objects')
    dst_obj = first(root, b'Objects')
    for tx, dst in zip(src_obj.elems, dst_obj.elems, strict=True):
        if tx.id != b'Texture':
            continue
        actual = uv_by_texture[name(tx)]
        src_props = first(tx, b'Properties70')
        dst_props = first(dst, b'Properties70')
        dst_props.elems[:] = [d for s, d in zip(src_props.elems, dst_props.elems, strict=True)
                              if not (s.id == b'P' and s.props[0] == b'UVSet')]
        prop = encode_bin.FBXElem(b'P')
        for field in (b'UVSet', b'KString', b'', b'', actual.encode()):
            prop.add_string(field)
        dst_props.elems.append(prop)
    # Blender may duplicate the same packed image for a differently tagged
    # color-space slot. Explicitly consolidate that *byte-identical* Video
    # into the intended shared-image fixture; never merge different payloads.
    raw_videos = [o for o in src_obj.elems if o.id == b'Video']
    if len(raw_videos) > 1:
        # Blender embeds one payload for duplicate Video file references.
        # Only consolidate equal declared filenames with one identical content.
        contents = [bytes(c.props[0]) for v in raw_videos for c in v.elems if c.id==b'Content' and c.props]
        files = [(first(v,b'Filename').props[0],first(v,b'RelativeFilename').props[0]) for v in raw_videos]
        assert len(set(files))==1 and contents and all(c==contents[0] and c for c in contents), 'cannot share distinct Video files/content'
        links = first(parsed,b'Connections')
        base_id = next(o.props[0] for o in src_obj.elems if o.id == b'Texture' and name(o)=='base_color_texture')
        shared_id = next(c.props[1] for c in links.elems if c.props[0]==b'OO' and c.props[2]==base_id and c.props[1] in {v.props[0] for v in raw_videos})
        shared = next(v for v in raw_videos if v.props[0]==shared_id)
        assert bytes(first(shared,b'Content').props[0])==contents[0], 'base Video must contain embedded payload'
        removed = {v.props[0] for v in raw_videos if v.props[0]!=shared_id}
        dst_links = first(root,b'Connections')
        dst_links.elems[:] = [connection(b'OO',shared_id,c.props[2]) if c.props[0]==b'OO' and c.props[1] in removed else d for c,d in zip(links.elems,dst_links.elems,strict=True)]
        keep=[]
        for original,d in zip(src_obj.elems,dst_obj.elems,strict=True):
            if original.props[0] in removed: continue
            if original.id==b'Texture':
                for i,element in enumerate(d.elems):
                    if element.id==b'Media':
                        media=encode_bin.FBXElem(b'Media'); media.add_string(shared.props[1]); d.elems[i]=media
            keep.append(d)
        dst_obj.elems[:] = keep
        src_defs=first(parsed,b'Definitions'); dst_defs=first(root,b'Definitions')
        for src,dst in zip(src_defs.elems,dst_defs.elems,strict=True):
            if src.id==b'Count':
                cnt=encode_bin.FBXElem(b'Count');cnt.add_int32(src.props[0]-len(removed));dst_defs.elems[dst_defs.elems.index(dst)]=cnt
            elif src.id==b'ObjectType' and src.props[0]==b'Video':
                for k,sub in enumerate(dst.elems):
                    if sub.id==b'Count':
                        cnt=encode_bin.FBXElem(b'Count');cnt.add_int32(1);dst.elems[k]=cnt
    return root


def authored(base, output, detail):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=base)
    obj = next(o for o in bpy.data.objects if o.type == 'MESH')
    mesh = obj.data
    if detail:
        uv = mesh.uv_layers.new(name='DetailUV')
        uv.data.foreach_set('uv', [0.2, 0.3, 0.6, 0.2, 0.4, 0.8, 0.9, 0.1, 0.2, 0.9, 0.7, 0.6])
    color = PrincipledBSDFWrapper(bpy.data.materials['ColorPanel'], is_readonly=False)
    plain = PrincipledBSDFWrapper(bpy.data.materials['PlainBlue'], is_readonly=False)
    # Blender imports opaque packed alpha as a secondary texture link; this
    # fixture explicitly tests only two distinct file texture bindings.
    color_bsdf=bpy.data.materials['ColorPanel'].node_tree.nodes.get('Principled BSDF')
    for link in list(color_bsdf.inputs['Alpha'].links):
        bpy.data.materials['ColorPanel'].node_tree.links.remove(link)
    tex = color.base_color_texture
    img = tex.image
    assert img and img.packed_file, 'base source must have embedded image'
    tex.translation = (0.125, -0.25, 0.0)
    tex.scale = (2.0, 0.5, 1.0)
    tex.rotation = (0.0, 0.0, 0.25)
    tex.extension = 'EXTEND'
    other = plain.specular_texture
    other.image = img
    other.translation = (-0.25, 0.125, 0.0)
    other.scale = (0.5, 2.0, 1.0)
    other.rotation = (0.0, 0.0, -0.125)
    other.extension = 'REPEAT'
    scratch = output.with_suffix('.authored.fbx')
    bpy.ops.export_scene.fbx(filepath=str(scratch), path_mode='COPY', embed_textures=True,
                             add_leaf_bones=False, bake_anim=False,
                             apply_scale_options='FBX_SCALE_ALL', axis_forward='-Z', axis_up='Y')
    parsed, version = parse_fbx.parse(str(scratch))
    out = patch_named_uv(parsed, {'base_color_texture': 'DetailUV' if detail else 'PanelUV', 'specular_texture': 'PanelUV'})
    encode_bin.write(str(output), out, version)
    scratch.unlink()


def connection(kind, src, dst, prop=None):
    c = encode_bin.FBXElem(b'C')
    c.add_string(kind); c.add_int64(src); c.add_int64(dst)
    if prop is not None:
        c.add_string(prop)
    return c


def layered(source, output):
    """Extend valid Blender-authored file texture graph with an explicit layer.

    Blender 5.3 does not author/export LayeredTexture. This raw FBX extension is
    an unsupported-feature test, not a Blender layered-shader rendering oracle.
    Two file textures share one embedded Video and have distinct transforms.
    """
    parsed, version = parse_fbx.parse(str(source))
    out = convert(parsed)
    objects = first(parsed, b'Objects')
    textures = {name(o): o.props[0] for o in objects.elems if o.id == b'Texture'}
    material = next(o.props[0] for o in objects.elems if o.id == b'Material' and name(o) == 'ColorPanel')
    layer_id = max(o.props[0] for o in objects.elems) + 1
    layer = encode_bin.FBXElem(b'LayeredTexture')
    layer.add_int64(layer_id); layer.add_string(b'ColorLayer\x00\x01LayeredTexture'); layer.add_string(b'')
    modes = encode_bin.FBXElem(b'BlendModes'); modes.add_int32_array([0, 4])
    alphas = encode_bin.FBXElem(b'Alphas'); alphas.add_float64_array([1.0, 0.35])
    layer.elems.extend([modes, alphas]); first(out, b'Objects').elems.append(layer)
    old = first(parsed, b'Connections'); new = first(out, b'Connections')
    new.elems[:] = [d for s,d in zip(old.elems,new.elems,strict=True) if not (
        s.props[0] == b'OP' and s.props[1] == textures['base_color_texture'] and s.props[2] == material)]
    # Layer index order is significant; preserve two children and blend/alpha.
    new.elems.extend([connection(b'OO', textures['base_color_texture'], layer_id),
                      connection(b'OO', textures['specular_texture'], layer_id),
                      connection(b'OP', layer_id, material, b'DiffuseColor')])
    # Update informational Definitions count/type to keep raw fixture coherent.
    src_defs = first(parsed,b'Definitions'); dst_defs = first(out,b'Definitions')
    for s,d in zip(src_defs.elems,dst_defs.elems,strict=True):
        if s.id == b'Count':
            fresh = encode_bin.FBXElem(b'Count'); fresh.add_int32(s.props[0]+1)
            dst_defs.elems[dst_defs.elems.index(d)] = fresh
            break
    typ = encode_bin.FBXElem(b'ObjectType'); typ.add_string(b'LayeredTexture')
    cnt = encode_bin.FBXElem(b'Count'); cnt.add_int32(1); typ.elems.append(cnt); dst_defs.elems.append(typ)
    encode_bin.write(str(output), out, version)


def make(base, directory):
    directory.mkdir(parents=True, exist_ok=True)
    shared = directory/'fixture-extended-texture-transform-shared.fbx'
    detail = directory/'fixture-extended-texture-multi-uv.fbx'
    authored(base, shared, False)
    authored(base, detail, True)
    layered(shared, directory/'fixture-extended-texture-layered.fbx')


def rd(value, digits=6):
    return tuple(round(float(x), digits)+0.0 for x in value)


def raw_snapshot(path):
    root, _ = parse_fbx.parse(path)
    objects = first(root, b'Objects')
    conns = first(root, b'Connections')
    by_id = {e.props[0]: (e.id.decode(), name(e)) for e in objects.elems}
    target = {'Texture','Video','Material','LayeredTexture'}
    counts = Counter(e.id.decode() for e in objects.elems)
    graph = []
    for c in conns.elems:
        k, src, dst, *rest = c.props
        source = by_id.get(src, ('Root','root')); dest = by_id.get(dst, ('Root','root'))
        if source[0] in target or dest[0] in target:
            graph.append((k.decode(), source, dest, tuple(v.decode() for v in rest)))
    textures = {}
    defaults = {'UVSet':'', 'Translation':(0.,0.,0.), 'Rotation':(0.,0.,0.), 'Scaling':(1.,1.,1.), 'WrapModeU':0, 'WrapModeV':0}
    layers = {}
    videos = []
    uv_layers = {}
    for o in objects.elems:
        if o.id == b'Texture':
            props = defaults.copy()
            for p in first(o,b'Properties70').elems:
                key = p.props[0].decode()
                if key not in props:
                    continue
                if key == 'UVSet': props[key] = p.props[-1].decode()
                elif key.startswith('WrapMode'): props[key] = int(p.props[-1])
                else: props[key] = rd(p.props[-3:])
            textures[name(o)] = props
        elif o.id == b'Video':
            body = next((c for c in o.elems if c.id == b'Content'), None)
            data = bytes(body.props[0]) if body and body.props else b''
            videos.append((name(o),len(data),sha256(data).hexdigest()))
        elif o.id == b'Geometry':
            uv_layers[name(o)] = [(c.props[0],first(c,b'Name').props[0].decode()) for c in o.elems if c.id == b'LayerElementUV']
        elif o.id == b'LayeredTexture':
            children = [by_id[c.props[1]] for c in conns.elems if c.props[0] == b'OO' and c.props[2] == o.props[0] and c.props[1] in by_id]
            layers[name(o)] = {'children':children, 'modes':list(first(o,b'BlendModes').props[0]), 'alphas':rd(first(o,b'Alphas').props[0])}
    return {'counts':{k:counts[k] for k in sorted(target)},'graph':sorted(graph), 'textures':textures,'videos':sorted(videos),'uv_layers':uv_layers,'layers':layers}


def blender_snapshot(path):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    bpy.ops.import_scene.fbx(filepath=path)
    bpy.context.view_layer.update()
    faces = []
    materials = {}
    for obj in bpy.context.scene.objects:
        if obj.type != 'MESH': continue
        mesh = obj.data
        for poly in mesh.polygons:
            mat = obj.material_slots[poly.material_index].material if obj.material_slots else None
            label = mat.name if mat else '<missing>'
            corners = []
            for i in poly.loop_indices:
                position = rd(obj.matrix_world @ mesh.vertices[mesh.loops[i].vertex_index].co, 4)
                corners.append((position, tuple((uv.name,rd(uv.data[i].uv)) for uv in mesh.uv_layers)))
            faces.append((tuple(sorted(corners)),label))
            if mat and mat.name not in materials:
                wrap = PrincipledBSDFWrapper(mat, is_readonly=True)
                record = {}
                for slot in ('base_color_texture','specular_texture'):
                    tex = getattr(wrap,slot)
                    if tex.image:
                        record[slot] = {'translation':rd(tex.translation), 'scale':rd(tex.scale), 'rotation':rd(tex.rotation), 'extension':tex.extension, 'size':tuple(tex.image.size), 'pixels':rd(tex.image.pixels[:])}
                materials[label] = record
    return {'faces':sorted(faces),'materials':materials}


def sample_snapshot(raw, decoded):
    """Independent point samples, not a Blender shader render of named UVSet.

    Blender imports the UV layers and actual image pixels/mapping nodes, but its
    FBX importer doesn't select named UVSet; resolve the explicit raw binding
    ourselves, use Blender's mapping scale/rotation and sample nearest texel.
    Compare deterministic samples for exact raw+decoded semantic preservation.
    """
    result = []
    for face, mat in decoded['faces']:
        for role, tex in decoded['materials'].get(mat,{}).items():
            params = raw['textures'].get(role)
            if params is None or not params['UVSet']: continue
            w,h = tex['size']
            if not w or not h: continue
            for position,uvs in face:
                uv = dict(uvs).get(params['UVSet'])
                if uv is None: continue
                x=uv[0]*tex['scale'][0]; y=uv[1]*tex['scale'][1]
                r=tex['rotation'][2]
                u=x*cos(r)-y*sin(r)+tex['translation'][0]
                v=x*sin(r)+y*cos(r)+tex['translation'][1]
                u=(u-floor(u)) if params['WrapModeU']==0 else min(1.,max(0.,u))
                v=(v-floor(v)) if params['WrapModeV']==0 else min(1.,max(0.,v))
                i=4*(min(h-1,int(v*h))*w+min(w-1,int(u*w)))
                result.append((mat,role,position,rd([u,v]),tex['pixels'][i:i+4]))
    return sorted(result)


def compare(source, candidate):
    a,b=raw_snapshot(source),raw_snapshot(candidate)
    la,lb=blender_snapshot(source),blender_snapshot(candidate)
    # Ensure authored source genuinely exercises the target feature.
    assert a['counts']['Texture']==2 and a['counts']['Video']==1 and len(a['videos'])==1 and a['videos'][0][1]>0,a
    assert a['textures']['base_color_texture']['Translation'] != (0.,0.,0.) and a['textures']['base_color_texture']['Scaling']!=(1.,1.,1.),a
    assert a['textures']['base_color_texture']['Rotation']!=(0.,0.,0.),a
    assert a['textures']['specular_texture']['UVSet']=='PanelUV',a
    expected_uv=a['textures']['base_color_texture']['UVSet']
    if expected_uv=='DetailUV':
        assert any([n for _,n in uv]==['PanelUV','DetailUV'] for uv in a['uv_layers'].values()),a
        assert all(dict(uvs)['PanelUV']!=dict(uvs)['DetailUV'] for face,_ in la['faces'] for _,uvs in face),la
    if a['layers']:
        assert a['layers']['ColorLayer']['modes']==[0,4] and a['layers']['ColorLayer']['alphas']==(1.0,0.35),a
    sa,sb=sample_snapshot(a,la),sample_snapshot(b,lb)
    checks={
        'counts_and_material_texture_video_layered_graph':a['counts']==b['counts'] and a['graph']==b['graph'],
        'texture_mapping_and_named_UV':a['textures']==b['textures'],
        'embedded_video_payload_sha':a['videos']==b['videos'],
        'raw_uv_layer_order_and_names':a['uv_layers']==b['uv_layers'],
        'blender_world_faces_per_material_all_corner_UVs':la['faces']==lb['faces'],
        'blender_actual_linked_pixel_and_mapping_state':la['materials']==lb['materials'],
        'analytic_named_uv_transformed_nearest_samples':sa==sb,
        'layer_child_order_blend_modes_and_alpha':a['layers']==b['layers'],
    }
    if not a['layers']:
        assert len(sa)==6, sa
        assert len({tuple(s[-1]) for s in sa})>1,sa
    print('EXTENDED_TEXTURE_ORACLE '+json.dumps({'pass':all(checks.values()),'checks':checks,'raw_source':a,'raw_candidate':b,'blender_source':la,'blender_candidate':lb,'sample_source':sa,'sample_candidate':sb},sort_keys=True))
    assert all(checks.values()), 'fidelity failed: '+', '.join(k for k,v in checks.items() if not v)


if __name__=='__main__':
    mode,source,target=sys.argv[sys.argv.index('--')+1:]
    if mode=='make': make(source,Path(target))
    elif mode=='compare': compare(source,target)
    else: raise ValueError(mode)
