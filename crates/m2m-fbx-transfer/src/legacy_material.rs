//! Original normal FBX exporter's material conversion from observation.
use serde::{Deserialize, Serialize};
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialObservation {
    pub color: Option<[f64; 3]>,
    pub emissive: Option<[f64; 3]>,
    pub emissive_intensity: Option<f64>,
    pub metalness: Option<f64>,
    pub roughness: Option<f64>,
    pub opacity: Option<f64>,
    pub normal_scale_x: Option<f64>,
    pub phong: bool,
    #[serde(default)]
    pub lambert: bool,
    #[serde(default)]
    pub bump_scale: Option<f64>,
    pub shininess: Option<f64>,
    pub specular_r: Option<f64>,
}
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LegacyMaterialProperties {
    pub diffuse_color: [f64; 3],
    pub diffuse_factor: f64,
    pub emissive_color: [f64; 3],
    pub emissive_factor: f64,
    pub ambient_color: [f64; 3],
    pub ambient_factor: f64,
    pub transparent_color: [f64; 3],
    pub transparency_factor: f64,
    pub opacity: f64,
    pub normal_map: [f64; 3],
    pub bump_factor: f64,
    pub specular_color: [f64; 3],
    pub specular_factor: f64,
    pub shininess: f64,
    pub shininess_exponent: f64,
    pub reflection_color: [f64; 3],
    pub reflection_factor: f64,
}
pub fn legacy_material_properties(
    m: &MaterialObservation,
) -> Result<LegacyMaterialProperties, &'static str> {
    let base = m.color.unwrap_or([0.8; 3]);
    let emissive = m.emissive.unwrap_or([0.; 3]);
    let emission = m.emissive_intensity.unwrap_or(1.);
    let metal = m.metalness.unwrap_or(0.);
    let alpha = m.opacity.unwrap_or(1.);
    let bump = if m.lambert {
        m.bump_scale.unwrap_or(1.)
    } else {
        m.normal_scale_x.unwrap_or(1.)
    };
    if m.lambert && m.phong {
        return Err("conflicting source shading model");
    }
    let mut rough = m.roughness.unwrap_or(0.5);
    let mut spec = 0.5;
    if m.lambert {
        // Lambert has no direct specular. Preserve the observed linear
        // diffuse color by converting back to authored FBX sRGB below.
        rough = 1.;
        spec = 0.;
    } else if m.phong {
        let shine = m.shininess.unwrap_or(30.);
        if !shine.is_finite() {
            return Err("nonfinite shininess");
        }
        rough = (1. - shine.max(0.).sqrt() / 10.).max(0.);
        spec = m.specular_r.unwrap_or(spec);
    }
    if base
        .iter()
        .chain(&emissive)
        .chain([&emission, &metal, &alpha, &bump, &rough, &spec])
        .any(|v| !v.is_finite())
    {
        return Err("nonfinite material field");
    }
    let base = if m.lambert {
        base.map(|v| {
            if v < 0.0031308 {
                v * 12.92
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            }
        })
    } else {
        base
    };
    let transparent = if alpha < 1e-5 || alpha > 1. - 1e-5 {
        [1. - alpha; 3]
    } else {
        base
    };
    let shin = (1. - rough) * 10.;
    let shin = shin * shin;
    if !shin.is_finite() {
        return Err("nonfinite derived shininess");
    }
    Ok(LegacyMaterialProperties {
        diffuse_color: base,
        diffuse_factor: 1.,
        emissive_color: emissive,
        emissive_factor: emission,
        ambient_color: [0.; 3],
        ambient_factor: 0.,
        transparent_color: transparent,
        transparency_factor: 1. - alpha,
        opacity: alpha,
        normal_map: [0.; 3],
        bump_factor: bump,
        specular_color: base,
        specular_factor: spec / 2.,
        shininess: shin,
        shininess_exponent: shin,
        reflection_color: base,
        reflection_factor: metal,
    })
}
/// Bridge the exact legacy material policy into the real FBX writer. Values
/// are explicitly present, including alpha zero, rather than library defaults.
pub fn legacy_export_maps(
    p: &LegacyMaterialProperties,
) -> Vec<mesh2motion_rust_fork_desktop_fbx::export::ExportMap> {
    use mesh2motion_rust_fork_desktop_fbx::export::ExportMap;
    let color = |name: &str, c: [f64; 3]| ExportMap {
        name: name.into(),
        value: [c[0], c[1], c[2], 0.],
        value_int: 0,
        components: 3,
        has_value: true,
        texture: None,
        texture_enabled: false,
    };
    let scalar = |name: &str, v: f64| ExportMap {
        name: name.into(),
        value: [v, 0., 0., 0.],
        value_int: 0,
        components: 1,
        has_value: true,
        texture: None,
        texture_enabled: false,
    };
    vec![
        color("diffuse_color", p.diffuse_color),
        scalar("diffuse_factor", p.diffuse_factor),
        color("emission_color", p.emissive_color),
        scalar("emission_factor", p.emissive_factor),
        color("ambient_color", p.ambient_color),
        scalar("ambient_factor", p.ambient_factor),
        color("transparency_color", p.transparent_color),
        scalar("transparency_factor", p.transparency_factor),
        scalar("opacity", p.opacity),
        color("normal_map", p.normal_map),
        scalar("bump_factor", p.bump_factor),
        color("specular_color", p.specular_color),
        scalar("specular_factor", p.specular_factor),
        scalar("specular_exponent", p.shininess),
        color("reflection_color", p.reflection_color),
        scalar("reflection_factor", p.reflection_factor),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_actual_exported_material_properties() {
        let Some(dir) = std::env::var_os("M2M_FBX_LEGACY_MATERIAL_ORACLE") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let input: Vec<MaterialObservation> =
            serde_json::from_slice(&std::fs::read(dir.join("input.json")).unwrap()).unwrap();
        let actual: Vec<LegacyMaterialProperties> =
            serde_json::from_slice(&std::fs::read(dir.join("materials.json")).unwrap()).unwrap();
        assert_eq!(input.len(), actual.len());
        for (m, a) in input.iter().zip(actual) {
            let got = legacy_material_properties(m).unwrap();
            let want = serde_json::to_value(a).unwrap();
            let got = serde_json::to_value(got).unwrap();
            for (name, value) in want.as_object().unwrap() {
                let v = &got[name];
                if let Some(a) = value.as_array() {
                    for (x, y) in a.iter().zip(v.as_array().unwrap()) {
                        assert!(
                            (x.as_f64().unwrap() - y.as_f64().unwrap()).abs() < 1e-12,
                            "{name}"
                        )
                    }
                } else {
                    assert!(
                        (value.as_f64().unwrap() - v.as_f64().unwrap()).abs() < 1e-12,
                        "{name}"
                    )
                }
            }
        }
    }
}
