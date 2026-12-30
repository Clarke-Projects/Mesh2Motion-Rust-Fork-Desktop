"""Independent raw control point, polygon and sparse weight arrays at exact source offsets."""
import hashlib
import pathlib
import struct
import sys
from importlib.util import module_from_spec, spec_from_file_location

spec=spec_from_file_location("graph",pathlib.Path(__file__).with_name("source-graph-oracle.py"))
assert spec is not None and spec.loader is not None
graph=module_from_spec(spec)
spec.loader.exec_module(graph)


def array(data,offset,expected_tag):
    end,count,size,nlen=struct.unpack_from("<IIIB",data,offset)
    at=offset+13+nlen
    assert count==1 and end==at+size and data[at:at+1]==expected_tag
    items,encoding,length=struct.unpack_from("<III",data,at+1)
    # These four exact source sparse fixture records are uncompressed.
    width={b"i":4,b"d":8}[expected_tag]
    assert encoding==0 and length==items*width and size==13+length
    return data[at+13:end]


def rows(file):
    data=file.read_bytes()
    assert hashlib.sha256(data).hexdigest()==graph.PINNED[file.name]
    records=graph.parse(data)
    objects={graph.scalar_i(p[0]):(k,graph.string(p[2]),ch)
             for k,p,ch,_ in graph.section(records,b"Objects")}
    edges=[(graph.scalar_i(p[1]),graph.scalar_i(p[2]))
           for _,p,_,_ in graph.section(records,b"Connections")
           if graph.string(p[0])==b"OO"]
    ids=[i for i,(k,t,_) in objects.items() if (k,t)==(b"Deformer",b"Skin")]
    yield f"F {file.name} {len(ids)}"
    for sid in ids:
        _,_,children=objects[sid]
        assert not any(c[0] in (b"Indexes",b"BlendWeights",b"SkinningType") for c in children)
        [geo]=[b for a,b in edges if a==sid]
        yield f"S {sid} {geo}"
        for n,tag in [(b"Vertices",b"d"),(b"PolygonVertexIndex",b"i")]:
            [offset]=[o for name,_,_,o in objects[geo][2] if name==n]
            yield f"A {geo} {n.decode()} {offset} {array(data,offset,tag).hex()}"
        for cid in [a for a,b in edges if b==sid]:
            assert objects[cid][:2]==(b"Deformer",b"Cluster")
            assert not any(c[0] in (b"Mode",b"LinkMode") for c in objects[cid][2])
            for n,tag in [(b"Indexes",b"i"),(b"Weights",b"d")]:
                [offset]=[o for name,_,_,o in objects[cid][2] if name==n]
                yield f"A {cid} {n.decode()} {offset} {array(data,offset,tag).hex()}"


if __name__=="__main__":
    root=pathlib.Path(sys.argv[1])
    for name in graph.PINNED:
        print("\n".join(rows(root/name)))
