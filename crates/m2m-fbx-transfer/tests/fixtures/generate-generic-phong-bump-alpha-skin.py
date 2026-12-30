"""Independent direct FBX bump and alpha texture role fixture.
Replace the normal view with a true scalar bump view, preserve exact original
normal-independent source UV graph, add a separate alpha-map view, and set
authored nonzero bump scale. All file textures share the original Video.
"""
import sys,runpy
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index("--")+1:])
helper=runpy.run_path(str(helper_path));convert,first,connection=(helper[x] for x in ("convert","first","connection"))
doc,version=parse_fbx.parse(str(source));dst=convert(doc)
obj,objects=first(doc,b"Objects"),first(dst,b"Objects")
original=next(n for n in obj.elems if n.id==b"Material")
normal=next(n for n in obj.elems if n.id==b"Texture" and b"LayerTop" in n.props[1])
base=next(n for n in obj.elems if n.id==b"Texture" and b"LayerBase" in n.props[1])
video=next(n for n in obj.elems if n.id==b"Video")
next_id=max(n.props[0] for n in obj.elems)+1
for source_obj,target_obj in zip(obj.elems,objects.elems,strict=True):
    if source_obj is original:
        original_props=first(source_obj,b"Properties70");target_props=first(target_obj,b"Properties70")
        i=next(i for i,n in enumerate(original_props.elems) if n.props[0]==b"BumpFactor")
        n=encode_bin.FBXElem(b"P")
        for p in original_props.elems[i].props[:4]:n.add_string(p)
        n.add_float64(1.0);target_props.elems[i]=n
    if source_obj is normal:
        original_props=first(source_obj,b"Properties70");target_props=first(target_obj,b"Properties70")
        i=next(i for i,n in enumerate(original_props.elems) if n.props[0]==b"UVSet")
        n=encode_bin.FBXElem(b"P")
        for p in original_props.elems[i].props[:4]:n.add_string(p)
        n.add_string(b"TextureUV");target_props.elems[i]=n
old,new=first(doc,b"Connections"),first(dst,b"Connections")
for i,c in enumerate(old.elems):
    if tuple(c.props)==(b"OP",normal.props[0],original.props[0],b"NormalMap"):
        new.elems[i]=connection(b"OP",normal.props[0],original.props[0],b"Bump")
n=encode_bin.FBXElem(b"Texture");n.add_int64(next_id);n.add_string(b"AlphaDirect\x00\x01Texture");n.add_string(base.props[2]);n.elems.extend(convert(e) for e in base.elems);objects.elems.append(n)
new.elems.extend([connection(b"OO",video.props[0],next_id),connection(b"OP",next_id,original.props[0],b"TransparentColor")])
defs,outdefs=first(doc,b"Definitions"),first(dst,b"Definitions")
for o,d in zip(defs.elems,outdefs.elems,strict=True):
    if o.id==b"Count":
        e=encode_bin.FBXElem(b"Count");e.add_int32(o.props[0]+1);outdefs.elems[outdefs.elems.index(d)]=e
    if o.id==b"ObjectType" and o.props[0]==b"Texture":
        i=next(i for i,n in enumerate(o.elems) if n.id==b"Count")
        e=encode_bin.FBXElem(b"Count");e.add_int32(o.elems[i].props[0]+1);d.elems[i]=e
encode_bin.write(str(output),dst,version)
print("Independent direct bump/alpha source authored")
