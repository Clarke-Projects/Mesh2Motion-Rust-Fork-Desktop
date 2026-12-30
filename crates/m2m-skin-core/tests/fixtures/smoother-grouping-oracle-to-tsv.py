import json
import sys

with open(sys.argv[1]) as source:
    data=json.load(source)
for c in data['cases']:
    groups=lambda x:';'.join(','.join(map(str,row)) for row in x)
    print(c['name'],c['count'],c['limit'],','.join(v for row in c['positions'] for v in row),c['native_error'] or '-',groups(c['expected'].get('groups',[])),groups(c['expected'].get('shared',[])),sep='\t')
