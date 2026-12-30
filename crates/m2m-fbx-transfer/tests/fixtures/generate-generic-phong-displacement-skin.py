"""Independent raw Blender author of an ordinary direct Phong displacement view."""
import sys,runpy
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index("--")+1:])
helper=runpy.run_path(str(helper_path));convert,first,connection=(helper[x] for x in ("convert","first","connection"))
doc,version=parse_fbx.parse(str(source));dst=convert(doc)
obj,objects=first(doc,b"Objects"),first(dst,b"Objects")
original=next(n for n in obj.elems if n.id==b"Material")
normal=next(n for n in obj.elems if n.id==b"Texture" and b"LayerTop" in n.props[1])
old,new=first(doc,b"Connections"),first(dst,b"Connections")
i=next(i for i,c in enumerate(old.elems) if tuple(c.props)==(b"OP",normal.props[0],original.props[0],b"NormalMap"))
new.elems[i]=connection(b"OP",normal.props[0],original.props[0],b"DisplacementColor")
encode_bin.write(str(output),dst,version)
print("Independent direct displacement source authored; only one ordered link changed")
