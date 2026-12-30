//! Pure diagnostic kernel for model-import analysis, ported from
//! `mesh2motion-app/src/lib/processes/load-model/ModelAnalysisReport.ts`.
//!
//! This is the *pure* layer of that report: the structural data contracts plus the
//! warning / label / grouping / number-formatting logic that decides what the
//! import-analysis UI says about a loaded model. The Three-bound scene analysis
//! (`snapshot_scene`, `analyze_mesh`, `world_box_for_mesh`, `count_triangles`,
//! `analyze_material*`, `find_texture_slots`, `parent_label`,
//! `find_transformed_ancestors`, `depth_in_scene`) and the DOM/HTML rendering
//! (`build_*_html`, `show_dialog`, `material_properties`) stay in TypeScript —
//! `count_triangles` is already covered by `m2m_server`'s `triangle_count: u64`.
//!
//! # Frozen oracle
//! `tests/fixtures/model_analysis_report_oracle_frozen.json` (v2) — captured by
//! running the ACTUAL TypeScript functions against synthetic structural inputs:
//! 44 format_number + 7 describe_material_side + 4 material_label + 11
//! is_uniform_scale + 7 collect_material_warnings + 11 collect_object_warnings +
//! 6 collect_scene_warnings + 1 group_object_warnings cases, each stored as
//! `{input, output}`. Parity is bit-exact via `tests/model_analysis_oracle.rs`.
//!
//! # Why JS `number` arithmetic ports exactly
//! JavaScript `number` is IEEE-754 f64, identical to Rust `f64`, and the same
//! operations give bit-identical results. That is why frozen cases like
//! `is_uniform_scale((1, 1.0001, 1)) == true` and the `emissive_intensity 1.01`
//! material warning reproduce here without tolerance: `(1.0001 - 1.0).abs()` and
//! `(1.01 - 1.0).abs()` land just above/below the epsilon in f64 exactly as in JS.
//!
//! # Frozen formatting quirks (`format_number`)
//! Mirrors JS `String(Number(value.toFixed(digits)))` with an exponential
//! escape hatch, reproduced exactly:
//! * non-finite -> `"-"`;
//! * `|value| < 1e-6` -> `"0"`;
//! * `|value| >= 1e5 || |value| < 1e-3` -> JS `toExponential(2)` form
//!   (`1.23e+5`, `5.00e-4`, `1.00e+20`) — mantissa to 2 decimals with carry,
//!   signed exponent with MINIMAL digits (no zero padding);
//! * otherwise fixed-point with trailing zeros stripped (`1.000`->`1`,
//!   `1000.000`->`1000`, `99999.500`->`99999.5`).
//!
//! Expanded exact f64-bit original oracle captures ties, adjacent ULPs,
//! signed zero, nonfinite and range errors. Fixed decimal uses exact binary
//! rational half-up, scientific uses exact f64 rounding with explicit midpoint
//! correction; the live ABI preserves original finite/nonfinite f64 values.
//!
//! # Vector representation
//! `Vec3 { x, y, z }` deliberately mirrors the TS `Vector3` / oracle `{x,y,z}`
//! shape (so the frozen oracle deserializes directly and the code reads `.x/.y/.z`
//! like the source), even though sibling m2m-document structs use `[f64; 3]`.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Object transforms this far from identity are treated as intentional.
pub const TRANSFORM_EPSILON: f64 = 0.0001;
/// Rotation this far from zero (degrees) is treated as intentional.
pub const ROTATION_EPSILON_DEGREES: f64 = 0.01;
/// Emissive brightness above this visibly washes a model out.
pub const EMISSIVE_EPSILON: f64 = 0.01;
/// Maximum imported model height in scene units — mirrors
/// `ModelCleanupUtility.MODEL_HEIGHT_LIMIT` (the TS report imports that constant).
pub const MODEL_HEIGHT_LIMIT: f64 = 2.0;

/// A 3-component vector mirroring the TS `Vector3` / oracle `{x,y,z}` shape.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// What one material on one mesh looked like at import time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaterialInfo {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub color_hex: Option<String>,
    pub emissive_hex: Option<String>,
    pub emissive_intensity: f64,
    pub emissive_strength: f64,
    pub exports_emissive_intensity: bool,
    pub specular_hex: Option<String>,
    pub metalness: Option<f64>,
    pub roughness: Option<f64>,
    pub shininess: Option<f64>,
    pub opacity: f64,
    pub transparent: bool,
    pub vertex_colors: bool,
    pub side: String,
    pub texture_slots: Vec<String>,
}

/// Snapshot of a single mesh-bearing object at one point in time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnalyzedObject {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub parent_name: String,
    pub depth: i64,
    pub position: Vec3,
    pub rotation_degrees: Vec3,
    pub scale: Vec3,
    pub world_scale: Vec3,
    pub world_size: Vec3,
    pub transformed_ancestors: Vec<String>,
    pub vertex_count: u64,
    pub triangle_count: u64,
    pub materials: Vec<MaterialInfo>,
    pub has_uvs: bool,
    pub has_normals: bool,
    pub has_skin_weights: bool,
    pub warnings: Vec<String>,
}

/// Everything reportable about one scene graph at one moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SceneSnapshot {
    pub objects: Vec<AnalyzedObject>,
    pub type_counts: BTreeMap<String, u64>,
    pub mesh_count: u64,
    pub skinned_mesh_count: u64,
    pub vertex_count: u64,
    pub triangle_count: u64,
    pub world_size: Vec3,
    pub world_min: Vec3,
    pub world_max: Vec3,
}

/// Before/after pair for one import (`imported` = from the loader, `processed` =
/// the mesh data the app works with).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelImportAnalysis {
    pub source_name: String,
    pub imported: SceneSnapshot,
    pub processed: SceneSnapshot,
}

/// A warning message plus the objects it applies to, for grouped display.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroupedWarning {
    pub message: String,
    pub object_names: Vec<String>,
}

/// Report formatting follows ECMAScript's actual f64 decimal rules. The
/// exposed browser method accepts a Number digit argument; range refusal is
/// relevant only for the fixed branch, just like Number.prototype.toFixed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModelAnalysisFormatRange;

pub fn format_report_number(value: f64, digits: f64) -> Result<String, ModelAnalysisFormatRange> {
    if !value.is_finite() {
        return Ok("-".to_owned());
    }
    let magnitude = value.abs();
    if magnitude < 1e-6 {
        return Ok("0".to_owned());
    }
    if magnitude >= 1e5 || magnitude < 1e-3 {
        return Ok(js_to_exponential_2(value));
    }
    let digits = if digits.is_nan() { 0.0 } else { digits.trunc() };
    if !(0.0..=100.0).contains(&digits) {
        return Err(ModelAnalysisFormatRange);
    }
    let digits = digits as u32;

    // Fixed branch is [.001, 100000). At 20 decimal places maximum
    // mathematical rounding error is 5e-21, below half even the smallest
    // f64 ULP in this branch; Number(toFixed(...)) is therefore the original.
    if digits >= 20 {
        return Ok(value.to_string());
    }
    // Compute the exact binary rational times 10^digits. Mantissa has
    // 53 bits, 5^19 < 2^45, e2 is -62..-36, so u128 and all shifts are exact.
    let bits = magnitude.to_bits();
    let mantissa = ((bits & ((1u64 << 52) - 1)) | (1u64 << 52)) as u128;
    let e2 = ((bits >> 52) & 0x7ff) as i32 - 1023 - 52;
    let shift = -(e2 + digits as i32) as u32;
    let numerator = mantissa * 5u128.pow(digits);
    let quotient = numerator >> shift;
    let remainder = numerator & ((1u128 << shift) - 1);
    // ECMAScript chooses the larger integer on an exact decimal half.
    let rounded = quotient + u128::from(remainder >= (1u128 << (shift - 1)));
    if rounded == 0 {
        return Ok("0".to_owned());
    }
    let divisor = 10u128.pow(digits);
    let text = if digits == 0 {
        rounded.to_string()
    } else {
        format!(
            "{}.{:0width$}",
            rounded / divisor,
            rounded % divisor,
            width = digits as usize
        )
    };
    // String(Number(value.toFixed(...))) canonicalizes after decimal parse.
    let parsed = text
        .parse::<f64>()
        .expect("bounded decimal generated from integers");
    let signed = if value.is_sign_negative() {
        -parsed
    } else {
        parsed
    };
    Ok(signed.to_string())
}

pub fn format_number(value: f64) -> String {
    format_number_with_digits(value, 3)
}

pub fn format_number_with_digits(value: f64, digits: usize) -> String {
    format_report_number(value, digits as f64)
        .expect("native report digits are in ECMAScript's 0..100 range")
}

fn js_to_exponential_2(value: f64) -> String {
    let magnitude = value.abs();
    // Rust's precision formatting rounds the *actual* binary number, unlike
    // the former round-after-shortest-mantissa algorithm. Correct its only
    // difference from JS's tie choice explicitly.
    let s = format!("{:.2e}", magnitude);
    let (mant_str, exp_str) = s.split_once('e').expect("exponential form contains 'e'");
    let mut exponent: i32 = exp_str.parse().expect("bounded exponent");
    let mut q: u128 = mant_str
        .replace('.', "")
        .parse()
        .expect("three significant digits");
    // On the report's large branch, an exact midpoint is an integer
    // (2q+1) * 10^(e-2) / 2. Above e=24 it cannot be representable by
    // a 53-bit binary significand (odd factor 5^(e-2)), and below e=-3
    // midpoint denominator contains 5^6 or more but numerator <=1999.
    // Test integer equality, never a floating-point decimal multiplication.
    if (5..=24).contains(&exponent) && magnitude.fract() == 0.0 {
        let midpoint = (2 * q + 1) * 10u128.pow((exponent - 2) as u32) / 2;
        if magnitude as u128 == midpoint {
            q += 1;
            if q >= 1000 {
                q = 100;
                exponent += 1;
            }
        }
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    let exp_sign = if exponent < 0 { "-" } else { "+" };
    format!(
        "{}{}.{:02}e{}{}",
        sign,
        q / 100,
        q % 100,
        exp_sign,
        exponent.abs()
    )
}

/// `describe_material_side`: Three side constants 1/2, everything else front.
pub fn describe_material_side(side: f64) -> String {
    if side == 1.0 {
        "back faces".to_string()
    } else if side == 2.0 {
        "double sided".to_string()
    } else {
        "front faces".to_string()
    }
}

/// Exact observed subset of material diagnostics; renderer properties are not
/// duplicated or invented. Both original native and live browser routes use it.
#[derive(Clone, Copy, Debug)]
pub struct MaterialDiagnostic<'a> {
    pub name: &'a str,
    pub type_: &'a str,
    pub emissive_hex: Option<&'a str>,
    pub emissive_strength: f64,
    pub emissive_intensity: f64,
    pub exports_emissive_intensity: bool,
}
impl<'a> From<&'a MaterialInfo> for MaterialDiagnostic<'a> {
    fn from(material: &'a MaterialInfo) -> Self {
        Self {
            name: &material.name,
            type_: &material.type_,
            emissive_hex: material.emissive_hex.as_deref(),
            emissive_strength: material.emissive_strength,
            emissive_intensity: material.emissive_intensity,
            exports_emissive_intensity: material.exports_emissive_intensity,
        }
    }
}

/// How a material is referred to in warning text.
pub fn observed_material_label(name: &str, type_: &str) -> String {
    if name.is_empty() {
        format!("Material ({type_})")
    } else {
        format!("Material \"{name}\"")
    }
}
pub fn material_label(material: &MaterialInfo) -> String {
    observed_material_label(&material.name, &material.type_)
}

/// Compares magnitudes so a straight mirror (-1, 1, 1) counts as uniform and is
/// only reported once, by the negative-scale check.
pub fn is_uniform_scale(scale: Vec3) -> bool {
    (scale.x.abs() - scale.y.abs()).abs() < TRANSFORM_EPSILON
        && (scale.y.abs() - scale.z.abs()).abs() < TRANSFORM_EPSILON
}

/// Material problems that follow the model out to an export.
pub fn collect_material_warnings(material: &MaterialInfo) -> Vec<String> {
    collect_observed_material_warnings(MaterialDiagnostic::from(material))
}
pub fn collect_observed_material_warnings(material: MaterialDiagnostic<'_>) -> Vec<String> {
    let mut warnings = Vec::new();
    let label = observed_material_label(material.name, material.type_);

    if material.emissive_strength <= EMISSIVE_EPSILON {
        return warnings;
    }

    warnings.push(format!(
        "{label} has an emissive (glow) color of {}. A GLB export writes that color into emissiveFactor, so the model glows no matter how it is lit. Emissive should usually be black (#000000) unless the part is meant to light up.",
        material.emissive_hex.unwrap_or("-")
    ));

    // the case that catches people out: the viewport dims the glow by the
    // intensity, the export does not, so the export comes back brighter
    if !material.exports_emissive_intensity
        && (material.emissive_intensity - 1.0).abs() > EMISSIVE_EPSILON
    {
        warnings.push(format!(
            "{label} dims that glow with an emissive intensity of {}, but only standard (PBR) materials can store intensity in a GLB. This one is a {}, so the export keeps the full emissive color and drops the intensity - the exported model will glow more than it does here.",
            format_number(material.emissive_intensity),
            material.type_
        ));
    }

    warnings
}

/// Per-object warnings (scale, mirror, missing geometry data, rigged mesh, and
/// each material's export warnings), in source order.
pub fn collect_object_warnings(analyzed: &AnalyzedObject) -> Vec<String> {
    let materials: Vec<_> = analyzed
        .materials
        .iter()
        .map(MaterialDiagnostic::from)
        .collect();
    collect_observed_object_warnings(
        &analyzed.type_,
        analyzed.scale,
        analyzed.vertex_count,
        analyzed.has_normals,
        analyzed.has_uvs,
        &materials,
    )
}
pub fn collect_observed_object_warnings(
    type_: &str,
    scale: Vec3,
    vertex_count: u64,
    has_normals: bool,
    has_uvs: bool,
    materials: &[MaterialDiagnostic<'_>],
) -> Vec<String> {
    let mut warnings = Vec::new();

    if !is_uniform_scale(scale) {
        warnings.push("Object scale is non-uniform (different per axis). The mesh is stretched on one axis, which carries through to the skinning.".to_string());
    }
    if scale.x < 0.0 || scale.y < 0.0 || scale.z < 0.0 {
        warnings.push("Object is mirrored (negative scale). Import applies the mirror and reverses the face winding to compensate, so double check this part looks right.".to_string());
    }
    if vertex_count == 0 {
        warnings.push("Mesh has no vertex data.".to_string());
    }
    if !has_normals {
        warnings.push("Mesh has no normals, so it will shade incorrectly.".to_string());
    }
    if !has_uvs {
        warnings.push("Mesh has no UV coordinates, so textures cannot be applied.".to_string());
    }
    if type_ == "SkinnedMesh" {
        warnings.push("Mesh is already rigged. This workflow drops the existing skeleton - use \"Use Your Rigged Model\" to keep it.".to_string());
    }
    for &material in materials {
        warnings.extend(collect_observed_material_warnings(material));
    }

    warnings
}

/// Scene-wide observations no single object can tell us.
#[derive(Clone, Copy, Debug)]
pub struct SceneDiagnostic {
    pub imported_object_count: u64,
    pub imported_size: Vec3,
    pub imported_mesh_count: u64,
    pub imported_skinned_mesh_count: u64,
    pub processed_mesh_count: u64,
    pub processed_min: Vec3,
    pub processed_max: Vec3,
    pub processed_size: Vec3,
}

/// Math.max propagates NaN and prefers positive zero; Rust f64::max does not
/// propagate NaN. This matters for incomplete or nonfinite observed bounds.
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a == 0.0 && b == 0.0 {
        if a.is_sign_negative() && b.is_sign_negative() {
            -0.0
        } else {
            0.0
        }
    } else {
        a.max(b)
    }
}

pub fn collect_scene_warnings(analysis: &ModelImportAnalysis) -> Vec<String> {
    collect_observed_scene_warnings(SceneDiagnostic {
        imported_object_count: analysis.imported.objects.len() as u64,
        imported_size: analysis.imported.world_size,
        imported_mesh_count: analysis.imported.mesh_count,
        imported_skinned_mesh_count: analysis.imported.skinned_mesh_count,
        processed_mesh_count: analysis.processed.mesh_count,
        processed_min: analysis.processed.world_min,
        processed_max: analysis.processed.world_max,
        processed_size: analysis.processed.world_size,
    })
}
pub fn collect_observed_scene_warnings(observed: SceneDiagnostic) -> Vec<String> {
    let mut warnings = Vec::new();
    if observed.imported_object_count == 0 {
        warnings.push("No meshes were found in the file.".to_string());
        return warnings;
    }

    let imported_size = &observed.imported_size;
    let imported_height = imported_size.y;

    if imported_height >= MODEL_HEIGHT_LIMIT {
        warnings.push(format!(
            "Model came in at {} units tall, so import auto-scaled it to a workable size.",
            format_number(imported_height)
        ));
    }

    if imported_size.z > imported_size.y * 1.25 {
        warnings.push("Model is deeper than it is tall, which usually means it is Z-up or lying down. Use the rotate buttons to stand it up.".to_string());
    }

    let offset_from_origin = js_max(
        (observed.processed_min.x + observed.processed_max.x).abs() / 2.0,
        (observed.processed_min.z + observed.processed_max.z).abs() / 2.0,
    );
    let model_height = js_max(observed.processed_size.y, 0.001);

    if offset_from_origin > model_height {
        warnings.push(format!(
            "Model sits about {} units away from the origin, which is where the skeleton loads. Use \"Reset position\" or the move gizmo to bring it back.",
            format_number(offset_from_origin)
        ));
    }

    let imported_mesh_total =
        u128::from(observed.imported_mesh_count) + u128::from(observed.imported_skinned_mesh_count);
    if u128::from(observed.processed_mesh_count) != imported_mesh_total {
        warnings.push(format!(
            "File contained {imported_mesh_total} meshes but {} made it through import.",
            observed.processed_mesh_count
        ));
    }

    warnings
}

/// Collapse identical per-object warnings into one row listing the objects,
/// preserving first-seen message order (JS `Map` insertion order).
pub fn group_object_warnings(snapshot: &SceneSnapshot) -> Vec<GroupedWarning> {
    group_observed_warnings(
        snapshot
            .objects
            .iter()
            .map(|object| (object.name.as_str(), object.warnings.as_slice())),
    )
}
/// First appearance controls row order, including repeated identical names.
pub fn group_observed_warnings<'a>(
    objects: impl IntoIterator<Item = (&'a str, &'a [String])>,
) -> Vec<GroupedWarning> {
    let mut grouped: Vec<GroupedWarning> = Vec::new();
    let mut indices: BTreeMap<&str, usize> = BTreeMap::new();
    for (name, warnings) in objects {
        for message in warnings {
            if let Some(&index) = indices.get(message.as_str()) {
                grouped[index].object_names.push(name.to_owned());
            } else {
                indices.insert(message, grouped.len());
                grouped.push(GroupedWarning {
                    message: message.clone(),
                    object_names: vec![name.to_owned()],
                });
            }
        }
    }
    grouped
}

// ---------------------------------------------------------------------------
// Presentation-projection kernels (M2M-035, ModelAnalysisReport scope).
//
// Frozen from the ACTUAL ModelAnalysisReport presentation methods against the
// real MaterialInfo / AnalyzedObject shapes (oracle:
// tests/fixtures/model_analysis_presentation_oracle_frozen.json, sha256
// b4b4b53c8d1ab3ff, 87 cases). Pure projections over the already-observed data
// structs; they reuse the live `format_number` and the shared epsilon
// constants so there is no second formatting authority. HTML escaping, DOM
// building and locale-dependent integer labels stay on the host (outside the
// pure core).
// ---------------------------------------------------------------------------

/// `radians * 180 / Math.PI`, bit-exact: same left-associative order as TS.
pub fn radians_to_degrees(radians: f64) -> f64 {
    radians * 180.0 / std::f64::consts::PI
}

/// True when every component is within `TRANSFORM_EPSILON` of zero.
/// NaN-safe: `NaN < eps` is false, so a NaN component yields false (as in TS).
pub fn is_zero_vector(v: Vec3) -> bool {
    v.x.abs() < TRANSFORM_EPSILON && v.y.abs() < TRANSFORM_EPSILON && v.z.abs() < TRANSFORM_EPSILON
}

/// True when every component is within `TRANSFORM_EPSILON` of one.
pub fn is_unit_vector(v: Vec3) -> bool {
    (v.x - 1.0).abs() < TRANSFORM_EPSILON
        && (v.y - 1.0).abs() < TRANSFORM_EPSILON
        && (v.z - 1.0).abs() < TRANSFORM_EPSILON
}

/// True when every rotation component is within `ROTATION_EPSILON_DEGREES` of zero.
pub fn is_zero_rotation(rotation_degrees: Vec3) -> bool {
    rotation_degrees.x.abs() < ROTATION_EPSILON_DEGREES
        && rotation_degrees.y.abs() < ROTATION_EPSILON_DEGREES
        && rotation_degrees.z.abs() < ROTATION_EPSILON_DEGREES
}

/// Formats each component with the shared `format_number` and joins with `separator`.
pub fn format_vector(v: Vec3, separator: &str) -> String {
    [v.x, v.y, v.z]
        .into_iter()
        .map(format_number)
        .collect::<Vec<String>>()
        .join(separator)
}

/// Describes what the GLB export does with this material's emissive settings.
pub fn describe_exported_emissive(material: &MaterialInfo) -> String {
    if material.emissive_strength <= EMISSIVE_EPSILON {
        return "none (black, no glow)".to_owned();
    }
    let hex = material.emissive_hex.as_deref().unwrap_or("-");
    if material.exports_emissive_intensity {
        return format!(
            "{} at {} intensity",
            hex,
            format_number(material.emissive_intensity)
        );
    }
    format!(
        "{} at full intensity ({} cannot export intensity)",
        hex, material.type_
    )
}

/// One-line parentage description from the observed parent + transformed ancestors.
pub fn describe_parentage(analyzed: &AnalyzedObject) -> String {
    describe_parentage_fields(&analyzed.parent_name, &analyzed.transformed_ancestors)
}

/// Actual host observation without constructing an invented scene object.
pub fn describe_parentage_fields(parent_name: &str, transformed_ancestors: &[String]) -> String {
    if transformed_ancestors.is_empty() {
        return format!("in {}", parent_name);
    }
    if transformed_ancestors.len() == 1 && transformed_ancestors[0] == parent_name {
        return format!("in {} (transformed)", parent_name);
    }
    format!(
        "in {}, transformed by {}",
        parent_name,
        transformed_ancestors.join(", ")
    )
}

/// Ordered `[label, value]` presentation rows for a material.
///
/// Order and conditional inclusion are frozen exactly: `Base color` only when a
/// color hex exists; the emissive block (`Emissive color` / `Emissive intensity`
/// / `Emissive in GLB export`) only when an emissive hex exists; then optional
/// metalness / roughness / shininess / specular; then the always-present
/// opacity / transparent / vertex-colors / renders / textures rows.
pub fn material_properties(material: &MaterialInfo) -> Vec<(String, String)> {
    let mut properties: Vec<(String, String)> = Vec::new();
    if let Some(color) = &material.color_hex {
        properties.push(("Base color".to_owned(), color.clone()));
    }
    if let Some(emissive) = &material.emissive_hex {
        properties.push(("Emissive color".to_owned(), emissive.clone()));
        properties.push((
            "Emissive intensity".to_owned(),
            format_number(material.emissive_intensity),
        ));
        properties.push((
            "Emissive in GLB export".to_owned(),
            describe_exported_emissive(material),
        ));
    }
    if let Some(metalness) = material.metalness {
        properties.push(("Metalness".to_owned(), format_number(metalness)));
    }
    if let Some(roughness) = material.roughness {
        properties.push(("Roughness".to_owned(), format_number(roughness)));
    }
    if let Some(shininess) = material.shininess {
        properties.push(("Shininess".to_owned(), format_number(shininess)));
    }
    if let Some(specular) = &material.specular_hex {
        properties.push(("Specular color".to_owned(), specular.clone()));
    }
    properties.push(("Opacity".to_owned(), format_number(material.opacity)));
    properties.push((
        "Transparent".to_owned(),
        if material.transparent { "yes" } else { "no" }.to_owned(),
    ));
    properties.push((
        "Vertex colors".to_owned(),
        if material.vertex_colors { "yes" } else { "no" }.to_owned(),
    ));
    properties.push(("Renders".to_owned(), material.side.clone()));
    properties.push((
        "Textures".to_owned(),
        if material.texture_slots.is_empty() {
            "none".to_owned()
        } else {
            material.texture_slots.join(", ")
        },
    ));
    properties
}
