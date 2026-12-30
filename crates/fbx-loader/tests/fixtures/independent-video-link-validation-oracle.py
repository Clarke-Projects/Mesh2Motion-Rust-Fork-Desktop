"""Independent FBX Video link validation and same-ID metadata alias fixture.

Blender background modes:
  make shared.fbx distinct.fbx OUTPUT_DIRECTORY
  compare-alias alias-source.fbx alias-candidate.fbx
Raw parser/writer only; source is the synthetic extended texture fixture.
Do not use malformed link fixtures as an assertion of Blender render fidelity.
"""

from io_scene_fbx import encode_bin, parse_fbx
import json
from pathlib import Path
import runpy
import sys

ROOT = Path(__file__).parent
helper = runpy.run_path(str(ROOT / 'independent-extended-texture-oracle.py'))
identity = runpy.run_path(str(ROOT / 'independent-video-identity-oracle.py'))
convert, first, name, connection = (helper[key] for key in ('convert','first','name','connection'))
snapshot = identity['snapshot']


def texture_id(parsed, texture):
    return next(e.props[0] for e in first(parsed,b'Objects').elems if e.id==b'Texture' and name(e)==texture)


def video_ids(parsed):
    return [e.props[0] for e in first(parsed,b'Objects').elems if e.id==b'Video']


def make_alias(source, output):
    parsed, version = parse_fbx.parse(source)
    converted = convert(parsed)
    objects = first(parsed,b'Objects')
    target = texture_id(parsed,'base_color_texture')
    assert len(video_ids(parsed)) == 1
    for original, dest in zip(objects.elems,first(converted,b'Objects').elems,strict=True):
        if original.props[0] != target:
            continue
        for i, element in enumerate(original.elems):
            if element.id in (b'FileName',b'RelativeFilename'):
                replacement = encode_bin.FBXElem(element.id)
                replacement.add_string(b'aliases/first-texture.png')
                dest.elems[i] = replacement
        break
    else:
        raise AssertionError('missing base texture')
    # Both textures still refer to the SAME ORIGINAL Video object carrying
    # its own unchanged file metadata and embedded bytes. Only one texture's
    # own declared file alias changed. No alias file exists or is accessed.
    encode_bin.write(output,converted,version)


def make_missing(source, output, nonvideo=False):
    parsed, version = parse_fbx.parse(source)
    converted = convert(parsed)
    target = texture_id(parsed,'base_color_texture')
    video, = video_ids(parsed)
    old = first(parsed,b'Connections'); new = first(converted,b'Connections')
    old_len = len(new.elems)
    new.elems[:] = [d for s,d in zip(old.elems,new.elems,strict=True) if s.props != [b'OO',video,target]]
    assert len(new.elems) == old_len-1, 'expected exactly one removed Video link'
    if nonvideo:
        # An OO edge from an actual Material is NOT a Video relationship.
        mat = next(e.props[0] for e in first(parsed,b'Objects').elems if e.id==b'Material')
        new.elems.append(connection(b'OO',mat,target))
    encode_bin.write(output,converted,version)


def make_ambiguous(source, output):
    # Source is the exact distinct-two-Video fixture, already independently
    # generated/validated. Add the second source Video to the first texture.
    parsed, version = parse_fbx.parse(source)
    converted = convert(parsed)
    target = texture_id(parsed,'base_color_texture')
    videos = video_ids(parsed)
    assert len(videos)==2
    first(converted,b'Connections').elems.append(connection(b'OO',videos[1],target))
    encode_bin.write(output,converted,version)


def make(shared, distinct, directory):
    directory.mkdir(parents=True,exist_ok=True)
    make_alias(shared,str(directory/'fixture-video-shared-alias.fbx'))
    make_missing(shared,str(directory/'fixture-video-missing-link.fbx'))
    make_missing(shared,str(directory/'fixture-video-nonvideo-link.fbx'),nonvideo=True)
    make_ambiguous(distinct,str(directory/'fixture-video-ambiguous-link.fbx'))


def texture_files(path):
    parsed,_ = parse_fbx.parse(path)
    result = {}
    for t in first(parsed,b'Objects').elems:
        if t.id != b'Texture': continue
        result[name(t)] = {e.id.decode():e.props[0].decode('utf-8','replace') for e in t.elems if e.id in (b'FileName',b'RelativeFilename')}
    return result


def compare_alias(source,candidate):
    a,b = snapshot(source),snapshot(candidate)
    ta,tb = texture_files(source),texture_files(candidate)
    assert a['declared_video_count'] == a['actual_video_count'] == 1,a
    av = a['videos'][0]
    assert av['textures']==['base_color_texture','specular_texture'] and av['payload_bytes']==623,a
    assert ta['base_color_texture']['RelativeFilename']=='aliases/first-texture.png'
    assert av['relative'] != ta['base_color_texture']['RelativeFilename'], 'source must distinguish Video metadata from Texture alias'
    # Absolute paths may intentionally relocate safely to relative. Require
    # original Video relative metadata, content and graph independently of
    # the separate Texture file aliases.
    def fingerprint(r):
        return sorted((v['name'],v['relative'],v['payload_bytes'],v['payload_sha256'],tuple(v['textures'])) for v in r['videos'])
    checks={
        'video_original_relative_metadata_payload_and_link_partition':fingerprint(a)==fingerprint(b),
        'texture_relative_aliases_preserved_separately':{n:t.get('RelativeFilename') for n,t in ta.items()}=={n:t.get('RelativeFilename') for n,t in tb.items()},
        'definitions_video_count_equals_actual_objects':b['declared_video_count']==b['actual_video_count'],
    }
    print('VIDEO_LINK_METADATA_ORACLE '+json.dumps({'pass':all(checks.values()),'checks':checks,'source':a,'candidate':b,'source_texture_files':ta,'candidate_texture_files':tb},sort_keys=True))
    assert all(checks.values()), 'shared Video metadata failure: '+', '.join(k for k,v in checks.items() if not v)


if __name__=='__main__':
    mode,*args=sys.argv[sys.argv.index('--')+1:]
    if mode=='make':
        shared,distinct,directory=args
        make(shared,distinct,Path(directory))
    elif mode=='compare-alias':
        compare_alias(*args)
    else:
        raise ValueError(mode)
