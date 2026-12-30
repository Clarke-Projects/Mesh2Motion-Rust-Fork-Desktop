#!/usr/bin/env python3
"""Independent exact raw TransformAssociateModel/cluster provenance oracle.

Uses the prior standard-library FBX 7400 tree reader (not product codec). The
starting fixture is real Blender-authored translated mixed-weight geometry.
Variants change only the selected associate evidence; explicit mode/association
markers are synthetic source facts, not claimed SDK-produced additive semantics.
"""
from pathlib import Path
import argparse
import importlib.util
import hashlib
import json
from math import isfinite
import struct
import sys
import zlib

spec = importlib.util.spec_from_file_location('fbx_array_tree', Path(__file__).with_name('independent-layered-array-oracle.py'))
helper = importlib.util.module_from_spec(spec); sys.modules[spec.name] = helper; spec.loader.exec_module(helper)


def string_prop(value):
    return b'S' + struct.pack('<I', len(value)) + value


def trio(node):
    if node.nprops != 3 or node.props[:1] != b'L':
        return None
    object_id = struct.unpack_from('<q', node.props, 1)[0]
    pos = 9; values = []
    for _ in range(2):
        assert node.props[pos:pos+1] == b'S'
        size = struct.unpack_from('<I', node.props, pos+1)[0]
        pos += 5; values.append(node.props[pos:pos+size]); pos += size
    assert pos == len(node.props)
    return object_id, values[0].split(b'\x00\x01')[0].decode(), values[1].decode()


def clusters(nodes):
    for node in helper.one(nodes, b'Objects').children:
        ident = trio(node) if node.name == b'Deformer' else None
        if ident and ident[2] == 'Cluster': yield ident, node


def decode_matrix(node):
    if node.nprops != 1: return {'error':'property_count', 'count':node.nprops}
    report=helper.inspect_array(node,b'd','<d')
    values=report.get('values')
    if values is not None:
        report['values']=[v if isfinite(v) else repr(v) for v in values]
        report['finite']=all(isfinite(v) for v in values)
        report['exact_matrix_count']=len(values)==16
        report['values_sha256']=hashlib.sha256(struct.pack('<'+'d'*len(values),*values)).hexdigest()
    return report


def cluster_record(identity,node):
    values={'source_id':identity[0],'name':identity[1],'subtype':identity[2]}
    for k in (b'Transform',b'TransformLink',b'TransformAssociateModel'):
        values[k.decode()]=[decode_matrix(n) for n in node.children if n.name==k]
    for k in (b'Mode',b'LinkMode',b'AssociateModel'):
        values[k.decode()]=[{'nprops':n.nprops,'raw_property_hex':n.props.hex(),'children':[c.name.decode() for c in n.children]} for n in node.children if n.name==k]
    values['sparse_fields']={k.decode():hashlib.sha256(helper.one(node.children,k).props).hexdigest() for k in (b'Indexes',b'Weights')}
    return values


def inspect(path):
    _,nodes,_,_=helper.read_file(path)
    return [cluster_record(identity,node) for identity,node in clusters(nodes)]


def new_matrix(values):
    return helper.array_prop(b'd',len(values),0,struct.pack('<'+'d'*len(values),*values))


def unchanged_digest(nodes):
    h=hashlib.sha256()
    def walk(ns):
        for n in ns:
            if n.name in (b'TransformAssociateModel',b'AssociateModel',b'Mode',b'LinkMode'):
                continue
            h.update(struct.pack('<I',len(n.name)));h.update(n.name)
            h.update(struct.pack('<II',n.nprops,len(n.props)));h.update(n.props)
            walk(n.children);h.update(b'\x00')
    walk(nodes);return h.hexdigest()


def make(source, output):
    output.mkdir(parents=True, exist_ok=True)
    original=helper.read_file(source)
    original_digest=unchanged_digest(original[1])
    src_clusters=list(clusters(original[1]));assert [x[0][1] for x in src_clusters]==['Root','Child']
    for name in ['absent','matrix-mutated','explicit-mode-additive','explicit-linkmode-additive','explicit-mode-normalize','associate-child','short-matrix','nonfinite-matrix','duplicate-matrix']:
        tree=helper.read_file(source);rows=list(clusters(tree[1]));child=rows[1][1]
        associate=helper.one(child.children,b'TransformAssociateModel')
        original_values=decode_matrix(associate)['values'];assert len(original_values)==16 and original_values[12:15]==[3.,1.,-2.]
        modified=original_values.copy();modified[12:15]=[23.,-7.,11.]
        if name=='absent':
            for _,cluster in rows: cluster.children[:]=[n for n in cluster.children if n.name!=b'TransformAssociateModel']
        elif name=='matrix-mutated': associate.props=new_matrix(modified)
        elif name.startswith('explicit-'):
            key=b'LinkMode' if 'linkmode' in name else b'Mode'
            value=b'Normalize' if 'normalize' in name else b'Additive'
            child.children.append(helper.Node(key,1,string_prop(value),[],b''))
        elif name=='associate-child':
            # Lexical source-only marker with exact raw child matrix; this is a
            # conservative unsupported-evidence control, not a normative FBX
            # associate link graph or actual computed additive skinning.
            child.children.append(helper.Node(b'AssociateModel',0,b'',[helper.Node(b'Transform',1,new_matrix(modified),[],b'')],bytes(13)))
        elif name=='short-matrix': associate.props=new_matrix(modified[:-1])
        elif name=='nonfinite-matrix': modified[12]=float('nan');associate.props=new_matrix(modified)
        elif name=='duplicate-matrix': child.children.append(helper.Node(b'TransformAssociateModel',1,new_matrix(modified),[],b''))
        path=output/f'fixture-associate-{name}.fbx';helper.write_file(path,tree)
        assert unchanged_digest(helper.read_file(path)[1])==original_digest, name
        print(path.name,json.dumps(inspect(path),sort_keys=True))
    # Existing armature model to Child cluster: a second OO source node.
    # This introduces only one explicit extra connection, not guessed link semantics.
    tree=helper.read_file(source); objects=helper.one(tree[1],b'Objects')
    arm=next(trio(n)[0] for n in objects.children if n.name==b'Model' and trio(n)[1]=='TwoBoneRig')
    child=next(i[0] for i,n in clusters(tree[1]) if i[1]=='Child')
    edge=helper.Node(b'C',3,string_prop(b'OO')+b'L'+struct.pack('<q',arm)+b'L'+struct.pack('<q',child),[],b'')
    helper.one(tree[1],b'Connections').children.append(edge)
    path=output/'fixture-associate-extra-model-link.fbx';helper.write_file(path,tree)
    verified=helper.read_file(path);assert helper.one(verified[1],b'Connections').children.pop().props==edge.props
    assert unchanged_digest(verified[1])==original_digest
    print(path.name,'extra OO source and cluster',arm,child,'remaining records exact')
    print('non-associate tree SHA256',original_digest)


def main():
    parser=argparse.ArgumentParser(description=__doc__);sub=parser.add_subparsers(dest='mode',required=True)
    make_p=sub.add_parser('make');make_p.add_argument('source',type=Path);make_p.add_argument('output',type=Path)
    inspect_p=sub.add_parser('inspect');inspect_p.add_argument('source',type=Path)
    args=parser.parse_args()
    if args.mode=='make': make(args.source,args.output)
    else: print(json.dumps(inspect(args.source),sort_keys=True))

if __name__=='__main__':main()
