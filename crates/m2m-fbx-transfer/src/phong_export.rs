//! New ordinary static Phong FBX export from an immutable canonical scene.
//! Stable primitive material and UV assignments, contained image identity and
//! wrap modes survive. No replay of source object IDs or filenames.
use crate::flat_export::{
    checked_transform, color_set_layout, f32_values, new_export_color_set,
    new_export_tangent_frame, push_export_color, push_export_tangent, CanonicalFbxPreset,
    FlatExportError,
};
use m2m_scene::{
    Affine64, AlphaMode, ColorSpace, ImageMime, MaterialModel, TextureRole, ValidatedScene, Wrap,
};
use mesh2motion_rust_fork_desktop_fbx::{
    export::{
        self, ExportMap, ExportMapTexture, ExportMaterial, ExportMesh, ExportScene, ExportTexture,
        ExportUvSet,
    },
    SourceMetadata,
};
use std::collections::{BTreeMap, BTreeSet};
fn refuse<T>(why: &'static str) -> Result<T, FlatExportError> {
    Err(FlatExportError::Unsupported(why))
}
fn map(name: &str, value: [f64; 4], components: u8, texture: Option<usize>) -> ExportMap {
    ExportMap {
        name: name.into(),
        value,
        value_int: 0,
        components,
        has_value: true,
        texture,
        texture_enabled: texture.is_some(),
    }
}
fn rgb(name: &str, v: [f64; 3], texture: Option<usize>) -> ExportMap {
    map(name, [v[0], v[1], v[2], 0.], 3, texture)
}
fn factor(name: &str, v: f64) -> ExportMap {
    map(name, [v, 0., 0., 0.], 1, None)
}
fn wrap(w: Wrap) -> Result<i64, FlatExportError> {
    match w {
        Wrap::Repeat => Ok(0),
        Wrap::Clamp => Ok(1),
        Wrap::Mirror => refuse("mirror sampler unsupported"),
    }
}
pub fn plan_phong_export(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<ExportScene, FlatExportError> {
    let s = scene.scene();
    if s.roots.len() != 1
        || !s.skins.is_empty()
        || !s.bindings.is_empty()
        || !s.clips.is_empty()
        || s.materials.is_empty()
    {
        return refuse("ordinary static Phong scope only");
    }
    if [
        s.nodes.len(),
        s.meshes.len(),
        s.materials.len(),
        s.textures.len(),
        s.images.len(),
        s.samplers.len(),
    ]
    .into_iter()
    .any(|n| n > 4096)
    {
        return Err(FlatExportError::ResourceLimit);
    }
    let mut budget = 0usize;
    let mut meshes = Vec::new();
    let mut used_meshes = BTreeSet::new();
    let mut used_materials = BTreeSet::new();
    let mut bindings = BTreeMap::<usize, String>::new();
    for node in &s.nodes {
        let Some(i) = &node.instance else {
            return refuse("nonmesh node");
        };
        if node.parent.is_some()
            || i.geometry_to_node != Affine64::IDENTITY
            || i.morph_weights.is_some()
            || !used_meshes.insert(i.mesh)
        {
            return refuse("mesh hierarchy or instancing");
        }
        let m = &s.meshes[i.mesh.index()];
        if m.default_morph_weights.is_some() || !m.morph_slots.is_empty() || m.primitives.is_empty()
        {
            return refuse("unsupported mesh attributes");
        }
        let first = &s.primitives[m.primitives[0].index()];
        let uv_layout = first
            .uv_sets
            .iter()
            .map(|u| (u.set, u.name.clone()))
            .collect::<Vec<_>>();
        let mut names = BTreeSet::new();
        if uv_layout.iter().enumerate().any(|(i, (set, name))| {
            i != usize::from(*set) || name.is_empty() || !names.insert(name)
        }) {
            return refuse("ambiguous UV inventory");
        }
        let mut uv_sets = uv_layout
            .iter()
            .map(|(_, n)| ExportUvSet {
                name: n.clone(),
                uvs: vec![],
            })
            .collect::<Vec<_>>();
        let mut color_set = new_export_color_set(first)?;
        let mut tangent_frame = new_export_tangent_frame(first)?;
        let mut corners = Vec::new();
        let mut normals = Vec::new();
        let mut slots = Vec::new();
        let mut face_slots = Vec::new();
        for p_id in &m.primitives {
            let p = &s.primitives[p_id.index()];
            let source_colors = color_set_layout(p)?;
            if p.corner_normals.is_some() != first.corner_normals.is_some()
                || !p.morph_targets.is_empty()
                || p.uv_sets
                    .iter()
                    .map(|u| (u.set, u.name.clone()))
                    .collect::<Vec<_>>()
                    != uv_layout
            {
                return refuse("inconsistent primitive attribute layout");
            }
            let mid = p
                .material
                .ok_or(FlatExportError::Unsupported(
                    "materialless primitive in material scope",
                ))?
                .index();
            used_materials.insert(mid);
            let material = &s.materials[mid];
            for t in &material.textures {
                let name = uv_layout
                    .iter()
                    .find(|(set, _)| *set == t.uv_set)
                    .ok_or(FlatExportError::Unsupported("missing UV set"))?
                    .1
                    .clone();
                if bindings
                    .insert(t.texture.index(), name.clone())
                    .is_some_and(|prev| prev != name)
                {
                    return refuse("shared texture ambiguous UV name");
                }
            }
            let slot = if let Some(pos) = slots.iter().position(|&x| x == mid) {
                pos
            } else {
                slots.push(mid);
                slots.len() - 1
            };
            let count = p
                .triangles
                .len()
                .checked_mul(3)
                .ok_or(FlatExportError::ResourceLimit)?;
            budget = budget
                .checked_add(count)
                .filter(|n| *n <= 250_000)
                .ok_or(FlatExportError::ResourceLimit)?;
            for tri in &p.triangles {
                face_slots.push(slot as u32);
                for &c in tri {
                    let c = c as usize;
                    push_export_color(&mut color_set, source_colors, c)?;
                    push_export_tangent(&mut tangent_frame, p, c)?;
                    corners.push(f32_values(p.positions[p.corner_to_position[c] as usize])?);
                    if let Some(n) = &p.corner_normals {
                        normals.push(f32_values(n[c])?)
                    }
                    for (dst, src) in uv_sets.iter_mut().zip(&p.uv_sets) {
                        dst.uvs.push(f32_values(src.corners[c])?)
                    }
                }
            }
        }
        meshes.push(ExportMesh {
            name: node.name.clone(),
            parent: None,
            corners,
            corner_normals: normals,
            color_set,
            tangent_frame,
            uv_sets,
            clusters: vec![],
            node_transform: checked_transform(node.local)?,
            materials: slots,
            face_material: face_slots,
        });
    }
    if used_meshes.len() != s.meshes.len()
        || used_materials.len() != s.materials.len()
        || bindings.len() != s.textures.len()
    {
        return refuse("unattached mesh/material/texture");
    }
    let mut materials = Vec::new();
    for m in &s.materials {
        let MaterialModel::Phong {
            diffuse,
            specular,
            shininess,
            emissive,
        } = &m.model
        else {
            return refuse("unsupported material model");
        };
        if m.alpha != AlphaMode::Opaque
            || diffuse[3] != 1.
            || !m.double_sided
            || m.gltf.is_some()
            || m.textures.len() > 1
        {
            return refuse("unsupported alpha/culling/material extensions");
        }
        let texture = if let Some(t) = m.textures.first() {
            if t.role != TextureRole::BaseColor
                || t.color_space != ColorSpace::Srgb
                || t.offset != [0., 0.]
                || t.scale != [1., 1.]
                || t.rotation != 0.
                || diffuse[..3] != [1.; 3]
            {
                return refuse("unsupported diffuse texture transform or tint");
            }
            Some(t.texture.index())
        } else {
            None
        };
        let maps = vec![
            rgb(
                "diffuse_color",
                [diffuse[0], diffuse[1], diffuse[2]],
                texture,
            ),
            factor("diffuse_factor", 1.),
            rgb("specular_color", *specular, None),
            factor("specular_factor", 1.),
            factor("specular_exponent", *shininess),
            rgb("emission_color", *emissive, None),
            factor("emission_factor", 1.),
            factor("ambient_factor", 0.),
            factor("transparency_factor", 0.),
            factor("bump_factor", 0.),
        ];
        materials.push(ExportMaterial {
            name: m.name.clone(),
            shading_model: "Phong".into(),
            maps,
            textures: texture
                .into_iter()
                .map(|i| ExportMapTexture {
                    material_prop: "DiffuseColor".into(),
                    texture: i,
                })
                .collect(),
        });
    }
    let mut images = BTreeSet::new();
    let mut samplers = BTreeSet::new();
    let mut textures = Vec::new();
    let mut bytes = 0usize;
    for (i, t) in s.textures.iter().enumerate() {
        let image = &s.images[t.image.index()];
        if image.encoded.is_empty() {
            return refuse("missing embedded image bytes");
        }
        bytes = bytes
            .checked_add(image.encoded.len())
            .filter(|n| *n <= 8 * 1024 * 1024)
            .ok_or(FlatExportError::ResourceLimit)?;
        images.insert(t.image);
        let sid = t
            .sampler
            .ok_or(FlatExportError::Unsupported("missing authored sampler"))?;
        samplers.insert(sid);
        let sampler = &s.samplers[sid.index()];
        if sampler.mag.is_some() || sampler.min.is_some() {
            return refuse("explicit filtering not represented by writer");
        }
        let ext = match image.mime {
            ImageMime::Png => "png",
            ImageMime::Jpeg => "jpg",
        };
        let filename = format!("m2m-image-{}.{}", t.image.index(), ext);
        textures.push(ExportTexture {
            name: t.name.clone(),
            filename: filename.clone(),
            relative_filename: filename.clone(),
            content: image.encoded.clone(),
            uv_set: bindings[&i].clone(),
            wrap: [wrap(sampler.wrap_u)?, wrap(sampler.wrap_v)?],
            video_name: Some(image.name.clone()),
            video_id: Some(t.image.index() as i64 + 1),
            video_edge_count: 1,
            video_filename: Some(filename.clone()),
            video_relative_filename: Some(filename),
            mapping: None,
            layered: false,
            layered_layers: vec![],
            layered_raw_modes: None,
            layered_raw_alphas: None,
        });
    }
    if images.len() != s.images.len() || samplers.len() != s.samplers.len() {
        return refuse("unattached image/sampler");
    }
    let metadata = match preset {
        CanonicalFbxPreset::MetresYUp24DefaultMaterial => SourceMetadata {
            unit_scale_factor: 100.,
            ..SourceMetadata::reference_defaults()
        },
    };
    Ok(ExportScene {
        bones: vec![],
        ancestors: vec![],
        meshes,
        materials,
        textures,
        pose_gaps: vec![],
        clips: vec![],
        source_metadata: Some(metadata),
    })
}
pub fn encode_phong_export(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, FlatExportError> {
    export::export(&plan_phong_export(scene, preset)?).map_err(FlatExportError::Codec)
}
#[cfg(test)]
mod tests {
    use super::*;
    use m2m_fbx_scene::{phong_scene, uv_graph::KnownUvFixture};
    use m2m_scene::Limits;
    use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
    const PRESET: CanonicalFbxPreset = CanonicalFbxPreset::MetresYUp24DefaultMaterial;
    #[test]
    fn actual_edited_material_and_image_roundtrip() {
        for (f, name) in [
            (KnownUvFixture::Independent, "independent"),
            (KnownUvFixture::Sampling, "sampling"),
        ] {
            let original =
                phong_scene::project_known_phong(f, f.bytes(), &Limits::default()).unwrap();
            let mut s = original.validated().scene().clone();
            let m = s
                .materials
                .iter_mut()
                .find(|m| m.name == "PlainBlue")
                .unwrap();
            let MaterialModel::Phong {
                ref mut diffuse, ..
            } = m.model
            else {
                panic!()
            };
            diffuse[0] += 0.125;
            let v = s.validate(&Limits::default()).unwrap();
            let plan = plan_phong_export(&v, PRESET).unwrap();
            assert_eq!(plan.meshes[0].face_material, vec![0, 1]);
            assert_eq!(plan.meshes[0].uv_sets[0].name, "PanelUV");
            let bytes = encode_phong_export(&v, PRESET).unwrap();
            assert_ne!(bytes, f.bytes());
            let d = editor_raw::acquire(&bytes).unwrap();
            let got = d
                .scene
                .materials()
                .iter()
                .find(|m| m.name() == "PlainBlue")
                .unwrap()
                .fbx_map("diffuse_color")
                .unwrap()
                .value;
            assert_eq!(got[0], 0.03999999910593033 + 0.125);
            assert_eq!(d.scene.textures().len(), 1);
            assert_eq!(d.scene.textures()[0].content(), v.scene().images[0].encoded);
            assert_eq!(d.scene.textures()[0].wrap(), plan.textures[0].wrap);
            assert_eq!(d.scene.textures()[0].uv_set(), "PanelUV");
            if let Some(dir) = std::env::var_os("M2M_FBX_PHONG_EXPORT_RECEIPTS") {
                std::fs::write(
                    std::path::PathBuf::from(dir).join(format!("{name}.fbx")),
                    bytes,
                )
                .unwrap();
            }
        }
    }
    #[test]
    fn explicit_texture_tint_is_refused() {
        let f = KnownUvFixture::Independent;
        let original = phong_scene::project_known_phong(f, f.bytes(), &Limits::default()).unwrap();
        let mut s = original.validated().scene().clone();
        let m = s
            .materials
            .iter_mut()
            .find(|m| !m.textures.is_empty())
            .unwrap();
        let MaterialModel::Phong {
            ref mut diffuse, ..
        } = m.model
        else {
            panic!()
        };
        diffuse[0] = 0.5;
        let v = s.validate(&Limits::default()).unwrap();
        assert!(plan_phong_export(&v, PRESET).is_err());
    }
}
