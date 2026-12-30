"""Independently author a two-material ordinary skin from original layered FBX.
Duplicate the original triangle as a spatially separated triangle, preserve
both UV set values and two Root/Child cluster rows, and give second triangle
a distinct untextured Phong material. Original texture and layer graph stay.
"""
import sys,runpy
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index("--")+1:])
helper=runpy.run_path(str(helper_path));convert,first,connection=(helper[x] for x in ("convert","first","connection"))
doc,version=parse_fbx.parse(str(source));dst=convert(doc)
obj,objects=first(doc,b"Objects"),first(dst,b"Objects")
geo=next(n for n in obj.elems if n.id==b"Geometry")
g=next(n for n in objects.elems if n.id==b"Geometry")
def replace(p,k,method,values):
    n=encode_bin.FBXElem(k);getattr(n,method)(values)
    i=next(i for i,e in enumerate(p.elems) if e.id==k);p.elems[i]=n
verts=list(first(geo,b"Vertices").props[0]);assert len(verts)==9
second=[v+(2. if i%3==0 else 0.) for i,v in enumerate(verts)]
replace(g,b"Vertices","add_float64_array",verts+second)
replace(g,b"PolygonVertexIndex","add_int32_array",[0,1,-3,3,4,-6])
replace(g,b"Edges","add_int32_array",[0,1,2,3,4,5])
norm=first(g,b"LayerElementNormal");replace(norm,b"NormalsIndex","add_int32_array",[0]*6)
for n in g.elems:
    if n.id==b"LayerElementUV":replace(n,b"UVIndex","add_int32_array",[0,1,2,0,1,2])
mat=first(g,b"LayerElementMaterial")
replace(mat,b"MappingInformationType","add_string",b"ByPolygon")
replace(mat,b"Materials","add_int32_array",[0,1])
for o,target in zip(obj.elems,objects.elems,strict=True):
    if o.id==b"Deformer" and o.props[2]==b"Cluster":
        ix=list(first(o,b"Indexes").props[0]);wt=list(first(o,b"Weights").props[0])
        replace(target,b"Indexes","add_int32_array",ix+[x+3 for x in ix])
        replace(target,b"Weights","add_float64_array",wt+wt)
original=next(n for n in obj.elems if n.id==b"Material")
ident=max(n.props[0] for n in obj.elems)+1
n=encode_bin.FBXElem(b"Material");n.add_int64(ident);n.add_string(b"PlainGreen\x00\x01Material");n.add_string(original.props[2]);n.elems.extend(convert(e) for e in original.elems)
props=first(n,b"Properties70");source_props=first(original,b"Properties70")
i=next(i for i,e in enumerate(source_props.elems) if e.props[0]==b"DiffuseColor")
p=encode_bin.FBXElem(b"P")
for v in source_props.elems[i].props[:4]:p.add_string(v)
for v in [.2,.7,.3]:p.add_float64(v)
props.elems[i]=p;objects.elems.append(n)
model=next(n for n in obj.elems if n.id==b"Model" and n.props[2]==b"Mesh")
first(dst,b"Connections").elems.append(connection(b"OO",ident,model.props[0]))
defs,definitions=first(doc,b"Definitions"),first(dst,b"Definitions")
for o,d in zip(defs.elems,definitions.elems,strict=True):
    if o.id==b"Count":
        e=encode_bin.FBXElem(b"Count");e.add_int32(o.props[0]+1);definitions.elems[definitions.elems.index(d)]=e
    if o.id==b"ObjectType" and o.props[0]==b"Material":
        i=next(i for i,n in enumerate(o.elems) if n.id==b"Count")
        e=encode_bin.FBXElem(b"Count");e.add_int32(o.elems[i].props[0]+1);d.elems[i]=e
encode_bin.write(str(output),dst,version)
print("Independent two-material layered ordinary skin authored")
