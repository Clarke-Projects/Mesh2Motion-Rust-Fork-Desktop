"""Independent raw indexed UV/corner and sampler property evidence."""
import pathlib
import struct
import sys
import zlib
from importlib.util import module_from_spec, spec_from_file_location

spec=spec_from_file_location("material",pathlib.Path(__file__).with_name("source-material-oracle.py"))
assert spec is not None and spec.loader is not None
material=module_from_spec(spec);spec.loader.exec_module(material)
graph=material.graph

def array(data,offset,tag,fmt):
    end,count,size,nlen=struct.unpack_from("<IIIB",data,offset);at=offset+13+nlen
    assert count==1 and end==at+size and data[at:at+1]==tag
    items,enc,length=struct.unpack_from("<III",data,at+1)
    width=struct.calcsize(fmt);assert size==13+length and items<10000
    payload=data[at+13:end]
    if enc==1:
        dec=zlib.decompressobj();payload=dec.decompress(payload,items*width+1)
        assert dec.eof and not dec.unused_data and not dec.unconsumed_tail
    else:assert enc==0
    assert len(payload)==items*width
    return list(struct.unpack("<"+str(items)+fmt,payload))

def field(children,name,tag):
    off,val=material.field(children,name,tag)
    return off,val

def off(children,name):
    [o]=[o for n,_,_,o in children if n==name]
    return o

def int32(raw):
    assert raw[0]==b"I"
    return struct.unpack("<i",raw[1])[0]

def properties(children):
    groups=[ch for n,_,ch,_ in children if n==b"Properties70"];assert len(groups)<=1
    result={}
    for n,p,_,o in groups[0] if groups else []:
        assert n==b"P" and len(p)>=5
        name=graph.string(p[0]);assert name not in result
        result[name]=(o,p[4:])
    return result

def raw_sampler(children):
    p=properties(children)
    def val(name,tag,count,fmt=None):
        if name not in p:return "None"
        off,v=p[name];assert len(v)==count and all(x[0]==tag for x in v)
        if fmt:
            out=[struct.unpack(fmt,b)[0] for _,b in v]
            out=str(out[0]) if count==1 else str(out)
        else:
            assert count==1;out='b"'+v[0][1].decode()+'"'
        return f"Some(({off}, {out}))"
    uv=val(b"UVSet",b"S",1)
    u=val(b"WrapModeU",b"I",1,"<i");v=val(b"WrapModeV",b"I",1,"<i")
    t=val(b"Translation",b"D",3,"<Q");r=val(b"Rotation",b"D",3,"<Q");s=val(b"Scaling",b"D",3,"<Q")
    return f"RawSampler {{ uv_set: {uv}, wrap: [{u}, {v}], translation: {t}, rotation: {r}, scaling: {s} }}"

def generate(root,reports):
    print("// Generated from exact FBX bytes by tests/fixtures/source-uv-oracle.py.")
    print("const RAW_UV_PROFILES: &[RawUvProfile] = &[")
    for name,sha in material.PINNED:
        path=root/name
        if not path.exists():path=reports/name
        data,obj,_=material.read(path,sha)
        [geo]=[i for i,v in obj.items() if v[0]==b"Geometry" and v[2]==b"Mesh"]
        ch=obj[geo][3]
        pos=off(ch,b"Vertices");poly=off(ch,b"PolygonVertexIndex")
        positions=array(data,pos,b"d","Q");polygon=array(data,poly,b"i","i")
        assert len(positions)%3==0
        # The source Layer index actually references each typed UV record.
        uv_refs={}
        for lname,lp,lch,lo in ch:
            if lname!=b"Layer":continue
            assert len(lp)==1;layer=int32(lp[0])
            for el,_,ec,eo in lch:
                if el!=b"LayerElement":continue
                _,typ=field(ec,b"Type",b"S")
                if typ!=b"LayerElementUV":continue
                ti,idx=field(ec,b"TypedIndex",b"I");idx=struct.unpack("<i",idx)[0]
                assert idx not in uv_refs
                uv_refs[idx]=(layer,lo,eo,ti)
        sets=[]
        for n,p,uc,o in ch:
            if n!=b"LayerElementUV":continue
            assert len(p)==1;idx=int32(p[0])
            name_off,uvname=field(uc,b"Name",b"S")
            mo,mapping=field(uc,b"MappingInformationType",b"S")
            ro,reference=field(uc,b"ReferenceInformationType",b"S")
            assert mapping==b"ByPolygonVertex" and reference==b"IndexToDirect"
            vo,io=off(uc,b"UV"),off(uc,b"UVIndex")
            values=array(data,vo,b"d","Q");indices=array(data,io,b"i","i")
            assert len(values)%2==0 and len(indices)==len(polygon)
            layer,lr,er,ti=uv_refs[idx]
            sets.append((idx,f'RawUvSet {{ typed_index: {idx}, layer_index: {layer}, layer_record: {lr}, layer_element_record: {er}, typed_index_record: {ti}, record: {o}, name_offset: {name_off}, name: b"{uvname.decode()}", mapping_offset: {mo}, mapping: b"ByPolygonVertex", reference_offset: {ro}, reference: b"IndexToDirect", value_offset: {vo}, index_offset: {io}, uv_bits: &{values}, indices: &{indices} }}'))
        assert {i for i,_ in sets}==set(uv_refs) and len(sets)==len(uv_refs)
        defs=graph.section(graph.parse(data),b"Definitions")
        [template]=[cc for n,p,ch,_ in defs if n==b"ObjectType" and graph.string(p[0])==b"Texture" for nm,q,cc,_ in ch if nm==b"PropertyTemplate" and graph.string(q[0])==b"FbxFileTexture"]
        print(f'    RawUvProfile {{ name: "{name}", geometry: {geo}, position_offset: {pos}, point_count: {len(positions)//3}, polygon_offset: {poly}, polygon: &{polygon}, template: {raw_sampler(template)}, sets: &[')
        for _,value in sorted(sets):print(f"        {value},")
        print("    ], textures: &[")
        for tid,v in obj.items():
            if v[0]==b"Texture":print(f"        RawTextureUv {{ id: {tid}, sampler: {raw_sampler(v[3])} }},")
        print("    ] },")
    print("];")

if __name__=="__main__":
    generate(pathlib.Path(sys.argv[1]),pathlib.Path(sys.argv[2]))
