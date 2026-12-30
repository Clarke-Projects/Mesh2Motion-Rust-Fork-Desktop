"""Independent test-only NumPy separable area integral oracle.

Accept RGBA8 row-major bytes and dimensions/transfer on argv. Each generated
level rounds to 8-bit before the next, straight alpha is linear. Output raw
generated levels concatenated in floor-halved order (never source level).
Independent separable integral differs from Rust nested footprint accumulation.
"""
import math
import sys
import numpy as np

assert np.__version__ == "2.5.5"
w,h,transfer = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
data = np.frombuffer(sys.stdin.buffer.read(), dtype=np.uint8).reshape(h,w,4)

def axis_integral(a, dst, axis):
    src = a.shape[axis]
    a = np.moveaxis(a, axis, 0)
    out = np.empty((dst,*a.shape[1:]), dtype=a.dtype)
    for i in range(dst):
        begin, end = i*src, (i+1)*src
        left,right = begin//dst, (end+dst-1)//dst
        weights = np.array([min(end,(j+1)*dst)-max(begin,j*dst) for j in range(left,right)],dtype=a.dtype)
        out[i] = np.tensordot(weights, a[left:right], axes=(0,0))
    return np.moveaxis(out,0,axis)

while w>1 or h>1:
    nw,nh = max(1,w//2),max(1,h//2)
    denom = w*h
    code = data.astype(np.uint64)
    totals = axis_integral(axis_integral(code,nw,1),nh,0)
    result = ((totals + denom//2)//denom).astype(np.uint8)
    if transfer == "srgb":
        rgb = data[:,:,:3].astype(np.float64)/255
        rgb = np.where(rgb <= 0.04045, rgb/12.92, ((rgb+0.055)/1.055)**2.4)
        rgb = axis_integral(axis_integral(rgb,nw,1),nh,0)/denom
        encoded = np.where(rgb<=0.0031308,12.92*rgb,1.055*rgb**(1/2.4)-0.055)
        result[:,:,:3] = np.clip(np.floor(encoded*255+0.5),0,255).astype(np.uint8)
    sys.stdout.buffer.write(result.tobytes())
    data=result
    w,h=nw,nh
