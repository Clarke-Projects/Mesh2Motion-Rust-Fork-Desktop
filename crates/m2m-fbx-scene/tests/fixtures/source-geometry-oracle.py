"""Independent raw exact positions/normals plus coordinate profile evidence."""
import pathlib
import struct
import sys
from importlib.util import module_from_spec, spec_from_file_location

spec=spec_from_file_location("uv",pathlib.Path(__file__).with_name("source-uv-oracle.py"))
assert spec is not None and spec.loader is not None
uv=module_from_spec(spec);spec.loader.exec_module(uv)
graph=uv.graph

def generate(root,reports):
    print("// Generated from exact FBX bytes by tests/fixtures/source-geometry-oracle.py.")
    print("const RAW_GEOMETRY_PROFILES: &[RawGeometryProfile] = &[")
    for name,sha in uv.material.PINNED:
        path=root/name
        if not path.exists():path=reports/name
        data,obj,_=uv.material.read(path,sha)
        d=graph.parse(data)
        settings=uv.properties(graph.section(d,b"GlobalSettings"))
        # Explicit source axis properties, raw current unit (not original author).
        def setting(name,tag,fmt,settings=settings):
            off,v=settings[name];assert len(v)==1 and v[0][0]==tag
            return off,struct.unpack(fmt,v[0][1])[0]
        axes=[setting(n,b"I","<i") for n in (b"CoordAxis",b"CoordAxisSign",b"UpAxis",b"UpAxisSign",b"FrontAxis",b"FrontAxisSign")]
        assert [x[1] for x in axes]==[0,1,1,1,2,1]
        unit=setting(b"UnitScaleFactor",b"D","<Q")
        factor=struct.unpack("<d",struct.pack("<Q",unit[1]))[0]
        assert factor==(1.0 if name=="fixture-material-variants.fbx" else 100.0)
        tm=setting(b"TimeMode",b"I","<i")
        frame=setting(b"CustomFrameRate",b"D","<Q")
        [geo]=[i for i,v in obj.items() if v[0]==b"Geometry" and v[2]==b"Mesh"]
        [model]=[i for i,v in obj.items() if v[0]==b"Model"]
        model_props=uv.properties(obj[model][3])
        # These exact files omit own geometric attachment properties; actual
        # converted attachment is separately checked identity, never inferred.
        assert not any(n in model_props for n in (b"GeometricTranslation",b"GeometricRotation",b"GeometricScaling"))
        ch=obj[geo][3]
        assert all(n in (b"LayerElementNormal",b"LayerElementUV",b"LayerElementMaterial") for n,_,_,_ in ch if n.startswith(b"LayerElement"))
        pos=uv.off(ch,b"Vertices")
        points=uv.array(data,pos,b"d","Q")
        [(normal,nr)]=[(c,o) for n,_,c,o in ch if n==b"LayerElementNormal"]
        mo,mapping=uv.field(normal,b"MappingInformationType",b"S")
        ro,reference=uv.field(normal,b"ReferenceInformationType",b"S")
        assert mapping==b"ByPolygonVertex" and reference==b"IndexToDirect"
        no,io=uv.off(normal,b"Normals"),uv.off(normal,b"NormalsIndex")
        normals=uv.array(data,no,b"d","Q");indices=uv.array(data,io,b"i","i")
        assert len(points)%3==0 and len(normals)%3==0
        rs=lambda x:str(x).replace("(","(").replace(")",")")
        print(f'    RawGeometryProfile {{ name: "{name}", model: {model}, geometry: {geo}, axes: {rs(axes)}, unit_factor: {rs(unit)}, time_mode: {rs(tm)}, custom_rate: {rs(frame)}, position_offset: {pos}, position_bits: &{points}, normal_record: {nr}, normal_mapping_offset: {mo}, normal_reference_offset: {ro}, normal_value_offset: {no}, normal_index_offset: {io}, normal_bits: &{normals}, normal_indices: &{indices} }},')
    print("];")

if __name__=="__main__":
    generate(pathlib.Path(sys.argv[1]),pathlib.Path(sys.argv[2]))
