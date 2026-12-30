#!/usr/bin/env python3
"""Small independent FBX structural edge cases for raw pre-parse coverage.

No enormous counts, no giant zlib payloads; all inputs derive from the same
properly authored 7400 fixture. Except deliberate single malformed property /
header, payloads are valid. Test only with resource/time limits.
"""
from pathlib import Path
import argparse
import importlib.util
import struct
import sys
import zlib

helper_path = Path(__file__).with_name('independent-layered-array-oracle.py')
spec = importlib.util.spec_from_file_location('layer_array_oracle', helper_path)
helper = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = helper
spec.loader.exec_module(helper)


def locate(data, name):
    found = []
    offset = 0
    while True:
        name_start = data.find(name, offset)
        if name_start < 0: break
        offset = name_start + len(name)
        node_start = name_start - helper.HEADER.size
        if node_start < 27: continue
        stop, count, plen, nlen = helper.HEADER.unpack_from(data, node_start)
        if nlen == len(name) and stop <= len(data) and stop > name_start + nlen:
            found.append((node_start, stop, count, plen))
    assert len(found) == 1, (name, found)
    return found[0]


def make(source, output):
    output.mkdir(parents=True, exist_ok=True)
    original = source.read_bytes()
    blend_start, blend_end, count, plen = locate(original, b'BlendModes')
    layer_start, layer_end, _, _ = locate(original, b'LayeredTexture')
    assert count == 1 and blend_start < blend_end < layer_end
    # Header-only corruptions. Retain all original bytes except one u32.
    for key, offset, value in [
        ('child-end-backwards', blend_start, blend_start + 1),
        ('child-end-cross-parent', blend_start, layer_end + 1),
        ('property-extent-too-short', blend_start + 8, 13),
        ('property-extent-past-node', blend_start + 8, plen + 1),
        ('zero-property-count', blend_start + 4, 0),
        ('missing-second-property', blend_start + 4, 2),
    ]:
        data = bytearray(original)
        struct.pack_into('<I', data, offset, value)
        path = output / f'fixture-layer-structure-{key}.fbx'
        path.write_bytes(data)
        print(path.name, 'offset', offset, 'original', struct.unpack_from('<I', original, offset)[0], 'mutated', value)
    # Properly framed node with extra property bytes / property count. The
    # first array is valid; second property also tiny and zlib-valid.
    for key in ['two-valid-properties', 'extra-property-byte', 'mode-29-valid', 'mode-30-invalid']:
        tree = helper.read_file(source)
        layer, children = helper.layer_nodes(tree[1]); assert len(children)==2
        modes = helper.one(layer.children, b'BlendModes')
        extra = helper.array_prop(b'i', 2, 1, zlib.compress(struct.pack('<ii', 3, 4)))
        if key == 'two-valid-properties':
            modes.nprops = 2; modes.props += extra
        elif key == 'extra-property-byte':
            modes.props += b'X'
        else:
            mode = 29 if key == 'mode-29-valid' else 30
            modes.props = helper.array_prop(b'i', 2, 1, zlib.compress(struct.pack('<ii', mode, 4)))
        path = output / f'fixture-layer-structure-{key}.fbx'
        helper.write_file(path, tree)
        print(path.name, 'prop count', modes.nprops, 'prop length', len(modes.props))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('source', type=Path)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    make(args.source, args.output)

if __name__ == '__main__':
    main()
