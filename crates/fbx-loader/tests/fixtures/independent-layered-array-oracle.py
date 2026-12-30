#!/usr/bin/env python3
"""Independent bounded binary FBX 7400 LayeredTexture array fixture generator.

Does not use the product codec, fbx-rs, or Blender's decoder. Keeps all source
properties untouched except the targeted arrays and recalculates node offsets.
Invalid payloads are intentionally tiny; do not feed dangerous declared counts
into a third-party parser before the authoritative raw validation gate exists.
"""
from dataclasses import dataclass
from pathlib import Path
import argparse
import json
import struct
import zlib

HEADER = struct.Struct('<IIIB')
MAGIC = b'Kaydara FBX Binary  \x00\x1a\x00'

@dataclass
class Node:
    name: bytes
    nprops: int
    props: bytes
    children: list
    terminator: bytes


def parse_nodes(data, start, end):
    nodes = []
    pos = start
    while pos < end:
        if data[pos:pos + HEADER.size] == bytes(HEADER.size):
            return nodes, data[pos:pos + HEADER.size], pos + HEADER.size
        stop, nprops, plen, nlen = HEADER.unpack_from(data, pos)
        nstart = pos + HEADER.size
        pstart = nstart + nlen
        cstart = pstart + plen
        assert cstart <= stop <= end and stop > pos, (pos, stop, end)
        children, term, child_end = parse_nodes(data, cstart, stop)
        assert child_end == stop
        nodes.append(Node(data[nstart:pstart], nprops, data[pstart:cstart], children, term))
        pos = stop
    return nodes, b'', pos


def read_file(path):
    data = path.read_bytes()
    assert data[:23] == MAGIC and struct.unpack_from('<I', data, 23)[0] == 7400
    nodes, term, stop = parse_nodes(data, 27, len(data))
    return data[:27], nodes, term, data[stop:]


def emit_node(node, start):
    prefix_len = HEADER.size + len(node.name) + len(node.props)
    pos = start + prefix_len
    children = []
    for child in node.children:
        encoded = emit_node(child, pos)
        children.append(encoded)
        pos += len(encoded)
    pos += len(node.terminator)
    return (HEADER.pack(pos, node.nprops, len(node.props), len(node.name)) + node.name + node.props
            + b''.join(children) + node.terminator)


def write_file(path, source):
    head, nodes, term, footer = source
    result = bytearray(head)
    for node in nodes:
        result.extend(emit_node(node, len(result)))
    result.extend(term)
    result.extend(footer)
    path.write_bytes(result)


def one(nodes, name):
    matches = [node for node in nodes if node.name == name]
    assert len(matches) == 1, (name, len(matches))
    return matches[0]


def layer_nodes(nodes):
    objects = one(nodes, b'Objects')
    layer = one(objects.children, b'LayeredTexture')
    assert layer.props[:1] == b'L'
    layer_id = struct.unpack_from('<q', layer.props, 1)[0]
    connections = one(nodes, b'Connections')
    children = []
    for edge in connections.children:
        # OO row: S len=2 "OO", L source, L destination. Distinct from OP.
        if edge.name == b'C' and edge.props[:7] == b'S\x02\x00\x00\x00OO':
            props = edge.props[7:]
            assert props[:1] == props[9:10] == b'L'
            child, parent = struct.unpack_from('<q', props, 1)[0], struct.unpack_from('<q', props, 10)[0]
            if parent == layer_id:
                children.append(child)
    return layer, children


def array_prop(kind, count, encoding, payload, length=None):
    return kind + struct.pack('<III', count, encoding, len(payload) if length is None else length) + payload


def inspect_array(node, kind, fmt, max_count=4096):
    p = node.props
    if node.nprops != 1 or len(p) < 13 or p[:1] != kind:
        return {'error': 'invalid scalar array property'}
    count, encoding, length = struct.unpack_from('<III', p, 1)
    payload = p[13:]
    out = {'count': count, 'encoding': encoding, 'declared_length': length, 'actual_length': len(payload)}
    if len(payload) != length:
        return out | {'error': 'payload length mismatch'}
    if count > max_count:
        return out | {'error': 'count exceeds oracle cap'}
    expected = count * struct.calcsize(fmt)
    if encoding == 0:
        raw = payload
    elif encoding == 1:
        dec = zlib.decompressobj()
        try:
            raw = dec.decompress(payload, expected + 1)
        except zlib.error as exc:
            return out | {'error': f'zlib error: {exc}'}
        if len(raw) != expected or not dec.eof or dec.unused_data or dec.unconsumed_tail:
            return out | {'error': 'zlib extent mismatch', 'decoded': len(raw), 'eof': dec.eof,
                          'unused': len(dec.unused_data), 'unconsumed': len(dec.unconsumed_tail)}
    else:
        return out | {'error': 'unsupported encoding'}
    if len(raw) != expected:
        return out | {'error': 'decoded byte count mismatch', 'decoded': len(raw)}
    return out | {'values': [v[0] for v in struct.iter_unpack(fmt, raw)]}


def inspect(path):
    _, nodes, _, _ = read_file(path)
    layer, children = layer_nodes(nodes)
    modes = inspect_array(one(layer.children, b'BlendModes'), b'i', '<i')
    alphas = inspect_array(one(layer.children, b'Alphas'), b'd', '<d')
    exact_count = len(children) == modes.get('count') == alphas.get('count')
    return {'child_count': len(children), 'modes': modes, 'alphas': alphas, 'exact_child_count': exact_count,
            'valid': exact_count and 'error' not in modes and 'error' not in alphas}


def make(source, output):
    output.mkdir(parents=True, exist_ok=True)
    mode_raw, alpha_raw = struct.pack('<ii', 0, 4), struct.pack('<dd', 1., .35)
    compressed = zlib.compress(mode_raw)
    valid_modes = array_prop(b'i', 2, 1, compressed)
    valid_alphas = array_prop(b'd', 2, 1, zlib.compress(alpha_raw))
    variants = {
        'compressed-valid': (valid_modes, valid_alphas, True),
        'compressed-truncated': (array_prop(b'i', 2, 1, compressed[:-2]), valid_alphas, False),
        'compressed-trailing': (array_prop(b'i', 2, 1, compressed + b'junk'), valid_alphas, False),
        'compressed-extra-decoded': (array_prop(b'i', 2, 1, zlib.compress(mode_raw + struct.pack('<i', 4))), valid_alphas, False),
        'compressed-output-overrun': (array_prop(b'i', 2, 1, zlib.compress(mode_raw + bytes(65536))), valid_alphas, False),
        'compressed-count-overflow': (array_prop(b'i', 0xffffffff, 1, compressed), valid_alphas, False),
        'compressed-count-over-cap': (array_prop(b'i', 4097, 1, compressed), valid_alphas, False),
        'compressed-length-overrun': (array_prop(b'i', 2, 1, compressed, length=len(compressed) + 32), valid_alphas, False),
        'unsupported-encoding': (array_prop(b'i', 2, 2, compressed), valid_alphas, False),
        'short-child-count': (array_prop(b'i', 1, 1, zlib.compress(mode_raw[:4])), valid_alphas, False),
        'extra-child-count': (valid_modes, array_prop(b'd', 3, 1, zlib.compress(alpha_raw + struct.pack('<d', .5))), False),
    }
    for key, (modes, alphas, expected) in variants.items():
        tree = read_file(source)
        layer, children = layer_nodes(tree[1]); assert len(children) == 2
        one(layer.children, b'BlendModes').props = modes
        one(layer.children, b'Alphas').props = alphas
        path = output / f'fixture-layer-array-{key}.fbx'
        write_file(path, tree)
        report = inspect(path)
        assert report['valid'] == expected, (key, report)
        if expected:
            assert report['modes']['values'] == [0, 4] and report['alphas']['values'] == [1., .35]
        print(path.name, json.dumps(report, sort_keys=True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest='mode', required=True)
    gen = sub.add_parser('make'); gen.add_argument('source', type=Path); gen.add_argument('output', type=Path)
    chk = sub.add_parser('inspect'); chk.add_argument('path', type=Path)
    args = parser.parse_args()
    if args.mode == 'make':
        make(args.source, args.output)
    else:
        print(json.dumps(inspect(args.path), sort_keys=True))

if __name__ == '__main__':
    main()
