"""Lossless compact oracle encoding for the no-dependency skin domain."""
import json
import sys

with open(sys.argv[1]) as source:
    v=json.load(source)
assert v['schema']=='m2m-extremity-correction-oracle/v1'
def csv(s):return ','.join(map(str,s))
def opt(x):return '-' if x is None else str(x)
for c in v['cases']:
    bones=';'.join('|'.join([b['name'].encode().hex(),csv(b['world_position']),opt(b['parent_joint']),'1' if b['has_bone_parent'] else '0',csv(b['bone_children']),str(b['child_count'])]) for b in c['bones'])
    axes=';'.join('|'.join([str(a['joint']),str(a['parent_joint']),opt(a['primary_child']),csv(a['head']),csv(a['direction'])]) for a in c['axes'])
    e=c['expected'];assert e['weights']==c['weights']
    print(c['name'],bones,csv(c['positions']),csv(c['joints']),csv(c['weights']),axes,csv(e['joints']),e['corrected_vertices'],c['native_error'] or 'ok',sep='\t')
