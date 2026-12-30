import json
import sys

with open(sys.argv[1]) as source:
    data=json.load(source)
for c in data['cases']:
    bones=';'.join(','.join([b['name'].encode().hex(),str(b['parent']) if b['parent'] is not None else '-',str(int(b['has_bone_parent']))]) for b in c['bones'])
    row_data=lambda rows:';'.join(','.join(map(str,row['joints']+row['weights'])) for row in rows)
    pairs=';'.join(','.join(str(p[k]) for k in ('vertex_a','vertex_b','bone_a','bone_b','smoothing_type')) for p in c['expected'].get('pairs',[]))
    print(c['name'],bones,','.join(x for p in c['positions'] for x in p),'none' if c['indices'] is None else ','.join(map(str,c['indices'])),row_data(c['rows']),c['max_operations'],c['native_error'] or '-',pairs,row_data(c['expected'].get('rows',[])),sep='\t')
