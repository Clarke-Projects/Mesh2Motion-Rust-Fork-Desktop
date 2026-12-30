"""Independent numeric world comparison for newly authored Blender FBXs."""
import json,sys,math
from pathlib import Path
p=Path(sys.argv[1])
oracle=json.loads((p/"blender-receipts.json").read_text())
def transform(a,v,translation=True):
    return [sum(a[k*3+r]*v[k] for k in range(3))+(a[9+r] if translation else 0) for r in range(3)]
def compose(a,b):
    return [sum(a[k*3+r]*b[c*3+k] for k in range(3)) for c in range(3) for r in range(3)]+transform(a,b[9:12])
def blender(v):return [v[0],-v[2],v[1]]
def norm(a,v):
    # Cofactor columns are inverse-transpose times determinant; signs matter.
    u,w,z=a[:3],a[3:6],a[6:9]
    def cross(x,y):return [x[1]*y[2]-x[2]*y[1],x[2]*y[0]-x[0]*y[2],x[0]*y[1]-x[1]*y[0]]
    cof=cross(w,z)+cross(z,u)+cross(u,w)
    det=sum(x*y for x,y in zip(u,cof[:3]))
    w=[x/det for x in transform(cof+[0,0,0],v,False)]
    length=math.sqrt(sum(x*x for x in w))
    return blender([x/length for x in w])
def close(x,y):return all(abs(a-b)<=1e-4*max(1,abs(a),abs(b)) for a,b in zip(x,y))
passed=0
for label,o in oracle.items():
    path=p/(label+".json")
    if not path.exists() or path.stat().st_size==0:
        print("REFUSED",label,(p/(label+".error")).read_text().strip())
        continue
    dto=json.loads(path.read_text())
    assert dto["source_sha256"]==o["sha256"]
    nodes=dto["nodes"]
    assert len(nodes)==len(o["meshes"]), (label,'node count',len(nodes))
    assert len(dto["meshes"])==1,(label,'shared geometry lost')
    for n,real in zip(sorted(nodes,key=lambda n:n["name"]),o["meshes"]):
        assert n["name"]==real["name"],(label,n["name"],real["name"])
        parent=nodes[n["parent"]]["name"] if n["parent"] is not None else None
        assert parent==real["parent"],(label,'parent',parent,real["parent"])
        m=n["local"]; parent_id=n["parent"]
        while parent_id is not None:
            parent=nodes[parent_id];m=compose(parent["local"],m);parent_id=parent["parent"]
        m=compose(m,n["geometry_to_node"])
        actual=[]
        for prim in dto["meshes"][n["mesh"]]["primitives"]:
            [uv]=prim["uvs"];assert uv["name"]==real["uv"]
            for pos,normal,tex in zip(prim["positions"],prim["normals"],uv["values"]):
                actual.append(blender(transform(m,pos))+norm(m,normal)+tex)
        unmatched=real["corners"][:]
        assert len(actual)==len(unmatched),(label,'corner count',len(actual),len(unmatched))
        for row in actual:
            matches=[i for i,w in enumerate(unmatched) if close(row,w)]
            assert matches,(label,n["name"],row,unmatched)
            unmatched.pop(matches[0])
        assert not unmatched
    print("PASS independent generic",label,len(nodes),"mesh nodes",sum(len(m["corners"]) for m in o["meshes"]),"world corners")
    passed+=1
assert passed>=1,"no new independent generic fixture admitted"
print("PASS",passed,"independent generic FBX profiles")
