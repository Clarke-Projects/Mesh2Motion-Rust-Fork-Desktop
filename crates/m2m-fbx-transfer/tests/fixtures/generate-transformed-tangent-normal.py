"""Independent raw FBX counterexample: the authored normal texture samples transformed UV0."""
import runpy,sys
from pathlib import Path
from io_scene_fbx import encode_bin,parse_fbx
source,output,helper_path=map(Path,sys.argv[sys.argv.index('--')+1:])
helper=runpy.run_path(str(helper_path));convert,first=(helper[k] for k in ('convert','first'))
parsed,version=parse_fbx.parse(str(source));target=convert(parsed)
links=first(parsed,b'Connections').elems
normal_ids={e.props[1] for e in links if e.id==b'C' and len(e.props)>3 and e.props[3]==b'NormalMap'}
assert normal_ids
src=first(parsed,b'Objects');dst=first(target,b'Objects')
for s,d in zip(src.elems,dst.elems,strict=True):
 if s.id!=b'Texture' or s.props[0] not in normal_ids:continue
 sp,dp=first(s,b'Properties70'),first(d,b'Properties70')
 dp.elems[:]=[a for n,a in zip(sp.elems,dp.elems,strict=True) if n.id!=b'P' or n.props[0]!=b'Scaling']
 p=encode_bin.FBXElem(b'P')
 for value in (b'Scaling',b'Vector3D',b'Vector',b''):p.add_string(value)
 for value in (2.,1.,1.):p.add_float64(value)
 dp.elems.append(p)
encode_bin.write(str(output),target,version)
print('PASS independent transformed normal texture counterexample with source frames unchanged')
