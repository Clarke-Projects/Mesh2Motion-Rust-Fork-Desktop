//! Bounded renderer-side GLSL source for proven fully opaque image samples,
//! source-over layer modes 0/4 and an opaque bottom layer. Additional
//! named separable blend functions are generated only for full-coverage
//! layer samples. Importers must prove that coverage before activation. Each source
//! retains its own UV and matrix/sampler uniform. This is not GPU
//! qualification, an image flattener, or a full FBX material renderer.
//! All identifiers are generated from small checked integers, not source
//! file names, user strings or arbitrary injected shader code.

use std::{collections::BTreeSet, fmt::Write};

#[derive(Debug, Clone, Copy)]
pub struct OpaqueLayerInput {
    pub uv_channel: u8,
    pub source_mode: i32,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerProgramError {
    Empty,
    LayerLimit,
    UvChannel,
    BlendMode,
}
#[derive(Debug)]
pub struct OpaqueLayerProgram {
    pub key: String,
    pub vertex_declarations: String,
    pub vertex_assignments: String,
    pub fragment_declarations: String,
    /// Replaces diffuse map fragment only; material opacity/lighting own
    /// existing shader stages remain intact.
    pub fragment_diffuse: String,
}
pub const MAX_OPAQUE_LAYERS: usize = 8;
/// Source numeric IDs from Autodesk FbxLayeredTexture 2020 EBlendMode.
/// Standard separable functions in normalized common-linear RGB:
/// https://help.autodesk.com/cloudhelp/2020/ENU/FBX-API-Reference/cpp_ref/class_fbx_layered_texture.html
/// https://www.w3.org/TR/compositing-1/#separable
/// Other FBX modes (especially random dissolve, HDR addition, ambiguous
/// hue/saturation and divide behavior) are not inferred from their labels.
pub fn opaque_mode_supported(mode: i32) -> bool {
    matches!(mode, 0 | 2 | 4 | 7 | 11 | 12 | 22 | 23)
}

pub fn opaque_mode_requires_full_opacity(mode: i32) -> bool {
    matches!(mode, 2 | 7 | 11 | 12 | 22 | 23)
}

/// CPU companion for independently resolved opaque samples, not a decoder
/// or simulator of a particular external FBX viewer. The host must enforce
/// full coverage on every separable mode.
pub fn separable_full_coverage(
    mode: i32,
    backdrop: [f64; 3],
    source: [f64; 3],
) -> Option<[f64; 3]> {
    if !opaque_mode_requires_full_opacity(mode)
        || !backdrop
            .iter()
            .chain(&source)
            .all(|x| (0. ..=1.).contains(x))
    {
        return None;
    }
    Some(std::array::from_fn(|k| {
        let (b, s) = (backdrop[k], source[k]);
        match mode {
            2 => b * s,
            7 => b.min(s),
            11 => b.max(s),
            12 => 1. - (1. - b) * (1. - s),
            22 => (b - s).abs(),
            23 => b + s - 2. * b * s,
            _ => unreachable!("checked mode"),
        }
    }))
}

/// Host must bind each checked source's UV matrix, sampler and normalized
/// opacity under generated names. All samplers must produce linear RGB
/// and opaque coverage. Renderer checks available texture/varying limits
/// before use. Source image/opacity proof cannot be skipped.
pub fn opaque_layer_program(
    layers: &[OpaqueLayerInput],
) -> Result<OpaqueLayerProgram, LayerProgramError> {
    if layers.is_empty() {
        return Err(LayerProgramError::Empty);
    }
    if layers.len() > MAX_OPAQUE_LAYERS {
        return Err(LayerProgramError::LayerLimit);
    }
    if !matches!(layers[0].source_mode, 0 | 4) {
        return Err(LayerProgramError::BlendMode);
    }
    let separable = layers
        .iter()
        .any(|l| opaque_mode_requires_full_opacity(l.source_mode));
    let mut uv_channels = BTreeSet::new();
    for l in layers {
        if l.uv_channel > 3 {
            return Err(LayerProgramError::UvChannel);
        }
        if !opaque_mode_supported(l.source_mode) {
            return Err(LayerProgramError::BlendMode);
        }
        uv_channels.insert(l.uv_channel);
    }
    let mut p = OpaqueLayerProgram {
        key: if separable {
            "m2m-opaque-separable-v1:"
        } else {
            "m2m-opaque-over-v1:"
        }
        .into(),
        vertex_declarations: String::new(),
        vertex_assignments: String::new(),
        fragment_declarations: String::new(),
        fragment_diffuse: "vec3 m2mLayerRgb = vec3(0.0);\n".into(),
    };
    // Three prefix always declares uv; extra channels only if its own
    // regular texture slots use those attributes. Declare the missing
    // extra attributes without conflicting with existing USE_UV# defines.
    for u in uv_channels.into_iter().filter(|u| *u != 0) {
        writeln!(
            p.vertex_declarations,
            "#ifndef USE_UV{u}\nattribute vec2 uv{u};\n#endif"
        )
        .unwrap();
    }
    for (i, l) in layers.iter().enumerate() {
        let u = l.uv_channel;
        if separable {
            write!(p.key, "{u}/{},", l.source_mode).unwrap();
        } else {
            write!(p.key, "{u},").unwrap();
        }
        let uv = if u == 0 {
            "uv".to_owned()
        } else {
            format!("uv{u}")
        };
        writeln!(
            p.vertex_declarations,
            "uniform mat3 m2mLayerMatrix{i};\nvarying vec2 m2mLayerUv{i};"
        )
        .unwrap();
        writeln!(
            p.vertex_assignments,
            "m2mLayerUv{i} = (m2mLayerMatrix{i} * vec3({uv}, 1.0)).xy;"
        )
        .unwrap();
        writeln!(p.fragment_declarations,"uniform sampler2D m2mLayerSampler{i};\nuniform float m2mLayerOpacity{i};\nvarying vec2 m2mLayerUv{i};").unwrap();
        // Both admitted modes are equivalent source-over: opaque sample
        // coverage = layer opacity. Since bottom coverage == 1, all
        // accumulated coverage remains 1; mix is the exact RGB recurrence.
        if matches!(l.source_mode, 0 | 4) {
            writeln!(p.fragment_diffuse,"m2mLayerRgb = mix(m2mLayerRgb, texture2D(m2mLayerSampler{i}, m2mLayerUv{i}).rgb, m2mLayerOpacity{i});").unwrap();
        } else {
            // A full-coverage function cannot use the source-over weight:
            // the importer/host must explicitly prove opacity==1.0.
            let v = format!("m2mLayerSource{i}");
            writeln!(
                p.fragment_diffuse,
                "vec3 {v} = texture2D(m2mLayerSampler{i}, m2mLayerUv{i}).rgb;"
            )
            .unwrap();
            let b = "m2mLayerRgb";
            let expression = match l.source_mode {
                2 => format!("{b} * {v}"),
                7 => format!("min({b}, {v})"),
                11 => format!("max({b}, {v})"),
                12 => format!("vec3(1.0) - (vec3(1.0) - {b}) * (vec3(1.0) - {v})"),
                22 => format!("abs({b} - {v})"),
                23 => format!("{b} + {v} - 2.0 * {b} * {v}"),
                _ => return Err(LayerProgramError::BlendMode),
            };
            writeln!(p.fragment_diffuse, "m2mLayerRgb = {expression};").unwrap();
        }
    }
    p.fragment_diffuse
        .push_str("diffuseColor.rgb *= m2mLayerRgb;\n");
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_program_contract_and_invalid_inputs() {
        let p = opaque_layer_program(&[
            OpaqueLayerInput {
                uv_channel: 1,
                source_mode: 0,
            },
            OpaqueLayerInput {
                uv_channel: 0,
                source_mode: 4,
            },
        ])
        .unwrap();
        assert_eq!(p.key, "m2m-opaque-over-v1:1,0,");
        assert_eq!(
            p.vertex_declarations.matches("attribute vec2 uv1;").count(),
            1
        );
        assert!(p
            .vertex_assignments
            .contains("m2mLayerMatrix0 * vec3(uv1, 1.0)"));
        assert!(p
            .vertex_assignments
            .contains("m2mLayerMatrix1 * vec3(uv, 1.0)"));
        assert!(p
            .fragment_diffuse
            .contains("texture2D(m2mLayerSampler0, m2mLayerUv0).rgb"));
        assert!(p
            .fragment_diffuse
            .contains("texture2D(m2mLayerSampler1, m2mLayerUv1).rgb"));
        assert!(p
            .fragment_diffuse
            .ends_with("diffuseColor.rgb *= m2mLayerRgb;\n"));
        assert!(!p.fragment_diffuse.contains("diffuseColor.a"));
        assert!(matches!(
            opaque_layer_program(&[]),
            Err(LayerProgramError::Empty)
        ));
        assert!(matches!(
            opaque_layer_program(&[OpaqueLayerInput {
                uv_channel: 4,
                source_mode: 0
            }]),
            Err(LayerProgramError::UvChannel)
        ));
        assert!(matches!(
            opaque_layer_program(&[OpaqueLayerInput {
                uv_channel: 0,
                source_mode: 30
            }]),
            Err(LayerProgramError::BlendMode)
        ));
        assert!(matches!(
            opaque_layer_program(
                &[OpaqueLayerInput {
                    uv_channel: 0,
                    source_mode: 0
                }; 9]
            ),
            Err(LayerProgramError::LayerLimit)
        ));
    }
    #[test]
    fn exact_independent_dyadic_color_vectors_and_mode_specific_keys() {
        let backdrop = [0.25, 0.5, 0.75];
        let source = [0.5, 0.25, 0.5];
        let cases = [
            (2, [0.125, 0.125, 0.375], "m2mLayerRgb * m2mLayerSource1"),
            (7, [0.25, 0.25, 0.5], "min(m2mLayerRgb, m2mLayerSource1)"),
            (11, [0.5, 0.5, 0.75], "max(m2mLayerRgb, m2mLayerSource1)"),
            (
                12,
                [0.625, 0.625, 0.875],
                "vec3(1.0) - (vec3(1.0) - m2mLayerRgb)",
            ),
            (22, [0.25, 0.25, 0.25], "abs(m2mLayerRgb - m2mLayerSource1)"),
            (23, [0.5, 0.5, 0.5], "m2mLayerRgb + m2mLayerSource1 - 2.0"),
        ];
        let mut keys = BTreeSet::new();
        for (mode, expected, expression) in cases {
            assert_eq!(
                separable_full_coverage(mode, backdrop, source),
                Some(expected)
            );
            assert_eq!(
                separable_full_coverage(mode, source, backdrop),
                Some(expected)
            );
            assert!(opaque_mode_requires_full_opacity(mode));
            let l = [
                OpaqueLayerInput {
                    uv_channel: 0,
                    source_mode: 0,
                },
                OpaqueLayerInput {
                    uv_channel: 1,
                    source_mode: mode,
                },
            ];
            let p = opaque_layer_program(&l).unwrap();
            assert!(p.fragment_diffuse.contains(expression));
            assert!(keys.insert(p.key.clone()));
            assert_eq!(p.key, format!("m2m-opaque-separable-v1:0/0,1/{mode},"));
            assert!(opaque_layer_program(&l[1..]).is_err());
        }
        assert_eq!(
            separable_full_coverage(2, [1., 1., 1.], source),
            Some(source)
        );
        assert_eq!(
            separable_full_coverage(12, [0., 0., 0.], source),
            Some(source)
        );
        assert_eq!(separable_full_coverage(22, source, source), Some([0.; 3]));
        assert_eq!(
            separable_full_coverage(23, [1.; 3], source),
            Some([0.5, 0.75, 0.5])
        );
        assert!(separable_full_coverage(3, backdrop, source).is_none());
        assert!(separable_full_coverage(2, [f64::NAN, 0., 0.], source).is_none());
    }
    /// Run explicitly with the mandatory independent compiler, no hidden
    /// download or stub compiler. Tests all two-child UV combinations
    /// including pre-existing standard attribute defines, and max 8 layers.
    #[test]
    #[ignore = "requires local glslangValidator compiler"]
    fn real_glslang_vertex_fragment_link_matrix() {
        use std::{
            fs,
            process::Command,
            time::{SystemTime, UNIX_EPOCH},
        };
        let validator = std::env::var("M2M_GLSLANG_VALIDATOR").expect("compiler path");
        let dir = std::env::temp_dir().join(format!(
            "m2m-layer-glsl-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let run = |layers: &[OpaqueLayerInput], existing: bool| {
            let p = opaque_layer_program(layers).unwrap();
            let prefix = if existing {
                "#define USE_UV1\n#define USE_UV2\n#define USE_UV3\nattribute vec2 uv1;\nattribute vec2 uv2;\nattribute vec2 uv3;\n"
            } else {
                ""
            };
            let v=format!("#version 100\nprecision highp float;\nattribute vec3 position;\nattribute vec2 uv;\n{prefix}{}\nvoid main() {{\n{}\ngl_Position=vec4(position,1.0);\n}}\n",p.vertex_declarations,p.vertex_assignments);
            let f=format!("#version 100\nprecision highp float;\n{}\nvoid main() {{ vec4 diffuseColor=vec4(1.0);\n{}\ngl_FragColor=diffuseColor;\n}}\n",p.fragment_declarations,p.fragment_diffuse);
            fs::write(dir.join("sample.vert"), v).unwrap();
            fs::write(dir.join("sample.frag"), f).unwrap();
            let o = Command::new(&validator)
                .current_dir(&dir)
                .args(["-l", "sample.vert", "sample.frag"])
                .output()
                .unwrap();
            assert!(
                o.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
        };
        for a in 0..4 {
            for b in 0..4 {
                let l = [
                    OpaqueLayerInput {
                        uv_channel: a,
                        source_mode: 0,
                    },
                    OpaqueLayerInput {
                        uv_channel: b,
                        source_mode: 4,
                    },
                ];
                run(&l, false);
                run(&l, true);
            }
        }
        let l: Vec<_> = (0..8)
            .map(|i| OpaqueLayerInput {
                uv_channel: i % 4,
                source_mode: if i % 2 == 0 { 0 } else { 4 },
            })
            .collect();
        run(&l, false);
        run(&l, true);
        for mode in [2, 7, 11, 12, 22, 23] {
            for uv in 0..4 {
                let l = [
                    OpaqueLayerInput {
                        uv_channel: 0,
                        source_mode: 0,
                    },
                    OpaqueLayerInput {
                        uv_channel: uv,
                        source_mode: mode,
                    },
                ];
                run(&l, false);
                run(&l, true);
            }
        }
        fs::remove_dir_all(dir).unwrap();
        println!("82 independent GLSL compiler vertex/fragment link cases passed");
    }
}
