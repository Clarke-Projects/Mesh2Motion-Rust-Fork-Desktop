"""Independently author Lambert raw shading on previously qualified FBX assets.
Preserve geometry, authored UVs, bindings, material P70 and texture resources.
One explicit untextured variant removes only its file resources/edges.
"""
import sys
import runpy
from pathlib import Path
from io_scene_fbx import encode_bin, parse_fbx

project, out = map(Path, sys.argv[sys.argv.index("--") + 1:])
helper=runpy.run_path(str(project/"crates/fbx-loader/tests/fixtures/independent-extended-texture-oracle.py"))
convert,first=helper["convert"],helper["first"]
def elem(key,method,value):
    e=encode_bin.FBXElem(key);getattr(e,method)(value);return e
for name,source_name,untextured in [
    ("generic-lambert-diffuse-skin.fbx","generic-textured-skin.fbx",False),
    ("generic-lambert-roles-skin.fbx","generic-phong-roles-skin.fbx",False),
    ("generic-lambert-untextured-skin.fbx","generic-textured-skin.fbx",True),
    ("generic-lambert-static.fbx","generic-static-textured.fbx",False),
]:
    a,v=parse_fbx.parse(str(project/"crates/m2m-fbx-transfer/tests/fixtures"/source_name));b=convert(a)
    old,new=first(a,b"Objects"),first(b,b"Objects")
    removed={n.props[0] for n in old.elems if untextured and n.id in (b"Texture",b"Video")}
    assert not untextured or len(removed)>0
    for x,y in zip(old.elems,new.elems,strict=True):
        if x.id==b"Material":
            index=next(i for i,e in enumerate(x.elems) if e.id==b"ShadingModel")
            y.elems[index]=elem(b"ShadingModel","add_string",b"lambert")
    if removed:
        new.elems[:]=[y for x,y in zip(old.elems,new.elems,strict=True) if x.props[0] not in removed]
        oldc,newc=first(a,b"Connections"),first(b,b"Connections")
        newc.elems[:]=[y for x,y in zip(oldc.elems,newc.elems,strict=True) if x.props[1] not in removed and x.props[2] not in removed]
        defs=first(b,b"Definitions");od=first(a,b"Definitions")
        defs.elems[:]=[elem(b"Count","add_int32",x.props[0]-len(removed)) if x.id==b"Count" else y
                       for x,y in zip(od.elems,defs.elems,strict=True)
                       if not(x.id==b"ObjectType" and x.props[0] in (b"Texture",b"Video"))]
    path=out/name;encode_bin.write(str(path),b,v)
    check,_=parse_fbx.parse(str(path));src={x.props[0]:x for x in old.elems}
    for x in first(check,b"Objects").elems:
        y=src[x.props[0]]
        if x.id==b"Material":
            assert tuple(first(x,b"ShadingModel").props)==(b"lambert",)
            assert [e for e in x.elems if e.id!=b"ShadingModel"]==[e for e in y.elems if e.id!=b"ShadingModel"]
        else: assert x==y
    assert {x.props[0] for x in first(check,b"Objects").elems}==set(src)-removed
    print("PASS independent Lambert source",path)
