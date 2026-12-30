"""Independent exact raw deformer graph/matrix witness (pinned FBX 7400 only)."""
import hashlib
import pathlib
import struct
import sys
import zlib
from importlib.util import spec_from_file_location, module_from_spec

spec = spec_from_file_location("graph", pathlib.Path(__file__).with_name("source-graph-oracle.py"))
assert spec is not None and spec.loader is not None
graph = module_from_spec(spec)
spec.loader.exec_module(graph)


def matrix(data, offset):
    end, count, size, nlen = struct.unpack_from("<IIIB", data, offset)
    start = offset + 13 + nlen
    assert count == 1 and start + size == end and data[start:start+1] == b"d"
    count, encoding, nbytes = struct.unpack_from("<III", data, start + 1)
    assert count == 16 and nbytes + 13 == size
    payload = data[start+13:end]
    if encoding == 1:
        decoder = zlib.decompressobj()
        payload = decoder.decompress(payload, 129)
        assert decoder.eof and not decoder.unused_data and not decoder.unconsumed_tail
    else:
        assert encoding == 0
    assert len(payload) == 128
    return payload.hex()


def rows(file):
    data = file.read_bytes()
    assert hashlib.sha256(data).hexdigest() == graph.PINNED[file.name]
    records = graph.parse(data)
    objects = {
        graph.scalar_i(props[0]): (kind, graph.string(props[1]), graph.string(props[2]), children, offset)
        for kind, props, children, offset in graph.section(records, b"Objects")
    }
    edges = [(graph.scalar_i(p[1]), graph.scalar_i(p[2]), o)
             for _, p, _, o in graph.section(records, b"Connections")
             if graph.string(p[0]) == b"OO"]
    skin_ids = [i for i, x in objects.items() if x[0] == b"Deformer" and x[2] == b"Skin"]
    yield f"F {file.name} {len(skin_ids)}"
    for sid in skin_ids:
        _, label, _, children, offset = objects[sid]
        assert not any(c[0] == b"SkinningType" for c in children)
        [(geo, eo)] = [(b, e) for a, b, e in edges if a == sid]
        assert objects[geo][0] == b"Geometry"
        yield f"S {sid} {offset} {label.hex()} {geo} {eo}"
        for cid, _, ce in [e for e in edges if e[1] == sid]:
            kind, label, subtype, children, offset = objects[cid]
            assert (kind, subtype) == (b"Deformer", b"Cluster")
            assert not any(c[0] in (b"Mode", b"LinkMode") for c in children)
            [(target, te)] = [(a, e) for a, b, e in edges if b == cid]
            assert objects[target][0] == b"Model" and objects[target][2] == b"LimbNode"
            yield f"C {cid} {offset} {label.hex()} {ce} {target} {te}"
            for name, _, _, off in children:
                if name in (b"Transform", b"TransformLink", b"TransformAssociateModel"):
                    yield f"M {cid} {name.decode()} {off} {matrix(data, off)}"


if __name__ == "__main__":
    root = pathlib.Path(sys.argv[1])
    for name in graph.PINNED:
        print("\n".join(rows(root / name)))
