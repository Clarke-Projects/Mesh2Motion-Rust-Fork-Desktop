"""Independent Blender + raw FBX oracle; no Rust parser used as reference.

Usage: blender -b --factory-startup --threads 1 --python this.py -- make source.fbx
       blender -b --factory-startup --threads 1 --python this.py -- compare source.fbx candidate.fbx
Use --python-exit-code 1 to make a Blender script assertion a shell failure.
"""
import bpy
from collections import Counter
from hashlib import sha256
from io_scene_fbx.parse_fbx import parse
import json
from pathlib import Path
import sys


def clean():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def material(name, color):
    mat = bpy.data.materials.new(name)
    mat.diffuse_color = color
    mat.use_nodes = True
    bsdf = mat.node_tree.nodes.get('Principled BSDF')
    bsdf.inputs['Base Color'].default_value = color
    return mat, bsdf


def make(path):
    clean()
    mesh = bpy.data.meshes.new('AsymmetricPanel')
    mesh.from_pydata([(0, 0, 0), (2, 0, 0), (0, 1, 0), (2, 1, 0)], [], [(0, 1, 2), (1, 3, 2)])
    mesh.update()
    obj = bpy.data.objects.new('AsymmetricPanel', mesh)
    bpy.context.collection.objects.link(obj)
    obj.location = (3, -2, 1.5)
    obj.rotation_euler = (0.25, -0.5, 0.7)
    obj.scale = (1.3, 0.7, 1.1)
    tex_mat, bsdf = material('ColorPanel', (1, 1, 1, 1))
    plain_mat, _ = material('PlainBlue', (0.04, 0.12, 0.64, 1))
    # Four distinct asymmetric pixels allow channel/order/vertical flip detection.
    colors = [1, 0, 0, 1, 0, 1, 0, 1, 0, 0, 1, 1, 1, 0.5, 0.125, 1]
    image = bpy.data.images.new('AsymmetricPixels', width=2, height=2, alpha=True)
    image.pixels[:] = colors
    image.filepath_raw = str(Path(path).with_suffix('.png'))
    image.file_format = 'PNG'
    image.save()
    image.pack()
    tex = tex_mat.node_tree.nodes.new('ShaderNodeTexImage')
    tex.image = image
    tex.interpolation = 'Closest'
    tex_mat.node_tree.links.new(tex.outputs['Color'], bsdf.inputs['Base Color'])
    mesh.materials.append(tex_mat)
    mesh.materials.append(plain_mat)
    mesh.polygons[0].material_index = 0
    mesh.polygons[1].material_index = 1
    uv = mesh.uv_layers.new(name='PanelUV')
    # Shared control points 1 and 2 have different UVs on neighboring faces.
    uv.data.foreach_set('uv', [0.125, 0.125, 0.875, 0.125, 0.125, 0.875, 0.25, 0.25, 0.75, 0.75, 0.25, 0.75])
    bpy.context.scene.render.fps = 30
    bpy.ops.export_scene.fbx(filepath=path, path_mode='COPY', embed_textures=True,
                             add_leaf_bones=False, bake_anim=False,
                             apply_scale_options='FBX_SCALE_ALL', axis_forward='-Z', axis_up='Y')
    # The source has embedded Video bytes; prevent the oracle using a loose PNG.
    Path(image.filepath_raw).unlink(missing_ok=True)


def norm(value, digits=4):
    return tuple(round(float(x), digits) + 0.0 for x in value)


def decode(v):
    return v.decode('utf-8', 'replace') if isinstance(v, bytes) else str(v)


def raw_snapshot(path):
    root, version = parse(path)
    objects = next(e for e in root.elems if e.id == b'Objects')
    connections = next(e for e in root.elems if e.id == b'Connections')
    by_id = {e.props[0]: (decode(e.id), decode(e.props[1]).split('\x00')[0]) for e in objects.elems}
    # Preserve multiplicity: per-material/texture/video graph bindings, not IDs.
    target_types = {'Material', 'Texture', 'Video'}
    graph = []
    for c in connections.elems:
        kind, src_id, dst_id, *rest = c.props
        src = by_id.get(src_id, ('Root', 'root'))
        dst = by_id.get(dst_id, ('Root', 'root'))
        if src[0] in target_types or dst[0] in target_types:
            graph.append((decode(kind), src, dst, tuple(decode(r) for r in rest)))
    videos = []
    for e in objects.elems:
        if e.id == b'Video':
            c = next((p for p in e.elems if p.id == b'Content'), None)
            payload = bytes(c.props[0]) if c and c.props else b''
            videos.append((len(payload), sha256(payload).hexdigest()))
    types = Counter(decode(e.id) for e in objects.elems)
    return {'version': version, 'counts': {k: types[k] for k in sorted(target_types)},
            'material_graph': sorted(graph), 'embedded_payloads': sorted(videos)}


def material_snapshot(mat):
    if not mat or not mat.node_tree:
        return {'base': None, 'textures': []}
    bsdf = next((n for n in mat.node_tree.nodes if n.type == 'BSDF_PRINCIPLED'), None)
    base = bsdf.inputs['Base Color'] if bsdf else None
    textures = []
    # Follow the actual base-color link, not any unrelated image datablock.
    if base:
        for link in base.links:
            if link.from_node.type == 'TEX_IMAGE' and link.from_node.image:
                img = link.from_node.image
                textures.append({'size': tuple(img.size), 'pixels': norm(img.pixels[:], 6)})
    return {'base': norm(base.default_value, 6) if base and not base.is_linked else None,
            'textures': textures}


def blender_snapshot(path):
    clean()
    bpy.ops.import_scene.fbx(filepath=path)
    bpy.context.view_layer.update()
    faces = []
    materials = {}
    for obj in bpy.context.scene.objects:
        if obj.type != 'MESH':
            continue
        mesh = obj.data
        uv = mesh.uv_layers.active
        for poly in mesh.polygons:
            mat = obj.material_slots[poly.material_index].material if obj.material_slots else None
            name = mat.name if mat else '<missing>'
            materials[name] = material_snapshot(mat)
            corners = []
            for i in poly.loop_indices:
                vertex = mesh.vertices[mesh.loops[i].vertex_index]
                world = norm(obj.matrix_world @ vertex.co)
                corners.append((world, norm(uv.data[i].uv, 6) if uv else None))
            faces.append((tuple(sorted(corners)), name))
    return {'faces': sorted(faces), 'materials': materials}


def snapshot(path):
    return {'raw': raw_snapshot(path), 'blender': blender_snapshot(path)}


def verify(source, candidate):
    a, b = snapshot(source), snapshot(candidate)
    # Assert our fixture genuinely exercises all requested semantics.
    assert a['raw']['counts'] == {'Material': 2, 'Texture': 1, 'Video': 1}, a['raw']
    assert a['raw']['embedded_payloads'][0][0] > 0, 'source lacks embedded bytes'
    assert len(a['blender']['faces']) == 2, a['blender']
    assert set(a['blender']['materials']) == {'ColorPanel', 'PlainBlue'}, a['blender']
    tex = a['blender']['materials']['ColorPanel']['textures']
    assert len(tex) == 1 and tex[0]['size'] == (2, 2), a['blender']
    assert len(set(tuple(tex[0]['pixels'][i:i+4]) for i in range(0, 16, 4))) == 4, tex
    # Explicitly ensure there are differing UVs on shared vertices.
    uv_by_vertex = {}
    for face, _ in a['blender']['faces']:
        for pos, uv in face:
            uv_by_vertex.setdefault(pos, set()).add(uv)
    assert sum(len(v) > 1 for v in uv_by_vertex.values()) == 2, uv_by_vertex
    # Never accept a structurally valid but materially different FBX.
    checks = {
        'materials_texture_video_counts': a['raw']['counts'] == b['raw']['counts'],
        'material_texture_video_bindings': a['raw']['material_graph'] == b['raw']['material_graph'],
        'embedded_payload_sha256_and_length': a['raw']['embedded_payloads'] == b['raw']['embedded_payloads'],
        'geometry_world_positions_and_uv_seams': sorted(f for f, _ in a['blender']['faces']) == sorted(f for f, _ in b['blender']['faces']),
        'per_face_material_world_positions_and_uv': a['blender']['faces'] == b['blender']['faces'],
        'material_base_color_and_actual_linked_decoded_pixels': a['blender']['materials'] == b['blender']['materials'],
    }
    print('MATERIAL_ORACLE ' + json.dumps({'pass': all(checks.values()), 'checks': checks,
                                          'source': a, 'candidate': b}, sort_keys=True))
    assert all(checks.values()), 'Material fidelity failure: ' + ', '.join(k for k, v in checks.items() if not v)


if __name__ == '__main__':
    args = sys.argv[sys.argv.index('--') + 1:]
    if args[0] == 'make':
        make(args[1])
    elif args[0] == 'compare':
        verify(args[1], args[2])
    else:
        raise ValueError('expected make or compare')
