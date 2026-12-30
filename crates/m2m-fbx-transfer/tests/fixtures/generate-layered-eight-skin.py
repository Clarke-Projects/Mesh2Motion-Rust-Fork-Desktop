"""Independently author the full eight-layer FBX stack using Blender raw FBX.
Seven additional textures, one original Video, distinct names, source UV
identity inherited from LayerTop. Six transparent intermediate layers have
zero opacity; the eighth layer reproduces the original two-layer result.
"""
import sys,runpy
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index("--")+1:])
helper=runpy.run_path(str(helper_path));convert,first,connection=(helper[x] for x in ("convert","first","connection"))
doc,version=parse_fbx.parse(str(source));dst=convert(doc)
obj,objects=first(doc,b"Objects"),first(dst,b"Objects")
top=next(n for n in obj.elems if n.id==b"Texture" and b"LayerTop" in n.props[1])
video=next(n for n in obj.elems if n.id==b"Video")
layer=next(n for n in obj.elems if n.id==b"LayeredTexture")
next_id=max(n.props[0] for n in obj.elems)+1
connections=first(dst,b"Connections")
for i in range(6):
    ident=next_id+i
    n=encode_bin.FBXElem(b"Texture")
    n.add_int64(ident);n.add_string(f"Layer{i+3}".encode()+b"\x00\x01Texture");n.add_string(top.props[2])
    n.elems.extend(convert(e) for e in top.elems)
    objects.elems.append(n)
    connections.elems.extend([connection(b"OO",video.props[0],ident),connection(b"OO",ident,layer.props[0])])
target=next(n for n in objects.elems if n.id==b"LayeredTexture")
def array(k,method,values):
    n=encode_bin.FBXElem(k);getattr(n,method)(values);return n
target.elems[:]=[array(b"BlendModes","add_int32_array",[0,4,0,4,0,4,0,4]) if n.id==b"BlendModes" else array(b"Alphas","add_float64_array",[1.,0.,0.,0.,0.,0.,0.,.35]) if n.id==b"Alphas" else n for n in target.elems]
defs,definitions=first(doc,b"Definitions"),first(dst,b"Definitions")
for o,d in zip(defs.elems,definitions.elems,strict=True):
    if o.id==b"Count":
        e=encode_bin.FBXElem(b"Count");e.add_int32(o.props[0]+6);definitions.elems[definitions.elems.index(d)]=e
    if o.id==b"ObjectType" and o.props[0]==b"Texture":
        i=next(i for i,n in enumerate(o.elems) if n.id==b"Count")
        e=encode_bin.FBXElem(b"Count");e.add_int32(o.elems[i].props[0]+6);d.elems[i]=e
encode_bin.write(str(output),dst,version)
print("Independent eight-layer source authored; 8 Texture objects share 1 Video")
