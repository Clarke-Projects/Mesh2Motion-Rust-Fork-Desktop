"""Independent narrow source-ID/OO graph witness for four pinned FBX 7400 files.
No transform evaluation, geometry decoder, native FBX library or external IO.
"""
import hashlib
import pathlib
import struct
import sys

PINNED = {
    "fixture-transformed.fbx": "6809472ab6aaa314400d12724ed04b84b1589fbc302564e4b75c076dda64f350",
    "fixture-instanced.fbx": "528bd00a953579e113075a656ed0b59ac60723f8ac657c43f8640dd8adee52d2",
    "fixture-oracle-bind.fbx": "ee3680bdc4692f58a57f6ee0e791228189132e0dbfb1f50e60b326b755a4d2e0",
    "fixture-armature-anim.fbx": "70c1d2681cb1ca7de080d21e897d727dd6446ab2877ec6661a493e76ebb2c0ad",
}
SETTINGS = {b"CoordAxis", b"CoordAxisSign", b"UpAxis", b"UpAxisSign", b"FrontAxis", b"FrontAxisSign", b"UnitScaleFactor", b"TimeMode", b"CustomFrameRate"}
MODEL = {b"Lcl Translation", b"Lcl Rotation", b"Lcl Scaling", b"GeometricTranslation", b"GeometricRotation", b"GeometricScaling", b"RotationOffset", b"RotationPivot", b"ScalingOffset", b"ScalingPivot", b"PreRotation", b"PostRotation", b"RotationOrder", b"InheritType"}


def parse(data):
    assert data.startswith(b"Kaydara FBX Binary  \x00\x1a\x00")
    assert len(data) < 128 * 1024 and struct.unpack_from("<I", data, 23)[0] == 7400
    assert data[27:40] != bytes(13)
    def prop(at, stop):
        assert at < stop
        tag = data[at:at+1]
        at += 1
        if tag in (b"Y", b"C", b"I", b"F", b"D", b"L"):
            fmt = {b"Y":"<h",b"C":"<?",b"I":"<i",b"F":"<f",b"D":"<d",b"L":"<q"}[tag]
            count=struct.calcsize(fmt)
            assert at + count <= stop
            # Preserve exact raw scalar tag/bits in evidence, not JSON decimal.
            return (tag, data[at:at+count]), at+count
        if tag in (b"S", b"R"):
            assert at+4<=stop
            n=struct.unpack_from("<I",data,at)[0]
            at+=4
            assert at+n<=stop
            return (tag,data[at:at+n]),at+n
        if tag in (b"f",b"d",b"l",b"i",b"b",b"c"):
            assert at+12<=stop
            count,encoding,n=struct.unpack_from("<III",data,at)
            at+=12
            assert encoding in (0,1) and count<1_000_000 and at+n<=stop
            # No decode: selected graph witness never needs array contents.
            return (tag,None),at+n
        raise AssertionError(f"unknown property {tag!r}")
    records=0
    def nodes(at, stop, depth):
        nonlocal records
        assert depth <= 64
        output=[]
        while at+13<=stop:
            end,nprops,size,nlen=struct.unpack_from("<IIIB",data,at)
            if (end,nprops,size,nlen)==(0,0,0,0):
                return output,at+13
            records+=1
            assert records<=20000 and nprops<=200000 and nlen>0
            name_start=at+13; start=name_start+nlen; prop_end=start+size
            assert prop_end <= end <= stop and end>at
            name=data[name_start:start]
            values=[]
            for _ in range(nprops):
                p,start=prop(start,prop_end)
                values.append(p)
            assert start==prop_end
            if prop_end==end:
                children=[]
            else:
                children,after=nodes(prop_end,end,depth+1)
                assert after==end
            output.append((name,values,children,at))
            at=end
        raise AssertionError("unterminated record list")
    result,_=nodes(27,len(data),0)
    return result


def scalar_i(p):
    assert p[0]==b"L"
    return struct.unpack("<q",p[1])[0]


def string(p):
    assert p[0]==b"S"
    return p[1]


def section(records,name):
    row=[r for r in records if r[0]==name]
    assert len(row)==1
    return row[0][2]


def selected_properties(records, names):
    groups=[r for r in records if r[0]==b"Properties70"]
    assert len(groups)<=1
    props=[]
    for r in groups[0][2] if groups else []:
        assert r[0]==b"P"
        vals=r[1]
        name=string(vals[0])
        if name in names:
            assert len(vals)>=5
            props.append((name,r[3],[string(v) for v in vals[1:4]],vals[4:]))
    assert len({name for name,_,_,_ in props})==len(props)
    return props


def rows_for(file):
    raw=file.read_bytes()
    assert hashlib.sha256(raw).hexdigest()==PINNED[file.name]
    data=parse(raw)
    objects={}
    for name,props,children,offset in section(data,b"Objects"):
        assert len(props)==3
        i=scalar_i(props[0]);assert i!=0 and i not in objects
        objects[i]=(name,string(props[1]),string(props[2]),children,offset)
    edges=[]
    for name,props,_,offset in section(data,b"Connections"):
        assert name==b"C"
        kind=string(props[0]);a=scalar_i(props[1]);b=scalar_i(props[2])
        assert a in objects and (b==0 or b in objects)
        if kind==b"OO":
            assert len(props)==3
            edges.append((a,b,offset))
        else:
            assert kind==b"OP" and len(props)==4
    models={i:v for i,v in objects.items() if v[0]==b"Model"}
    meshes={i:v for i,v in objects.items() if v[0]==b"Geometry" and v[2]==b"Mesh"}
    rows=[f"F {file.name} {PINNED[file.name]} {len(models)} {len(meshes)}"]
    for i,(kind,label,subtype,children,offset) in models.items():
        parents=[(b,o) for a,b,o in edges if a==i and (b==0 or b in models)]
        assert len(parents)==1
        parent,edge_offset=parents[0]
        rows.append(f"N {i} {parent} {offset} {edge_offset} {label.hex()} {subtype.hex()}")
        for name,prop_offset,descriptors,values in selected_properties(children,MODEL):
            rows.append(f"P {i} {name.hex()} {prop_offset} {' '.join(d.hex() or '-' for d in descriptors)} {' '.join(tag.decode()+':'+raw.hex() for tag,raw in values)}")
    for i,(_,label,subtype,_,offset) in meshes.items():
        instances=[(b,o) for a,b,o in edges if a==i and b in models]
        assert instances and len({n for n,_ in instances})==len(instances)
        rows.append(f"M {i} {offset} {label.hex()} {' '.join(str(n)+':'+str(o) for n,o in instances)}")
    settings=section(data,b"GlobalSettings")
    for name,prop_offset,descriptors,values in selected_properties(settings,SETTINGS):
        rows.append(f"S {name.hex()} {prop_offset} {' '.join(d.hex() or '-' for d in descriptors)} {' '.join(tag.decode()+':'+raw.hex() for tag,raw in values)}")
    return rows

if __name__=="__main__":
    root=pathlib.Path(sys.argv[1])
    for name in PINNED:
        print("\n".join(rows_for(root/name)))
