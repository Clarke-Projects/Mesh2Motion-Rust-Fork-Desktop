"""Independent FBX Video object identity / Definitions-count regression.

Use Blender raw parser/writer; no Rust parser, no external assets, no render.
make shared.fbx distinct.fbx; compare source.fbx candidate.fbx
A distinct object is identified by its source ID and exact link partition, not
by identical payload/name/path. Emitted IDs may differ, partition must not.
"""

from hashlib import sha256
from io_scene_fbx import encode_bin, parse_fbx
import json
from pathlib import Path
import runpy
import sys

# Reuse the independent Blender binary conversion helper, not a second codec.
helper = runpy.run_path(str(Path(__file__).with_name('independent-extended-texture-oracle.py')))
convert = helper['convert']
first = helper['first']
name = helper['name']
connection = helper['connection']
METHODS = helper['METHODS']


def increment_count(source, target, delta):
    for i, c in enumerate(source.elems):
        if c.id == b'Count':
            value = encode_bin.FBXElem(b'Count')
            value.add_int32(c.props[0]+delta)
            target.elems[i] = value
            return
    raise AssertionError('missing Definitions Count in source')


def make(source, output):
    parsed, version = parse_fbx.parse(source)
    converted = convert(parsed)
    src_obj = first(parsed,b'Objects')
    dst_obj = first(converted,b'Objects')
    videos = [o for o in src_obj.elems if o.id == b'Video']
    assert len(videos) == 1, 'source must be shared-Video fixture'
    original = videos[0]
    original_id = original.props[0]
    duplicate_id = max(e.props[0] for e in src_obj.elems)+1
    duplicate = encode_bin.FBXElem(b'Video')
    duplicate.add_int64(duplicate_id)
    for tag, value in zip(original.props_type[1:], original.props[1:], strict=True):
        getattr(duplicate, METHODS[chr(tag)])(value)
    duplicate.elems.extend(convert(e) for e in original.elems)
    dst_obj.elems.append(duplicate)
    # The clone is byte-for-byte identical apart from its object ID. Move
    # specular_texture's OO edge to the clone, keep diffuse on the original.
    tex_id = next(o.props[0] for o in src_obj.elems if o.id==b'Texture' and name(o)=='specular_texture')
    src_conn=first(parsed,b'Connections'); dst_conn=first(converted,b'Connections')
    moved = 0
    for i, c in enumerate(src_conn.elems):
        if c.props == [b'OO',original_id,tex_id]:
            dst_conn.elems[i]=connection(b'OO',duplicate_id,tex_id)
            moved += 1
    assert moved==1, moved
    src_defs=first(parsed,b'Definitions'); dst_defs=first(converted,b'Definitions')
    increment_count(src_defs,dst_defs,1)
    for s,d in zip(src_defs.elems,dst_defs.elems,strict=True):
        if s.id==b'ObjectType' and s.props[0]==b'Video':
            increment_count(s,d,1)
            break
    else:
        raise AssertionError('missing Video ObjectType definition')
    encode_bin.write(output,converted,version)


def snapshot(path):
    parsed, _ = parse_fbx.parse(path)
    objs=first(parsed,b'Objects')
    defs=first(parsed,b'Definitions')
    declared=next(first(o,b'Count').props[0] for o in defs.elems if o.id==b'ObjectType' and o.props[0]==b'Video')
    textures={o.props[0]:name(o) for o in objs.elems if o.id==b'Texture'}
    videos=[]
    links=first(parsed,b'Connections')
    for v in objs.elems:
        if v.id!=b'Video': continue
        content=next((c for c in v.elems if c.id==b'Content'),None)
        body=bytes(content.props[0]) if content and content.props else b''
        targets=[textures[c.props[2]] for c in links.elems if c.props[0]==b'OO' and c.props[1]==v.props[0] and c.props[2] in textures]
        def field(key):
            element=next((e for e in v.elems if e.id==key),None)
            return element.props[0].decode('utf-8','replace') if element else None
        videos.append({'id':v.props[0], 'name':name(v), 'filename':field(b'Filename'), 'relative':field(b'RelativeFilename'),
                       'payload_bytes':len(body),'payload_sha256':sha256(body).hexdigest(),'textures':sorted(targets)})
    return {'declared_video_count':declared,'actual_video_count':len(videos),'videos':videos}


def compare(source,candidate):
    a,b=snapshot(source),snapshot(candidate)
    assert a['declared_video_count']==a['actual_video_count'],a
    # The source clone is identical including absolute/relative file references.
    # Candidate may sanitize an absolute path into its relative embedded name;
    # report both, but do not conflate safe relocation with identity collapse.
    # IDs may regenerate legally: independent object identity partition cannot.
    def fingerprint(r):
        return sorted((v['name'],v['relative'],v['payload_bytes'],v['payload_sha256'],tuple(v['textures'])) for v in r['videos'])
    if a['actual_video_count']==2:
        a0,a1=a['videos']; assert a0['id']!=a1['id']
        assert all(a0[k]==a1[k] for k in ('name','filename','relative','payload_bytes','payload_sha256'))
        assert sorted([a0['textures'],a1['textures']])==[['base_color_texture'],['specular_texture']]
    checks={'exact_video_identity_partition':fingerprint(a)==fingerprint(b),
            'definitions_video_count_equals_actual_objects':b['declared_video_count']==b['actual_video_count']}
    print('VIDEO_IDENTITY_ORACLE '+json.dumps({'pass':all(checks.values()),'checks':checks,'source':a,'candidate':b},sort_keys=True))
    assert all(checks.values()),'Video identity/count failure: '+', '.join(k for k,v in checks.items() if not v)


if __name__=='__main__':
    mode,source,target=sys.argv[sys.argv.index('--')+1:]
    if mode=='make': make(source,target)
    elif mode=='compare': compare(source,target)
    else: raise ValueError(mode)
