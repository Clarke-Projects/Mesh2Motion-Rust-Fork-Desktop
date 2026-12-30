"""Generate exact known raw material slot, texture and Video identity witnesses."""
import hashlib
import pathlib
import struct
import sys
import zlib
from importlib.util import module_from_spec, spec_from_file_location

spec=spec_from_file_location("graph",pathlib.Path(__file__).with_name("source-graph-oracle.py"))
assert spec is not None and spec.loader is not None
graph=module_from_spec(spec); spec.loader.exec_module(graph)

PINNED=[
("fixture-independent-material.fbx","53f0f7e55e2290496a9866c03b67c97b37ea2062178922bfcec3a3dabf7ea65e"),
("fixture-textured.fbx","223b91263654ba133eaf202f50f1f70b64d32f4f2ab0dacc68b140efdde554c7"),
("fixture-texture-sampling.fbx","e98e687b60daf1f42365ec5d53744ee209a94e4edb109e1f6cbb1c79c58fd752"),
("fixture-material-variants.fbx","4b027854ebfe81f4a9f361b17376b9250d07a0a90f7241a9800047a1d11e9c8d"),
("fixture-extended-texture-transform-shared.fbx","a43e34fcab9a550b397c76edadaca999b861e894c10e39f1f6cb338cd6524ca3"),
("fixture-extended-texture-distinct-video-identity.fbx","a69f7ff1ab55e45eba98fd8767d9826319a9492ccf977f50d90c33620c98faa7"),
("fixture-extended-texture-multi-uv.fbx","ef78d6fba488e7c95e01a22f2801931a26114223be29c7e9e5daaee224a96d27"),
]
SURFACE={b"Material",b"Texture",b"Video",b"LayeredTexture"}

def read(path,sha):
    data=path.read_bytes(); assert hashlib.sha256(data).hexdigest()==sha
    d=graph.parse(data)
    obj={graph.scalar_i(p[0]):(k,graph.string(p[1]),graph.string(p[2]),ch,off) for k,p,ch,off in graph.section(d,b"Objects")}
    edges=[(graph.string(p[0]),graph.scalar_i(p[1]),graph.scalar_i(p[2]),graph.string(p[3]) if len(p)==4 else b"",off)
           for _,p,_,off in graph.section(d,b"Connections")]
    return data,obj,edges

def field(children,name,tag):
    [(p,off)]=[(p,o) for n,p,_,o in children if n==name]
    assert len(p)==1 and p[0][0]==tag
    return off,p[0][1]

def blob(children,name,tag):
    off,data=field(children,name,tag)
    return f'RawBlob {{ offset: {off}, length: {len(data)}, sha256: {list(hashlib.sha256(data).digest())} }}'

def int_array(data,offset):
    end,count,size,nlen=struct.unpack_from("<IIIB",data,offset); at=offset+13+nlen
    assert count==1 and end==at+size and data[at:at+1]==b"i"
    items,enc,length=struct.unpack_from("<III",data,at+1)
    assert size==13+length and items<1000
    payload=data[at+13:end]
    if enc==1:
        dec=zlib.decompressobj()
        payload=dec.decompress(payload,items*4+1)
        assert dec.eof and not dec.unused_data and not dec.unconsumed_tail
    else: assert enc==0
    assert len(payload)==items*4
    return list(struct.unpack("<"+str(items)+"i",payload))

def generate(root,reports):
    for name,sha in graph.PINNED.items():
        _,obj,_=read(root/name,sha)
        assert not any(v[0] in SURFACE for v in obj.values())
    print("// Generated from exact pinned FBX source by tests/fixtures/source-material-oracle.py.")
    print("const RAW_MATERIAL_PROFILES: &[RawProfile] = &[")
    for name,sha in PINNED:
        rootfile=root/name
        data,obj,edges=read(rootfile if rootfile.exists() else reports/name,sha)
        assert not any(v[0]==b"LayeredTexture" for v in obj.values())
        [model]=[i for i,v in obj.items() if v[0]==b"Model"]
        [geo]=[i for i,v in obj.items() if v[0:1]==(b"Geometry",) and v[2]==b"Mesh"]
        [(k,_,_,_,geo_edge)]=[e for e in edges if e[1]==geo and e[2]==model]
        assert k==b"OO"
        [(ch,layer_off)]=[(ch,off) for nm,_,ch,off in obj[geo][3] if nm==b"LayerElementMaterial"]
        map_off,mapping=field(ch,b"MappingInformationType",b"S")
        ref_off,ref=field(ch,b"ReferenceInformationType",b"S")
        [face_off]=[off for n,_,_,off in ch if n==b"Materials"]
        assert mapping in (b"ByPolygon",b"AllSame") and ref==b"IndexToDirect"
        slots=int_array(data,face_off)
        print(f'    RawProfile {{ name: "{name}", sha256: {list(bytes.fromhex(sha))}, model: {model}, model_record: {obj[model][4]}, geometry: {geo}, geometry_record: {obj[geo][4]}, geometry_edge: {geo_edge}, material_layer: {layer_off}, mapping_offset: {map_off}, mapping: b"{mapping.decode()}", reference_offset: {ref_off}, reference: b"{ref.decode()}", face_offset: {face_off}, slots: &{slots},')
        print("        materials: &[")
        mat_edges=[(a,off) for kind,a,b,_,off in edges if b==model and obj[a][0]==b"Material" and kind==b"OO"]
        assert {a for a,_ in mat_edges}=={i for i,v in obj.items() if v[0]==b"Material"}
        for mid,off in mat_edges:
            print(f"            RawMaterial {{ id: {mid}, record: {obj[mid][4]}, model_edge: {off} }},")
        print("        ],\n        textures: &[")
        tex_ids=[i for i,v in obj.items() if v[0]==b"Texture"]
        video_ids=[i for i,v in obj.items() if v[0]==b"Video"]
        for tid in tex_ids:
            [(k,_,mat,prop,op)]=[e for e in edges if e[1]==tid]
            assert k==b"OP" and obj[mat][0]==b"Material"
            [(k,vid,_,_,oo)]=[e for e in edges if e[2]==tid]
            assert k==b"OO" and obj[vid][0]==b"Video"
            print(f'            RawTexture {{ id: {tid}, record: {obj[tid][4]}, material: {mat}, property: b"{prop.decode()}", material_edge: {op}, video: {vid}, video_edge: {oo} }},')
        print("        ],\n        videos: &[")
        for vid in video_ids:
            children=obj[vid][3]
            print(f'            RawVideo {{ id: {vid}, record: {obj[vid][4]}, filename: {blob(children,b"Filename",b"S")}, relative_filename: {blob(children,b"RelativeFilename",b"S")}, content: {blob(children,b"Content",b"R")} }},')
        print("        ]\n    },")
    print("];")

if __name__=="__main__":
    generate(pathlib.Path(sys.argv[1]),pathlib.Path(sys.argv[2]))
