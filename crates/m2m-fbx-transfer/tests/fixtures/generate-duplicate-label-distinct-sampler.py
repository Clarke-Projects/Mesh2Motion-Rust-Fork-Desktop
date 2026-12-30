"""Independent same-label FBX resources with different source IDs and wrap modes."""
import runpy,sys
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index('--')+1:])
helper=runpy.run_path(str(helper_path));convert,first=(helper[k] for k in ('convert','first'))
parsed,version=parse_fbx.parse(str(source));target=convert(parsed)
src=first(parsed,b'Objects');dst=first(target,b'Objects')
selected=[(s,d) for s,d in zip(src.elems,dst.elems,strict=True) if s.id==b'Texture']
assert len(selected)==2 and selected[0][0].props[1]==selected[1][0].props[1] and selected[0][0].props[0]!=selected[1][0].props[0]
s,d=selected[1];sp,dp=first(s,b'Properties70'),first(d,b'Properties70')
dp.elems[:]=[a for n,a in zip(sp.elems,dp.elems,strict=True) if n.id!=b'P' or n.props[0]!=b'WrapModeU']
p=encode_bin.FBXElem(b'P')
for value in (b'WrapModeU',b'enum',b'',b''):p.add_string(value)
p.add_int32(1);dp.elems.append(p)
encode_bin.write(str(output),target,version)
print('PASS independent duplicated label, distinct source IDs and U sampler clamp')
