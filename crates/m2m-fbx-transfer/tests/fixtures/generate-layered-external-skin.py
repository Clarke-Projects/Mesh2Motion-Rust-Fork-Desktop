"""Independent external-layered FBX source: preserve all original material
graph, Video identifiers and filename metadata; remove only embedded Content.
The test explicitly selects the original generic-textured-skin.png payload.
"""
import sys,runpy
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index("--")+1:])
helper=runpy.run_path(str(helper_path));convert,first=(helper[x] for x in ("convert","first"))
doc,version=parse_fbx.parse(str(source));dst=convert(doc)
obj,objects=first(doc,b"Objects"),first(dst,b"Objects")
count=0
for o,d in zip(obj.elems,objects.elems,strict=True):
    if o.id==b"Video":
        old=len(d.elems);d.elems[:]=[n for n in d.elems if n.id!=b"Content"]
        assert old-len(d.elems)==1;count+=1
assert count==1
encode_bin.write(str(output),dst,version)
print("Independent layered source externalizes one original Video without changing any graph or sampler")
