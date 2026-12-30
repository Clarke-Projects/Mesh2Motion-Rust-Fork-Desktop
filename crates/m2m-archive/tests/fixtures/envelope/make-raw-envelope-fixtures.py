#!/usr/bin/env python3
"""Tiny standard descriptor and ZIP64 boundary, no huge declared data."""
import io,zipfile,struct
from pathlib import Path
P=Path(__file__).parent
class NonSeek(io.BytesIO):
 def seekable(self):return False
 def seek(self,*args):raise io.UnsupportedOperation('nonseekable')
stream=NonSeek()
with zipfile.ZipFile(stream,'w',compression=zipfile.ZIP_DEFLATED) as z:
 i=zipfile.ZipInfo('rig.gltf',date_time=(2020,1,1,0,0,0));i.compress_type=zipfile.ZIP_DEFLATED;z.writestr(i,b'valid descriptor')
b=stream.getvalue();(P/'descriptor-valid.zip').write_bytes(b);pos=b.index(b'PK\x07\x08');bad=bytearray(b);bad[pos+4]^=1;(P/'descriptor-bad.zip').write_bytes(bad)
stream=io.BytesIO()
with zipfile.ZipFile(stream,'w',compression=zipfile.ZIP_STORED) as z:
 i=zipfile.ZipInfo('rig.gltf',date_time=(2020,1,1,0,0,0));i.compress_type=zipfile.ZIP_STORED
 with z.open(i,'w',force_zip64=True) as f:f.write(b'tiny ZIP64 explicit encoding')
(P/'zip64-small.zip').write_bytes(stream.getvalue())
