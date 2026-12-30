"""Independent Blender raw FBX: direct diffuse, normal, AO and specular views.
All four source Texture objects share the original contained Video but bind
independent authored UVs, colorspaces and material property roles.
"""
import sys,runpy
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index("--")+1:])
helper=runpy.run_path(str(helper_path));convert,first,connection=(helper[x] for x in ("convert","first","connection"))
doc,version=parse_fbx.parse(str(source));dst=convert(doc)
obj,objects=first(doc,b"Objects"),first(dst,b"Objects")
original=next(n for n in obj.elems if n.id==b"Material")
base=next(n for n in obj.elems if n.id==b"Texture" and b"LayerBase" in n.props[1])
top=next(n for n in obj.elems if n.id==b"Texture" and b"LayerTop" in n.props[1])
video=next(n for n in obj.elems if n.id==b"Video")
layer=next(n for n in obj.elems if n.id==b"LayeredTexture")
next_id=max(n.props[0] for n in obj.elems)+1
objects.elems[:]=[d for o,d in zip(obj.elems,objects.elems,strict=True) if o is not layer]
old,new=first(doc,b"Connections"),first(dst,b"Connections")
new.elems[:]=[d for o,d in zip(old.elems,new.elems,strict=True) if layer.props[0] not in o.props[1:3]]
new.elems.extend([connection(b"OP",base.props[0],original.props[0],b"DiffuseColor"),connection(b"OP",top.props[0],original.props[0],b"NormalMap")])
for i,(label,role,original_texture) in enumerate([(b"SpecularDirect",b"SpecularColor",top),(b"AmbientOcclusionDirect",b"Maya|TEX_ao_map",top)]):
    ident=next_id+i
    n=encode_bin.FBXElem(b"Texture")
    n.add_int64(ident);n.add_string(label+b"\x00\x01Texture");n.add_string(original_texture.props[2]);n.elems.extend(convert(e) for e in original_texture.elems)
    objects.elems.append(n)
    new.elems.extend([connection(b"OO",video.props[0],ident),connection(b"OP",ident,original.props[0],role)])
defs,outdefs=first(doc,b"Definitions"),first(dst,b"Definitions")
outdefs.elems[:]=[d for o,d in zip(defs.elems,outdefs.elems,strict=True) if not(o.id==b"ObjectType" and o.props[0]==b"LayeredTexture")]
for o,d in zip([n for n in defs.elems if not(n.id==b"ObjectType" and n.props[0]==b"LayeredTexture")],outdefs.elems,strict=True):
    if o.id==b"Count":
        e=encode_bin.FBXElem(b"Count");e.add_int32(o.props[0]+1);outdefs.elems[outdefs.elems.index(d)]=e
    if o.id==b"ObjectType" and o.props[0]==b"Texture":
        i=next(i for i,n in enumerate(o.elems) if n.id==b"Count")
        e=encode_bin.FBXElem(b"Count");e.add_int32(4);d.elems[i]=e
encode_bin.write(str(output),dst,version)
print("Independent direct normal/specular/AO FBX source authored")
