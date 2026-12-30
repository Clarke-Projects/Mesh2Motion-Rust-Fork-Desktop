"""Lossless compact oracle encoding; validates TS result/refusal provenance."""
import json
import sys

with open(sys.argv[1]) as source:
    data=json.load(source)
assert data['schema']=='m2m-smoother-adjacency-oracle/v1'
for c in data['cases']:
    exp=c['expected']; error=c['native_error']; budget=c['budget']
    if not error:
        assert 'error' not in exp and len(exp['neighbors'])==c['vertex_count']
    elif error in ('IncompleteTriangle','IndexOutOfRange'):
        assert exp['error']=='TypeError'
    else:
        assert 'neighbors' in exp
    indices='-' if c['indices'] is None else ','.join(map(str,c['indices']))
    out='' if error else ';'.join(','.join(map(str,r)) for r in exp['neighbors'])
    print(c['name'],c['vertex_count'],indices,budget['max_vertices'],budget['max_triangles'],budget['max_directed_edges'],error or 'ok',out,sep='\t')
