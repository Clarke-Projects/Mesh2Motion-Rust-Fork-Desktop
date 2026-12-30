"""Independent FBX layered-child UV capability/array validation fixtures.

Blender background modes:
  make MULTI_UV.fbx LAYERED.fbx OUT_DIRECTORY
  inspect FILE.fbx
For positive combined multi-UV/layered preservation use
independent-extended-texture-oracle.py -- compare source candidate.
Raw graph/UV layer semantics, not an actual layered Blender shader render.
"""

from io_scene_fbx import encode_bin, parse_fbx
import json
from math import isfinite
from pathlib import Path
import runpy
import sys

helper = runpy.run_path(str(Path(__file__).with_name('independent-extended-texture-oracle.py')))
convert, first, name, layered = (helper[key] for key in ('convert','first','name','layered'))


def patch_child_uv(source,output):
    parsed,version = parse_fbx.parse(source)
    converted=convert(parsed)
    for original,target in zip(first(parsed,b'Objects').elems,first(converted,b'Objects').elems,strict=True):
        if original.id!=b'Texture' or name(original)!='base_color_texture': continue
        src_props=first(original,b'Properties70'); dst_props=first(target,b'Properties70')
        dst_props.elems[:]=[d for s,d in zip(src_props.elems,dst_props.elems,strict=True) if not (s.id==b'P' and s.props[0]==b'UVSet')]
        prop=encode_bin.FBXElem(b'P')
        for field in (b'UVSet',b'KString',b'',b'',b'MissingLayer'): prop.add_string(field)
        dst_props.elems.append(prop)
        break
    else: raise AssertionError('missing layer child texture')
    encode_bin.write(output,converted,version)


def patch_layer_array(source,output,key,values,adder):
    parsed,version=parse_fbx.parse(source)
    converted=convert(parsed)
    layer=next(e for e in first(converted,b'Objects').elems if e.id==b'LayeredTexture')
    i=next(i for i,e in enumerate(layer.elems) if e.id==key)
    elem=encode_bin.FBXElem(key);getattr(elem,adder)(values);layer.elems[i]=elem
    encode_bin.write(output,converted,version)


def make(multi, layer_source,directory):
    directory.mkdir(parents=True,exist_ok=True)
    layered(Path(multi),directory/'fixture-layered-combined-multi-uv.fbx')
    patch_child_uv(layer_source,str(directory/'fixture-layered-missing-child-uv.fbx'))
    patch_layer_array(layer_source,str(directory/'fixture-layered-invalid-blend-mode.fbx'),b'BlendModes',[999,4],'add_int32_array')
    patch_layer_array(layer_source,str(directory/'fixture-layered-nonfinite-alpha.fbx'),b'Alphas',[1.0,float('nan')],'add_float64_array')


def inspect(path):
    root,_=parse_fbx.parse(path)
    objects=first(root,b'Objects')
    connections=first(root,b'Connections')
    ids={o.props[0]:(o.id.decode(),name(o)) for o in objects.elems}
    uv_layers={name(o): [(e.props[0],first(e,b'Name').props[0].decode()) for e in o.elems if e.id==b'LayerElementUV'] for o in objects.elems if o.id==b'Geometry'}
    texture_uv={}
    layer_records={}
    for o in objects.elems:
        if o.id==b'Texture':
            props=first(o,b'Properties70')
            texture_uv[name(o)]=next((p.props[-1].decode() for p in props.elems if p.id==b'P' and p.props[0]==b'UVSet'),'')
        if o.id==b'LayeredTexture':
            child_ids=[c.props[1] for c in connections.elems if c.props[0]==b'OO' and c.props[2]==o.props[0] and c.props[1] in ids]
            layer_records[name(o)]={'children':[ids[i] for i in child_ids], 'modes':list(first(o,b'BlendModes').props[0]), 'alphas':[float(x) if isfinite(x) else repr(x) for x in first(o,b'Alphas').props[0]]}
    material_links=[(ids[c.props[1]],ids[c.props[2]],c.props[3].decode()) for c in connections.elems if c.props[0]==b'OP' and c.props[1] in ids and c.props[2] in ids and ids[c.props[2]][0]=='Material']
    print('LAYERED_UV_VALIDATION '+json.dumps({'uv_layers':uv_layers,'texture_uv':texture_uv,'layers':layer_records,'material_links':sorted(material_links)},sort_keys=True))


if __name__=='__main__':
    mode,*args=sys.argv[sys.argv.index('--')+1:]
    if mode=='make':
        multi,layer_source,directory=args
        make(multi,layer_source,Path(directory))
    elif mode=='inspect':
        inspect(*args)
    else:
        raise ValueError(mode)
