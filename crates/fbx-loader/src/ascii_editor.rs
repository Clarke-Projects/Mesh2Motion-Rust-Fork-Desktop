//! Ordinary ASCII source evidence. The pinned bounded syntax DOM is the
//! authority for property types and relationships; offsets below refer to
//! actual source name bytes, never synthetic binary record positions.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use fbx_rs::syntax::{AsciiValue, Document, Property as P};

pub(crate) fn parse(bytes: &[u8]) -> Result<Document<'_>, Error> {
    if bytes.is_empty()
        || bytes.len() > MAX_INPUT
        || !bytes
            .windows(b"FBXHeaderExtension".len())
            .any(|x| x == b"FBXHeaderExtension")
    {
        return Err(Error::UnsupportedBinary);
    }
    let limits = fbx_rs::syntax::Limits {
        max_depth: 64,
        max_nodes: MAX_RECORDS,
        max_properties: 200_000,
        max_array_elements: 1_500_000,
        max_decompressed_bytes: 16 << 20,
        max_string_length: 1 << 20,
        max_allocation: 64 << 20,
    };
    let doc = fbx_rs::syntax::parse(bytes, &limits)
        .map_err(|e| Error::Raw(format!("bounded ASCII syntax: {e:?}")))?;
    if doc
        .nodes
        .iter()
        .filter(|n| n.parent.is_none() && n.name == b"FBXHeaderExtension")
        .count()
        != 1
    {
        return Err(Error::Raw("missing or duplicate ASCII header".into()));
    }
    if !(7100..=7700).contains(&doc.version) {
        return Err(Error::Capability("ASCII FBX 7.1–7.7 required"));
    }
    Ok(doc)
}
fn fail<T>(why: &str) -> Result<T, Error> {
    Err(Error::Raw(why.into()))
}
fn str_value(p: &P<'_>) -> Result<Vec<u8>, Error> {
    let v = match p {
        P::String(s) => s.as_ref(),
        P::AsciiBare(s) => s,
        _ => return fail("expected ASCII source string"),
    };
    if v.len() > 4096 {
        return fail("ASCII source string exceeds audit cap");
    }
    Ok(v.to_vec())
}
pub(crate) fn id(p: &P<'_>) -> Result<SourceId, Error> {
    match p {
        P::I64(v) => Ok(SourceId(*v)),
        P::I32(v) => Ok(SourceId(i64::from(*v))),
        _ => fail("expected ASCII source integer ID"),
    }
}
fn number(p: &P<'_>) -> Result<Scalar, Error> {
    let v = match p {
        P::I64(v) if v.unsigned_abs() <= 1u64 << 53 => Scalar::I64(*v),
        P::I32(v) => Scalar::I32(*v),
        P::F64(v) => Scalar::F64(*v),
        P::AsciiNegativeZero => Scalar::F64((-0.0f64).to_bits()),
        _ => return fail("invalid ASCII numeric scalar"),
    };
    if !v.numeric().is_finite() {
        return fail("nonfinite ASCII scalar");
    }
    Ok(v)
}
pub(crate) fn matrix(p: &P<'_>) -> Result<[u64; 16], Error> {
    let P::AsciiArray(v) = p else {
        return fail("expected ASCII matrix array");
    };
    if v.len() != 16 {
        return fail("ASCII matrix must contain 16 elements");
    }
    let mut bits = [0; 16];
    for (out, v) in bits.iter_mut().zip(v) {
        let n = match v {
            AsciiValue::I64(n) if n.unsigned_abs() <= 1u64 << 53 => *n as f64,
            AsciiValue::F64(n) => f64::from_bits(*n),
            AsciiValue::NegativeZero => -0.,
            _ => return fail("invalid ASCII matrix scalar"),
        };
        if !n.is_finite() {
            return fail("nonfinite ASCII matrix");
        }
        *out = n.to_bits();
    }
    Ok(bits)
}
fn selected(
    p: &[P<'_>],
    offset: usize,
    leaf: bool,
    test: impl FnOnce(&[u8]) -> bool,
) -> Result<Option<Property>, Error> {
    let name = str_value(
        p.first()
            .ok_or_else(|| Error::Raw("missing ASCII P name".into()))?,
    )?;
    if !test(&name) {
        return Ok(None);
    }
    let n = if relevant_settings(&name)
        || matches!(name.as_slice(), b"RotationOrder" | b"InheritType")
        || texture_scalar_property(&name)
    {
        1
    } else {
        3
    };
    if !leaf || p.len() != 4 + n {
        return fail("selected ASCII P record extent");
    }
    let descriptors = [str_value(&p[1])?, str_value(&p[2])?, str_value(&p[3])?];
    let values = p[4..].iter().map(number).collect::<Result<Vec<_>, _>>()?;
    if texture_bool_property(&name) && !matches!(values[0].integer(), Some(0 | 1)) {
        return fail("noncanonical ASCII texture boolean");
    }
    Ok(Some(Property {
        record_offset: offset,
        name,
        descriptors,
        values,
    }))
}
pub(super) fn collect(
    bytes: &[u8],
    doc: &Document<'_>,
    sampler: bool,
) -> Result<(Evidence, BTreeMap<SourceId, Vec<u8>>), Error> {
    let mut evidence = Evidence {
        version: doc.version,
        objects: vec![],
        edges: vec![],
        settings: vec![],
        authored_template_settings: vec![],
        file_texture_template: None,
    };
    // ASCII base64 in the upstream codec is deliberately permissive.
    // Authenticate each Video's exact source bytes before conversion,
    // with an aggregate cap and no filename-based content aliasing.
    let mut contents = BTreeMap::<SourceId, Vec<u8>>::new();
    let mut declared = BTreeSet::<SourceId>::new();
    let mut content_bytes = 0usize;
    let mut ids = BTreeSet::new();
    let mut sections = BTreeSet::new();
    let mut path: Vec<usize> = vec![];
    let mut current = None;
    let mut texture_template = false;
    for (i, node) in doc.nodes.iter().enumerate() {
        while path.last().copied() != node.parent {
            if path.pop().is_none() {
                return fail("ASCII node ancestry");
            }
        }
        let depth = path.len();
        let root = path.first().map(|&j| doc.nodes[j].name);
        let parent = path.last().map(|&j| doc.nodes[j].name);
        let props = &doc.properties[node.properties.clone()];
        let offset = (node.name.as_ptr() as usize)
            .checked_sub(bytes.as_ptr() as usize)
            .filter(|&n| {
                n.checked_add(node.name.len())
                    .is_some_and(|end| end <= bytes.len())
            })
            .ok_or_else(|| Error::Raw("ASCII source name offset".into()))?;
        let leaf = doc.nodes.get(i + 1).is_none_or(|n| n.parent != Some(i));
        if depth == 0
            && matches!(
                node.name,
                b"Objects" | b"Connections" | b"GlobalSettings" | b"Definitions"
            )
            && !sections.insert(node.name)
        {
            return fail("duplicate ASCII source section");
        }
        if sampler && root == Some(b"Definitions") && depth == 2 {
            texture_template = false;
            let par = &doc.nodes[path[1]];
            let pp = &doc.properties[par.properties.clone()];
            if par.name == b"ObjectType"
                && pp.len() == 1
                && str_value(&pp[0])? == b"Texture"
                && node.name == b"PropertyTemplate"
                && props.len() == 1
                && str_value(&props[0])? == b"FbxFileTexture"
            {
                if evidence.file_texture_template.replace(vec![]).is_some() {
                    return fail("duplicate ASCII texture template");
                }
                texture_template = true;
            }
        }
        if depth == 1 && root == Some(b"Objects") {
            if props.len() != 3 {
                return fail("ASCII object identity count");
            }
            let id = id(&props[0])?;
            if id.0 == 0 || !ids.insert(id) {
                return fail("duplicate/reserved ASCII source ID");
            }
            if node.name == b"Video" {
                contents.insert(id, vec![]);
            }
            current = Some(evidence.objects.len());
            evidence.objects.push(Object {
                record_offset: offset,
                id,
                kind: node.name.to_vec(),
                label: str_value(&props[1])?,
                subtype: str_value(&props[2])?,
                matrices: vec![],
                properties: vec![],
                skin_types: vec![],
                link_modes: vec![],
                resource_names: vec![],
                geometry_layers: vec![],
            });
        } else if depth == 1 && root == Some(b"Connections") {
            if !leaf || node.name != b"C" || props.len() < 3 {
                return fail("ASCII connection extent");
            }
            let k = str_value(&props[0])?;
            let kind = match (k.as_slice(), props.len()) {
                (b"OO", 3) => EdgeKind::Object,
                (b"OP", 4) => EdgeKind::Property(str_value(&props[3])?),
                _ => return fail("ASCII connection schema"),
            };
            evidence.edges.push(Edge {
                record_offset: offset,
                kind,
                from: id(&props[1])?,
                to: id(&props[2])?,
            });
        } else if depth == 2 && root == Some(b"Objects") {
            let o = &mut evidence.objects
                [current.ok_or_else(|| Error::Raw("ASCII object context".into()))?];
            if o.kind == b"Geometry"
                && o.subtype == b"Mesh"
                && matches!(
                    node.name,
                    b"LayerElementColor" | b"LayerElementTangent" | b"LayerElementBinormal"
                )
            {
                if props.len() != 1 {
                    return fail("ASCII geometry layer index extent");
                }
                o.geometry_layers
                    .push((node.name.to_vec(), id(&props[0])?.0));
            }

            if o.kind == b"Deformer"
                && o.subtype == b"Cluster"
                && matches!(
                    node.name,
                    b"Transform" | b"TransformLink" | b"TransformAssociateModel"
                )
            {
                if !leaf || props.len() != 1 || o.matrices.iter().any(|m| m.name == node.name) {
                    return fail("duplicate/invalid ASCII cluster matrix");
                }
                o.matrices.push(Matrix {
                    record_offset: offset,
                    name: node.name.to_vec(),
                    f64_bits: matrix(&props[0])?,
                });
            } else if matches!(o.kind.as_slice(), b"Texture" | b"Video")
                && matches!(node.name, b"Filename" | b"FileName" | b"RelativeFilename")
            {
                if !leaf || props.len() != 1 {
                    return fail("ASCII resource filename extent");
                }
                let name = if node.name == b"RelativeFilename" {
                    b"RelativeFilename".as_slice()
                } else {
                    b"Filename".as_slice()
                };
                if o.resource_names.iter().any(|(n, _)| n == name) {
                    return fail("duplicate ASCII resource filename");
                }
                o.resource_names
                    .push((name.to_vec(), str_value(&props[0])?));
            } else if o.kind == b"Video" && node.name == b"Content" {
                if !leaf || !declared.insert(o.id) || props.is_empty() {
                    return fail("duplicate or invalid ASCII Video Content");
                }
                let target = contents
                    .get_mut(&o.id)
                    .ok_or_else(|| Error::Raw("missing ASCII Video identity".into()))?;
                for value in props {
                    let P::String(value) = value else {
                        return fail("ASCII Video Content must be base64 string");
                    };
                    let image = STANDARD
                        .decode(value.as_ref())
                        .map_err(|_| Error::Raw("noncanonical ASCII Video base64".into()))?;
                    content_bytes = content_bytes
                        .checked_add(image.len())
                        .filter(|n| *n <= 8 << 20)
                        .ok_or_else(|| {
                            Error::Raw("ASCII embedded image aggregate budget".into())
                        })?;
                    target.extend(image);
                }
            } else if o.kind == b"Deformer"
                && matches!(node.name, b"SkinningType" | b"Mode" | b"LinkMode")
            {
                if !leaf || props.len() != 1 {
                    return fail("ASCII mode extent");
                }
                let dest = if node.name == b"SkinningType" {
                    &mut o.skin_types
                } else {
                    &mut o.link_modes
                };
                if !dest.is_empty() {
                    return fail("duplicate ASCII mode");
                }
                dest.push(str_value(&props[0])?);
            }
        } else if node.name == b"P" && parent == Some(b"Properties70") {
            if depth == 2 && root == Some(b"GlobalSettings") {
                if let Some(p) = selected(props, offset, leaf, relevant_settings)? {
                    insert_property(&mut evidence.settings, p).map_err(Error::Raw)?;
                }
            } else if depth == 3 && root == Some(b"Objects") {
                let o = &mut evidence.objects
                    [current.ok_or_else(|| Error::Raw("ASCII property context".into()))?];
                let p = if o.kind == b"Model" {
                    selected(props, offset, leaf, relevant_model_property)?
                } else if o.kind == b"Texture" {
                    selected(props, offset, leaf, |n| {
                        matches!(n, b"Translation" | b"Scaling" | b"Rotation")
                            || (sampler && texture_sampler_property(n))
                    })?
                } else {
                    None
                };
                if let Some(p) = p {
                    insert_property(&mut o.properties, p).map_err(Error::Raw)?;
                }
            } else if depth == 4 && root == Some(b"Definitions") {
                if let Some(p) = selected(props, offset, leaf, relevant_model_property)? {
                    evidence.authored_template_settings.push(p);
                }
                if sampler && texture_template && doc.nodes[path[2]].name == b"PropertyTemplate" {
                    if let Some(p) = selected(props, offset, leaf, texture_sampler_property)? {
                        insert_property(
                            evidence.file_texture_template.as_mut().ok_or_else(|| {
                                Error::Raw("ASCII missing texture template".into())
                            })?,
                            p,
                        )
                        .map_err(Error::Raw)?;
                    }
                }
            }
        }
        path.push(i);
    }
    if ![b"Objects".as_slice(), b"Connections", b"GlobalSettings"]
        .iter()
        .all(|n| sections.contains(n))
    {
        return fail("missing ASCII source section");
    }
    Ok((evidence, contents))
}

/// Convert only selected ASCII material resource records to equivalent
/// binary property records for the existing source-preserving writer. The
/// ASCII parser supplies values, not a fictional original binary type.
fn raw_string_bytes(v: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
    let len =
        u32::try_from(v.len()).map_err(|_| Error::Capability("ASCII material string extent"))?;
    out.push(b'S');
    out.extend(len.to_le_bytes());
    out.extend(v);
    Ok(())
}
fn material_object_label(v: &[u8]) -> Result<Vec<u8>, Error> {
    let Some(i) = v.windows(2).position(|w| w == b"::") else {
        return fail("ASCII material resource name lacks class prefix");
    };
    let (class, name) = (&v[..i], &v[i + 2..]);
    if !matches!(
        class,
        b"Material" | b"Texture" | b"Video" | b"LayeredTexture"
    ) || name.is_empty()
        || name.contains(&0)
    {
        return fail("ASCII material resource name class");
    }
    let mut out = name.to_vec();
    out.extend(b"\0\x01");
    out.extend(class);
    Ok(out)
}
fn raw_material_scalar(p: &P<'_>, out: &mut Vec<u8>) -> Result<MaterialValue, Error> {
    match p {
        P::String(_) | P::AsciiBare(_) => {
            let v = str_value(p)?;
            raw_string_bytes(&v, out)?;
            Ok(MaterialValue::Text(v))
        }
        P::I32(v) => {
            out.push(b'I');
            out.extend(v.to_le_bytes());
            Ok(MaterialValue::Number(f64::from(*v)))
        }
        P::I64(v) if v.unsigned_abs() <= 1u64 << 53 => {
            if let Ok(i) = i32::try_from(*v) {
                out.push(b'I');
                out.extend(i.to_le_bytes());
            } else {
                out.push(b'L');
                out.extend(v.to_le_bytes());
            }
            Ok(MaterialValue::Number(*v as f64))
        }
        P::F64(bits) if f64::from_bits(*bits).is_finite() => {
            out.push(b'D');
            out.extend(bits.to_le_bytes());
            Ok(MaterialValue::Number(f64::from_bits(*bits)))
        }
        P::AsciiNegativeZero => {
            out.push(b'D');
            out.extend((-0.0f64).to_le_bytes());
            Ok(MaterialValue::Number(-0.))
        }
        _ => fail("unsupported ASCII authored material scalar"),
    }
}
fn authored_ascii_p70(props: &[P<'_>]) -> Result<(Vec<u8>, AuthoredMaterialProperty), Error> {
    if !(5..=8).contains(&props.len()) {
        return fail("ASCII authored P70 extent");
    }
    let mut raw = Vec::new();
    let name = str_value(&props[0])?;
    raw_string_bytes(&name, &mut raw)?;
    let descriptors = [
        str_value(&props[1])?,
        str_value(&props[2])?,
        str_value(&props[3])?,
    ];
    for d in &descriptors {
        raw_string_bytes(d, &mut raw)?;
    }
    let values = props[4..]
        .iter()
        .map(|p| raw_material_scalar(p, &mut raw))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        name,
        AuthoredMaterialProperty {
            raw_props: raw,
            count: props.len() as u32,
            descriptors,
            values,
        },
    ))
}
fn raw_layer_array(name: &[u8], p: &P<'_>) -> Result<Vec<u8>, Error> {
    let P::AsciiArray(v) = p else {
        return fail("ASCII authored layer array");
    };
    let mut data = Vec::new();
    if name == b"BlendModes" {
        for x in v {
            let AsciiValue::I64(n) = x else {
                return fail("ASCII blend mode integer");
            };
            let n = i32::try_from(*n).map_err(|_| Error::Capability("ASCII layer mode extent"))?;
            data.extend(n.to_le_bytes());
        }
    } else {
        for x in v {
            let a = match x {
                AsciiValue::I64(n) if n.unsigned_abs() <= 1u64 << 53 => *n as f64,
                AsciiValue::F64(n) => f64::from_bits(*n),
                AsciiValue::NegativeZero => -0.,
                _ => return fail("ASCII layer alpha number"),
            };
            if !a.is_finite() {
                return fail("ASCII layer alpha finite");
            }
            data.extend(a.to_le_bytes());
        }
    }
    let n = u32::try_from(v.len()).map_err(|_| Error::Capability("ASCII layer array extent"))?;
    let sz = u32::try_from(data.len()).map_err(|_| Error::Capability("ASCII layer array bytes"))?;
    let mut out = vec![if name == b"BlendModes" { b'i' } else { b'd' }];
    out.extend(n.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(sz.to_le_bytes());
    out.extend(data);
    Ok(out)
}
pub(super) fn authored_named_material_objects(
    input: &[u8],
) -> Result<NamedAuthoredMaterialObjects, Error> {
    let doc = parse(input)?;
    let mut objects = BTreeMap::new();
    let mut path = Vec::<usize>::new();
    let mut selected = None::<(Vec<u8>, i64)>;
    let mut content_total = 0usize;
    for (i, node) in doc.nodes.iter().enumerate() {
        while path.last().copied() != node.parent {
            if path.pop().is_none() {
                return fail("ASCII material object ancestry");
            }
        }
        let root = path.first().map(|&i| doc.nodes[i].name);
        let parent = path.last().map(|&i| doc.nodes[i].name);
        let depth = path.len();
        let props = &doc.properties[node.properties.clone()];
        let leaf = doc.nodes.get(i + 1).is_none_or(|n| n.parent != Some(i));
        if depth <= 1 {
            selected = None;
        }
        if depth == 1
            && root == Some(b"Objects")
            && matches!(
                node.name,
                b"Material" | b"Texture" | b"Video" | b"LayeredTexture"
            )
        {
            if props.len() != 3 {
                return fail("ASCII material object extent");
            }
            let source_id = id(&props[0])?.0;
            let label = material_object_label(&str_value(&props[1])?)?;
            let subtype = str_value(&props[2])?;
            let mut direct_strings = Vec::new();
            raw_string_bytes(&label, &mut direct_strings)?;
            raw_string_bytes(&subtype, &mut direct_strings)?;
            let key = (node.name.to_vec(), source_id);
            let obj = AuthoredMaterialObject {
                label,
                subtype,
                direct_strings,
                leaves: BTreeMap::new(),
                has_p70: false,
                properties: BTreeMap::new(),
                names: BTreeMap::new(),
            };
            if objects.insert(key.clone(), obj).is_some() {
                return fail("duplicate ASCII authored material source ID");
            }
            selected = Some(key);
        } else if let Some(key) = &selected {
            let out = objects
                .get_mut(key)
                .ok_or(Error::Capability("ASCII authored material object missing"))?;
            if depth == 2 && node.name == b"Properties70" {
                if !props.is_empty() || out.has_p70 {
                    return fail("ASCII authored P70 container");
                }
                out.has_p70 = true;
            } else if depth == 3 && parent == Some(b"Properties70") && node.name == b"P" {
                if !leaf || out.properties.len() >= 256 {
                    return fail("ASCII authored P70 leaf");
                }
                let (name, p) = authored_ascii_p70(props)?;
                if out.properties.insert(name, p).is_some() {
                    return fail("duplicate ASCII authored property");
                }
            } else if depth == 2 && leaf {
                let name = node.name;
                let kind = key.0.as_slice();
                let mut raw = Vec::new();
                if kind == b"Video" && name == b"Content" {
                    let mut data = Vec::new();
                    for prop in props {
                        let P::String(v) = prop else {
                            return fail("ASCII material Video content type");
                        };
                        let decoded = STANDARD.decode(v.as_ref()).map_err(|_| {
                            Error::Capability("ASCII material Video strict content")
                        })?;
                        if STANDARD.encode(&decoded).as_bytes() != v.as_ref() {
                            return fail("ASCII material Video content not canonical");
                        }
                        data.extend(decoded);
                        if data.len() > 8 << 20 {
                            return fail("ASCII authored Video content budget");
                        }
                    }
                    content_total = content_total
                        .checked_add(data.len())
                        .ok_or(Error::Capability("ASCII material content total"))?;
                    if data.is_empty() || content_total > 8 << 20 {
                        return fail("ASCII authored Video content total budget");
                    }
                    raw.push(b'R');
                    raw.extend((data.len() as u32).to_le_bytes());
                    raw.extend(data);
                } else if kind == b"LayeredTexture" && matches!(name, b"BlendModes" | b"Alphas") {
                    if props.len() != 1 {
                        return fail("ASCII material layer array extent");
                    }
                    raw = raw_layer_array(name, &props[0])?;
                } else if matches!(
                    (kind, name),
                    (b"Material", b"ShadingModel")
                        | (
                            b"Texture",
                            b"Type" | b"TextureName" | b"Media" | b"FileName" | b"RelativeFilename"
                        )
                        | (b"Video", b"Type" | b"Filename" | b"RelativeFilename")
                ) {
                    if props.len() != 1 {
                        return fail("ASCII material metadata extent");
                    }
                    let mut v = str_value(&props[0])?;
                    if matches!(name, b"TextureName" | b"Media") {
                        v = material_object_label(&v)?;
                    }
                    raw_string_bytes(&v, &mut raw)?;
                    if out.names.insert(name.to_vec(), v).is_some() {
                        return fail("duplicate ASCII material metadata");
                    }
                } else if matches!(
                    (kind, name),
                    (b"Material" | b"Texture", b"Version")
                        | (b"Material", b"MultiLayer")
                        | (b"Video", b"UseMipMap")
                ) {
                    if props.len() != 1 {
                        return fail("ASCII material scalar extent");
                    }
                    raw_material_scalar(&props[0], &mut raw)?;
                } else {
                    return fail("unrepresented ASCII material resource child");
                }
                let name = std::str::from_utf8(name)
                    .map_err(|_| Error::Capability("ASCII material leaf name"))?
                    .to_owned();
                if out.leaves.insert(name, raw).is_some() {
                    return fail("duplicate ASCII material leaf");
                }
            } else {
                return fail("unrepresented ASCII material child nesting");
            }
        }
        path.push(i);
    }
    let has = |k: &[u8]| objects.keys().any(|(kind, _)| kind == k);
    if !has(b"Material") || has(b"Texture") != has(b"Video") {
        return fail("ASCII authored material resource inventory");
    }
    Ok(objects)
}
pub(super) fn authored_file_texture_template(
    input: &[u8],
) -> Result<AuthoredFileTextureTemplate, Error> {
    let doc = parse(input)?;
    let mut result = None::<AuthoredFileTextureTemplate>;
    for (i, node) in doc.nodes.iter().enumerate() {
        if node.name != b"PropertyTemplate" {
            continue;
        }
        let Some(p) = node.parent else { continue };
        let parent = &doc.nodes[p];
        let Some(g) = parent.parent else { continue };
        if doc.nodes[g].name != b"Definitions" || parent.name != b"ObjectType" {
            continue;
        }
        let pp = &doc.properties[parent.properties.clone()];
        let props = &doc.properties[node.properties.clone()];
        if pp.len() != 1
            || props.len() != 1
            || str_value(&pp[0])? != b"Texture"
            || str_value(&props[0])? != b"FbxFileTexture"
        {
            continue;
        }
        if result.is_some() {
            return fail("duplicate ASCII file texture template");
        }
        let mut label = Vec::new();
        raw_string_bytes(b"FbxFileTexture", &mut label)?;
        let mut out = AuthoredFileTextureTemplate {
            label,
            entries: vec![],
        };
        let children = doc
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent == Some(i))
            .collect::<Vec<_>>();
        let [(pi, container)] = children.as_slice() else {
            return fail("ASCII file texture template children");
        };
        if container.name != b"Properties70" || !container.properties.is_empty() {
            return fail("ASCII file texture template container");
        }
        for v in doc.nodes.iter().filter(|n| n.parent == Some(*pi)) {
            if v.name != b"P" || out.entries.len() >= 256 {
                return fail("ASCII file texture template entry");
            }
            let (_, p) = authored_ascii_p70(&doc.properties[v.properties.clone()])?;
            out.entries.push((p.count, p.raw_props));
        }
        result = Some(out);
    }
    result
        .filter(|t| !t.entries.is_empty())
        .ok_or(Error::Capability(
            "missing authored ASCII file texture template",
        ))
}
