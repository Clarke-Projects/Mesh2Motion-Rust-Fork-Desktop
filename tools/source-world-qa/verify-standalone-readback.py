#!/usr/bin/env python3
"""Independent raw GLB IBM, source-node world, camera and PNG parity verifier.

No Tauri/GUI/MCP. Uses the fixed 18 previously measured Three receipts and
declared pinned source facts, not a second renderer or inferred animation.
"""
import hashlib
import json
import math
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
FIXTURE = ROOT / "crates/wgpu-renderer/tests/fixtures/source-world-animated-poses.json"
PINS = ROOT / "crates/m2m-scene-render-plan/tests/fixtures/legacy-preview-sources.tsv"
PIN = "f56974b943fe7493db327a4d4cdfa380686dd229ae23a2b2caee95017bcaeb3a"
VIEWS = ("front", "back", "left", "right", "top", "bottom")
FRAME = {"up":[0,1,0], "right":[1,0,0], "forward":[0,0,-1]}

def sha(data):
    return hashlib.sha256(data).hexdigest()

def close(actual, expected):
    np.testing.assert_allclose(actual, expected, rtol=2e-10, atol=2e-10)

def same_f32(a,b):
    """No numerical tolerance; only +/- zero representational differences."""
    a=np.asarray(a,dtype=np.float32); b=np.asarray(b,dtype=np.float32)
    assert a.shape==b.shape and np.isfinite(a).all() and np.isfinite(b).all()
    diff=a.view(np.uint32)!=b.view(np.uint32)
    assert np.all(~diff | ((a==0)&(b==0)))
    return int(np.count_nonzero(diff))

def raw_source(row,pins):
    request=row["request"]
    key=request["source_path"]
    pin=next(p for p in pins if p[0]==request["source_sha256"] and p[6]=="mesh2motion-app/static/"+key)
    raw=(ROOT/pin[6]).read_bytes()
    assert sha(raw)==pin[0] and sha((ROOT/pin[7]).read_bytes())==pin[1]
    magic,version,length,jlen,jtype=struct.unpack_from("<5I",raw)
    assert (magic,version,length,jtype)==(0x46546c67,2,len(raw),0x4e4f534a)
    source=json.loads(raw[20:20+jlen])
    blen,btype=struct.unpack_from("<2I",raw,20+jlen)
    assert btype==0x004e4942 and 28+jlen+blen==len(raw)
    assert len(source["nodes"])==len(request["nodes"])
    assert [n["source_node_id"] for n in request["nodes"]]==list(range(len(source["nodes"])))
    assert len(source["skins"])==1
    skin=source["skins"][0]; ids=skin["joints"]
    accessor=source["accessors"][skin["inverseBindMatrices"]]
    view=source["bufferViews"][accessor["bufferView"]]
    # All nine source IBM accessors are actual uncompressed tightly packed
    # MAT4 float32. Never decode a sparse/compressed/strided body by assumption.
    assert accessor["type"]=="MAT4" and accessor["componentType"]==5126 and accessor["count"]==len(ids)
    assert "sparse" not in accessor and view["buffer"]==0 and "extensions" not in view
    assert view.get("byteStride",64)==64
    last=accessor.get("byteOffset",0)+len(ids)*64
    assert last<=view["byteLength"] and view.get("byteOffset",0)+last<=blen
    start=28+jlen+view.get("byteOffset",0)+accessor.get("byteOffset",0)
    raw_ibm=np.frombuffer(raw,dtype="<f4",count=len(ids)*16,offset=start).reshape(-1,16)
    assert np.isfinite(raw_ibm).all()
    return pin,source,ids,raw_ibm

def source_data(row,evidence,pins,native_clock):
    request=row["request"]
    pin,source,ids,raw_ibm=raw_source(row,pins)
    assert evidence["model"]==pin[6] and evidence["model_sha256"]==pin[0]
    assert evidence["clip"]==pin[7] and evidence["clip_sha256"]==pin[1]
    assert evidence["source_nodes"]==len(source["nodes"])
    assert evidence["joint_nodes"]==ids
    assert evidence["joint_names"]==[source["nodes"][i]["name"] for i in ids]
    assert same_f32(raw_ibm,evidence["raw_inverse_bind"])==0, "legacy raw IBM bits changed"
    worlds=np.asarray([request["nodes"][i]["world"] for i in ids],dtype=np.float64)
    positions=worlds[:,9:12]
    # Independent expansion and ordered float64 product, then one f32 cast.
    expanded=np.zeros((len(ids),16),dtype=np.float64); expanded[:,15]=1
    expanded[:,[0,1,2,4,5,6,8,9,10,12,13,14]]=worlds
    a=expanded.reshape(-1,4,4).transpose(0,2,1)
    b=raw_ibm.astype(np.float64).reshape(-1,4,4).transpose(0,2,1)
    product=(a[:,:,0,None]*b[:,None,0,:]+a[:,:,1,None]*b[:,None,1,:]+a[:,:,2,None]*b[:,None,2,:]+a[:,:,3,None]*b[:,None,3,:]).transpose(0,2,1).reshape(-1,16).astype(np.float32)
    zeros_typed=same_f32(product,evidence["typed_palette"])
    zeros_legacy=same_f32(product,evidence["legacy_palette"])
    zeros_pair=same_f32(evidence["typed_palette"],evidence["legacy_palette"])
    assert zeros_pair==evidence["signed_zero_palette"]
    native_max=0.0
    native_world_count=0
    if native_clock:
        # Distinct candidate source-clock worlds recorded BEFORE comparing
        # and rendering against the supplied independent Three receipts.
        all_reference=np.asarray([n["world"] for n in request["nodes"]],dtype=np.float64)
        candidate=np.asarray(evidence["native_generated_worlds"],dtype=np.float64)
        assert candidate.shape==all_reference.shape==(len(source["nodes"]),12)
        assert np.isfinite(candidate).all()
        native_max=float(np.max(np.abs(candidate-all_reference)))
        assert native_max<=1e-12
        assert abs(native_max-evidence["native_source_world_max_delta"])<1e-18
        native_world_count=len(candidate)
        expanded_native=np.zeros((len(ids),16),dtype=np.float64); expanded_native[:,15]=1
        expanded_native[:,[0,1,2,4,5,6,8,9,10,12,13,14]]=candidate[ids]
        aa=expanded_native.reshape(-1,4,4).transpose(0,2,1)
        native_product=(aa[:,:,0,None]*b[:,None,0,:]+aa[:,:,1,None]*b[:,None,1,:]+aa[:,:,2,None]*b[:,None,2,:]+aa[:,:,3,None]*b[:,None,3,:]).transpose(0,2,1).reshape(-1,16).astype(np.float32)
        same_f32(native_product,evidence["typed_palette"])
        same_f32(native_product,product)
    else:
        assert "native_generated_worlds" not in evidence
        assert "native_source_world_max_delta" not in evidence
    return positions,zeros_typed,zeros_legacy,zeros_pair,native_world_count,native_max

def camera_oracle(joints,view,projection,actual):
    # Independent explicit-axis geometry from exact source joint extents.
    center=(joints.min(axis=0)+joints.max(axis=0))/2
    ex=(joints.max(axis=0)-joints.min(axis=0))/2
    diag=max(np.linalg.norm(2*ex),.001); margin=max(.12*diag,.05)
    half_width,half_height,depth=ex[0]+margin,ex[1]+margin,ex[2]
    side=view in ("left","right"); above=view in ("top","bottom")
    vw=depth+margin if side else half_width
    vh=depth+margin if above else half_height
    vd=half_width-margin if side else half_height-margin if above else depth
    up,right,forward=[np.array(FRAME[k],dtype=float) for k in ("up","right","forward")]
    offset,camera_up={
        "front":(forward,up),"back":(-forward,up),"left":(-right,up),"right":(right,up),
        "top":(up,-forward),"bottom":(-up,forward)
    }[view]
    tan=math.tan(math.pi/9)
    distance=(2*diag if projection=="orthographic" else max(vw,vh)/tan)+vd+.1
    position=center+offset*distance; near,far=.01,distance+2*diag
    z=(position-center)/np.linalg.norm(position-center)
    x=np.cross(camera_up,z); x/=np.linalg.norm(x); y=np.cross(z,x)
    vm=np.eye(4); vm[:3,:3]=np.stack((x,y,z)); vm[:3,3]=-vm[:3,:3]@position
    pm=np.zeros((4,4))
    if projection=="orthographic":
        hh=max(vh,vw,.001); pm[0,0]=pm[1,1]=1/hh; pm[2,2]=-2/(far-near); pm[2,3]=-(far+near)/(far-near); pm[3,3]=1
        for key,value in (("left",-hh),("right",hh),("top",hh),("bottom",-hh)): close(actual[key],value)
    else:
        pm[0,0]=pm[1,1]=1/tan; pm[2,2]=-(far+near)/(far-near); pm[2,3]=-2*far*near/(far-near); pm[3,2]=-1
        close(actual["fov_degrees"],40); close(actual["aspect"],1)
    assert actual["projection"]==projection
    close(actual["position"],position); close(actual["target"],position-z)
    close(actual["up"],camera_up); close([actual["near"],actual["far"]],[near,far])
    close(actual["view_matrix"],vm.flatten(order="F")); close(actual["projection_matrix"],pm.flatten(order="F"))
    world=np.c_[joints,np.ones(len(joints))].T
    camera=vm@world; clip=(pm@camera).T; ndc=clip[:,:3]/clip[:,3,None]
    assert np.isfinite(ndc).all() and (np.abs(ndc)<=1+2e-10).all()
    uv=np.c_[(ndc[:,0]+1)/2,(1-ndc[:,1])/2,-camera[2]]
    # Independently validate the exact packed WebGPU conversion from the
    # already independently checked receipt's own f64 camera matrices.
    a=np.array(actual["projection_matrix"]).reshape(4,4,order="F")
    b=np.array(actual["view_matrix"]).reshape(4,4,order="F")
    packed=a[:,0,None]*b[None,0,:]+a[:,1,None]*b[None,1,:]+a[:,2,None]*b[None,2,:]+a[:,3,None]*b[None,3,:]
    packed[2]=.5*packed[2]+.5*packed[3]
    return uv,packed.flatten(order="F").astype(np.float32)

def fnv(data):
    h=0xcbf29ce484222325
    for b in data:
        h=((h^b)*0x100000001b3)&0xffffffffffffffff
    return f"{h:016x}"

def pixels(path):
    assert not path.is_symlink() and path.is_file()
    with Image.open(path) as image:
        assert image.size==(128,128) and image.mode=="RGBA"
        raw=image.tobytes()
    assert len(raw)==128*128*4 and any(raw[3::4]) and 0 in raw[3::4]
    return raw

def main():
    if sys.argv[1:] == ["--preflight"]:
        raw=FIXTURE.read_bytes()
        assert len(raw)==279487 and sha(raw)==PIN
        rows=json.loads(raw)
        pins=[line.split("\t") for line in PINS.read_text().splitlines()]
        counts=[raw_source(row,pins) for row in rows]
        nodes=sum(len(source["nodes"]) for _,source,_,_ in counts)
        joints=sum(len(ids) for _,_,ids,_ in counts)
        assert len(rows)==18 and nodes==1046 and joints==1008
        print(f"D1_SOURCE_PREFLIGHT samples={len(rows)} nodes={nodes} raw_ibm_joints={joints}")
        return
    directory=Path(sys.argv[1]).resolve(strict=True)
    revision=sys.argv[2]
    assert len(revision)==40
    assert len(sys.argv)==3 or sys.argv[3:]==["--native-source-clock"]
    native_clock=sys.argv[3:]==["--native-source-clock"]
    manifest=json.loads((directory/"manifest.json").read_bytes())
    raw=FIXTURE.read_bytes(); assert sha(raw)==PIN==manifest["fixture_sha256"]
    scope="standalone-vulkan-native-source-clock-v1" if native_clock else "standalone-vulkan-fixture-only"
    assert manifest["revision"]==revision and manifest["scope"]==scope
    assert manifest["explicit_frame"]==FRAME and (manifest["width"],manifest["height"])==(128,128)
    fixture=json.loads(raw); pins=[line.split("\t") for line in PINS.read_text().splitlines()]
    assert len(fixture)==len(manifest["samples"])==18
    totals={"nodes":0,"joints":0,"projections":0,"pairs":0,"typed_zeros":0,"legacy_zeros":0,"pair_zeros":0,"camera_zeros":0}
    sha_rows=[]
    native_world_count=0
    native_world_max=0.0
    for i,(row,evidence) in enumerate(zip(fixture,manifest["samples"],strict=True),start=1):
        for key in ("family","fraction","time"): assert evidence[key]==row[key]
        joints,typed_zero,legacy_zero,pair_zero,native_count,native_max=source_data(row,evidence,pins,native_clock)
        native_world_count+=native_count
        native_world_max=max(native_world_max,native_max)
        totals["nodes"]+=evidence["source_nodes"]; totals["joints"]+=len(joints)
        totals["typed_zeros"]+=typed_zero; totals["legacy_zeros"]+=legacy_zero; totals["pair_zeros"]+=pair_zero
        assert [(v["projection"],v["view"]) for v in evidence["views"]]==[(p,v) for p in ("orthographic","perspective") for v in VIEWS]
        for projection in ("orthographic","perspective"):
            distinct=set()
            for view in (v for v in evidence["views"] if v["projection"]==projection):
                expected,packed=camera_oracle(joints,view["view"],projection,view["camera"])
                totals["camera_zeros"]+=same_f32(packed,view["gpu_columns"])
                assert len(view["joints"])==len(joints) and all(j["in_frame"] for j in view["joints"])
                close([[j["u"],j["v"],j["depth"]] for j in view["joints"]],expected)
                totals["projections"]+=len(joints)
                stem=f"sample-{i:02}-{projection}-{view['view']}"
                assert view["typed_png"]==stem+"-typed.png" and view["legacy_png"]==stem+"-legacy.png"
                typed=pixels(directory/view["typed_png"]); legacy=pixels(directory/view["legacy_png"])
                assert typed==legacy
                assert fnv(typed)==view["typed_rgba_fnv"] and fnv(legacy)==view["legacy_rgba_fnv"]
                assert sum(a!=0 for a in typed[3::4])==view["foreground"]==view["reference_foreground"]
                assert view["different_pixels"]==view["max_channel_delta"]==0
                image_sha=sha(typed); distinct.add(image_sha); totals["pairs"]+=1
                sha_rows.append({"pair":stem,"rgba_sha256":image_sha,"typed_png_sha256":sha((directory/view["typed_png"]).read_bytes()),"legacy_png_sha256":sha((directory/view["legacy_png"]).read_bytes())})
            assert len(distinct)==6
    assert totals["nodes"]==manifest["source_nodes"]==1046
    assert totals["joints"]==manifest["joint_positions"]==1008
    assert totals["projections"]==12096
    assert totals["pairs"]==manifest["pairs"]==216
    assert totals["pair_zeros"]==manifest["signed_zero_palette"]
    assert manifest["different_pixels"]==manifest["max_channel_delta"]==0
    assert len(list(directory.glob("sample-*.png")))==432
    if native_clock:
        assert native_world_count==manifest["native_generated_world_count"]==1046
        assert abs(native_world_max-manifest["native_source_world_max_delta"])<1e-18
        totals["native_world_count"]=native_world_count
        totals["native_source_world_max_delta"]=native_world_max
    else:
        assert native_world_count==0 and "native_generated_world_count" not in manifest
    with (directory/"independent-readback-sha256.json").open("x") as output: json.dump({"revision":revision,"totals":totals,"pairs":sha_rows},output,indent=2)
    print("D1_INDEPENDENT_RESULT",json.dumps(totals,sort_keys=True))
if __name__=="__main__":
    main()
