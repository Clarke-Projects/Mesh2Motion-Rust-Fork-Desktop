"""Generate exact raw material/template, texture flags and contained PNG receipt for two pinned ordinary FBX files."""
import hashlib
import pathlib
import struct
import sys
import zlib
from importlib.util import module_from_spec, spec_from_file_location

spec=spec_from_file_location("material",pathlib.Path(__file__).with_name("source-material-oracle.py"))
assert spec is not None and spec.loader is not None
material=module_from_spec(spec);spec.loader.exec_module(material)
graph=material.graph

def literal(b):
    return 'b"'+b.decode("ascii")+'"'

def scalar(value):
    t,v=value
    if t==b"S":return f"RawScalar::String({literal(v)})"
    if t==b"I":return f"RawScalar::I32({struct.unpack('<i',v)[0]})"
    if t==b"D":return f"RawScalar::F64({struct.unpack('<Q',v)[0]})"
    raise AssertionError(t)

def properties(children):
    groups=[ch for n,_,ch,_ in children if n==b"Properties70"];assert len(groups)<=1
    result=[]
    for n,p,_,o in groups[0] if groups else []:
        assert n==b"P" and len(p)>=5
        name=graph.string(p[0]);desc=[literal(graph.string(x)) for x in p[1:4]]
        assert name not in [r[0] for r in result]
        result.append((name,f'RawProperty {{ record: {o}, name: {literal(name)}, descriptors: [{", ".join(desc)}], values: &[{", ".join(scalar(v) for v in p[4:])}] }}'))
    return "&["+ ", ".join(v for _,v in result)+"]"

def png(payload):
    assert payload[:8]==b"\x89PNG\r\n\x1a\n" and len(payload)<4096
    at=8; chunks=[]; idat=b""
    while at+12<=len(payload):
        size=struct.unpack_from(">I",payload,at)[0];kind=payload[at+4:at+8]
        end=at+12+size;assert end<=len(payload);v=payload[at+8:end-4]
        assert zlib.crc32(kind+v)&0xffffffff==struct.unpack_from(">I",payload,end-4)[0]
        if kind==b"IDAT":idat+=v
        chunks.append((kind,v));at=end
        if kind==b"IEND":break
    assert at==len(payload) and chunks[-1]==(b"IEND",b"")
    [ihdr]=[v for k,v in chunks if k==b"IHDR"]
    assert struct.unpack(">IIBBBBB",ihdr)==(2,2,8,6,0,0,0)
    [srgb]=[v for k,v in chunks if k==b"sRGB"];assert srgb==b"\x03"
    [cicp]=[v for k,v in chunks if k==b"cICP"];assert cicp==b"\x01\x0d\x00\x01"
    [icc]=[v for k,v in chunks if k==b"iCCP"]
    dec=zlib.decompressobj();raw=dec.decompress(idat,19);assert dec.eof and not dec.unused_data and not dec.unconsumed_tail and len(raw)==18
    # Independent tiny exact source RGBA8 row filter decode; no production image parser.
    rows=[];prev=[0]*8
    for row in (raw[:9],raw[9:]):
        typ=row[0];assert typ in range(5);out=[]
        for i,v in enumerate(row[1:]):
            a=out[i-4] if i>=4 else 0;b=prev[i];c=prev[i-4] if i>=4 else 0
            p=a+b-c;pa,pb,pc=abs(p-a),abs(p-b),abs(p-c)
            paeth=a if pa<=pb and pa<=pc else b if pb<=pc else c
            pred=(0,a,b,(a+b)//2,paeth)[typ]
            out.append((v+pred)&255)
        rows+=out;prev=out
    assert all(v==255 for v in rows[3::4])
    return f'PngProof {{ dimensions: [2, 2], srgb_intent: 3, cicp: [1, 13, 0, 1], iccp_sha256: {list(hashlib.sha256(icc).digest())}, rgba: &{rows} }}'

def generate(root,reports):
    print("// Generated from two exact ordinary FBX source files by tests/fixtures/source-phong-oracle.py.")
    print("const RAW_PHONG_PROFILES: &[RawPhongProfile] = &[")
    for name,sha in (material.PINNED[0],material.PINNED[2]):
        path=root/name
        if not path.exists():path=reports/name
        data,obj,_=material.read(path,sha)
        defs=graph.section(graph.parse(data),b"Definitions")
        def template(kind,subtype,defs=defs):
            [(off,ch)]=[(off,cc) for n,p,ch,_ in defs if n==b"ObjectType" and graph.string(p[0])==kind for nm,q,cc,off in ch if nm==b"PropertyTemplate" and graph.string(q[0])==subtype]
            return off,properties(ch)
        mo,mp=template(b"Material",b"FbxSurfacePhong");to,tp=template(b"Texture",b"FbxFileTexture")
        [model]=[i for i,v in obj.items() if v[0]==b"Model"]
        co,cv=material.field(obj[model][3],b"Culling",b"S");assert cv==b"CullingOff"
        print(f'    RawPhongProfile {{ name: "{name}", model: {model}, culling: ({co}, b"CullingOff"), material_template_record: {mo}, material_template: {mp}, texture_template_record: {to}, texture_template: {tp}, materials: &[')
        for i,(k,l,t,ch,off) in obj.items():
            if k!=b"Material":continue
            so,sv=material.field(ch,b"ShadingModel",b"S");assert sv==b"Phong"
            lo,lv=material.field(ch,b"MultiLayer",b"I");assert struct.unpack("<i",lv)[0]==0
            print(f'        RawPhongMaterial {{ id: {i}, shading: ({so}, b"Phong"), multilayer: ({lo}, 0), props: {properties(ch)} }},')
        print("    ], textures: &[")
        for i,(k,l,t,ch,off) in obj.items():
            if k==b"Texture":print(f"        RawPhongTexture {{ id: {i}, props: {properties(ch)} }},")
        print("    ], videos: &[")
        for i,(k,l,t,ch,off) in obj.items():
            if k==b"Video":
                _,payload=material.field(ch,b"Content",b"R")
                print(f"        RawPhongVideo {{ id: {i}, png: {png(payload)} }},")
        print("    ] },")
    print("];")

if __name__=="__main__":
    generate(pathlib.Path(sys.argv[1]),pathlib.Path(sys.argv[2]))
