"""Lossless compact oracle encoding; no serde dependency needed in skin crate."""
import json
import re
import sys

with open(sys.argv[1]) as source:
    data=json.load(source)
assert data['schema']=='m2m-weight-normalizer-oracle/v1'
for c in data['cases']:
    err=c['find'].get('error'); assert err==c['normalize'].get('error')
    code=err['code'] if err else 'ok'
    vertex=slot=expected=actual='-'
    if err:
        assert c['after']==c['weights']
        m=re.search(r'vertex (\d+)(?: slot (\d+))?',err['message'])
        if m:
            vertex=m.group(1)
            if m.group(2) is not None:slot=m.group(2)
        m=re.search(r'expected (\d+) slots, got (\d+)',err['message'])
        if m:expected,actual=m.groups()
    joints=c['joints']
    print(c['name'],c['position_count_bits'] or '-',','.join(c['weights']),joints['count_bits'] if joints else '-',','.join(joints['indices']) if joints else '-',code,vertex,slot,expected,actual,','.join(map(str,c['find'].get('result',[]))),','.join(c['after']),sep='\t')
