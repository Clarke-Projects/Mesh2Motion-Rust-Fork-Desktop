//! Independent fixture-reader and semantic oracle. No candidate writer helper
//! is used to decode the actual TS GLB or the candidate output.
use m2m_document::{
    AnimationBone, AnimationProperty, AnimationRestTransform, AnimationRig, Interpolation,
};
use m2m_glb_animation_export::{PreparedClip, PreparedTrack, TrustedSkeleton};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const SOURCE_004Z: &[u8] = include_bytes!("../fixtures/actual-004z-skeleton.glb");
pub const REF_004Z: &str = include_str!("../fixtures/actual-004z-reference.json");
pub const REF_C4: &str = include_str!("../fixtures/actual-c4-projection-reference.json");
const C4_ORACLE: &str =
    include_str!("../../../m2m-remix/tests/fixtures/composer-real-sources.json");

#[derive(Debug, Deserialize)]
pub struct ExpectedChannel {
    pub bone_id: String,
    pub path: String,
    pub interpolation: String,
    pub times_sha256: String,
    pub values_sha256: String,
}
#[derive(Debug, Deserialize)]
pub struct Reference {
    pub source_sha256: String,
    pub rig: AnimationRig,
    pub bones: Vec<AnimationBone>,
    pub snapshot_local: Vec<AnimationRestTransform>,
    pub name: String,
    pub duration_seconds: f64,
    pub channels: Vec<ExpectedChannel>,
    pub times: usize,
    pub values: usize,
    pub mesh_count: usize,
    pub skin_count: usize,
}
pub fn reference(raw: &str) -> Reference {
    serde_json::from_str(raw).unwrap()
}
pub fn sha(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn trusted(expected: &Reference) -> TrustedSkeleton {
    TrustedSkeleton {
        rig: expected.rig.clone(),
        bones: expected.bones.clone(),
        snapshot_local: expected.snapshot_local.clone(),
        bind_rest: None,
    }
}
fn u32_at(raw: &[u8], offset: usize) -> usize {
    u32::from_le_bytes(raw[offset..offset + 4].try_into().unwrap()) as usize
}
fn usize_value(v: &Value) -> usize {
    v.as_u64().unwrap() as usize
}
pub fn decode(raw: &[u8]) -> (Value, &[u8]) {
    assert_eq!(&raw[..4], b"glTF");
    assert_eq!(u32_at(raw, 4), 2);
    assert_eq!(u32_at(raw, 8), raw.len());
    let n = u32_at(raw, 12);
    assert_eq!(n % 4, 0);
    assert_eq!(&raw[16..20], b"JSON");
    let doc: Value = serde_json::from_slice(&raw[20..20 + n]).unwrap();
    assert_eq!(&raw[24 + n..28 + n], b"BIN\0");
    let size = u32_at(raw, 20 + n);
    assert_eq!(size % 4, 0);
    assert_eq!(28 + n + size, raw.len());
    (doc, &raw[28 + n..])
}
fn accessor<'a>(doc: &Value, bin: &'a [u8], index: usize) -> (&'a [u8], usize, usize) {
    let a = &doc["accessors"][index];
    let view = &doc["bufferViews"][usize_value(&a["bufferView"])];
    assert_eq!(a["componentType"], 5126);
    assert_eq!(view["buffer"], 0);
    let width = match a["type"].as_str().unwrap() {
        "SCALAR" => 1,
        "VEC3" => 3,
        "VEC4" => 4,
        _ => panic!("fixture accessor width"),
    };
    let count = usize_value(&a["count"]);
    let start = view["byteOffset"].as_u64().unwrap_or(0) as usize
        + a["byteOffset"].as_u64().unwrap_or(0) as usize;
    let length = count * width * 4;
    assert!(start + length <= bin.len());
    assert!(view["byteStride"]
        .as_u64()
        .is_none_or(|x| x == width as u64 * 4));
    (&bin[start..start + length], count, width)
}
fn floats(raw: &[u8]) -> Vec<f32> {
    raw.as_chunks::<4>()
        .0
        .iter()
        .map(|p| f32::from_le_bytes(*p))
        .collect()
}
fn property(path: &str) -> AnimationProperty {
    match path {
        "translation" => AnimationProperty::Position,
        "rotation" => AnimationProperty::Quaternion,
        "scale" => AnimationProperty::Scale,
        _ => panic!("fixture path"),
    }
}
fn mode(property: AnimationProperty, text: &str) -> Interpolation {
    match text {
        "STEP" => Interpolation::Step,
        "LINEAR" if property == AnimationProperty::Quaternion => Interpolation::Slerp,
        "LINEAR" => Interpolation::Linear,
        _ => panic!("fixture mode"),
    }
}

/// The managed-animation GLB was produced by the live shared TS exporter.
/// Read its already prepared sample bytes, rather than inventing source keys.
pub fn prepared_004z(expected: &Reference) -> PreparedClip {
    assert_eq!(sha(SOURCE_004Z), expected.source_sha256);
    let (doc, bin) = decode(SOURCE_004Z);
    let anim = &doc["animations"][0];
    let nodes = doc["nodes"].as_array().unwrap();
    let tracks = anim["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|ch| {
            let node = &nodes[usize_value(&ch["target"]["node"])];
            let bone = expected
                .bones
                .iter()
                .find(|b| b.display_name == node["name"].as_str().unwrap())
                .unwrap();
            let property = property(ch["target"]["path"].as_str().unwrap());
            let sample = &anim["samplers"][usize_value(&ch["sampler"])];
            let mode = mode(
                property,
                sample["interpolation"].as_str().unwrap_or("LINEAR"),
            );
            let times = floats(accessor(&doc, bin, usize_value(&sample["input"])).0);
            let values = floats(accessor(&doc, bin, usize_value(&sample["output"])).0);
            PreparedTrack {
                bone_id: bone.id.clone(),
                property,
                mode,
                times,
                values,
            }
        })
        .collect();
    PreparedClip {
        rig: expected.rig.clone(),
        name: expected.name.clone(),
        duration_seconds: expected.duration_seconds,
        tracks,
    }
}

/// Independent actual Three source oracle used before the live C4 export; the
/// extracted golden digest below is from the actual full TS GLB, not this JSON.
pub fn prepared_c4(expected: &Reference) -> PreparedClip {
    let oracle: Value = serde_json::from_str(C4_ORACLE).unwrap();
    let comp = &oracle["composed"][0];
    assert_eq!(comp["name"], expected.name);
    assert_eq!(
        comp["expected"]["duration"].as_f64().unwrap(),
        expected.duration_seconds
    );
    let tracks: Vec<PreparedTrack> =
        serde_json::from_value(comp["expected"]["tracks"].clone()).unwrap();
    PreparedClip {
        rig: expected.rig.clone(),
        name: expected.name.clone(),
        duration_seconds: expected.duration_seconds,
        tracks,
    }
}

pub fn verify_projection(raw: &[u8], expected: &Reference) {
    let (doc, bin) = decode(raw);
    assert_ne!(expected.source_sha256, sha(raw));
    assert_eq!(doc["asset"]["version"], "2.0");
    assert!(doc.get("skins").is_none() && doc.get("meshes").is_none());
    assert_eq!(doc["buffers"][0]["byteLength"], bin.len());
    let nodes = doc["nodes"].as_array().unwrap();
    assert_eq!(nodes.len(), expected.bones.len());
    let mut roots = Vec::new();
    let mut children = vec![Vec::<usize>::new(); nodes.len()];
    for (i, bone) in expected.bones.iter().enumerate() {
        if let Some(parent) = bone.parent_id.as_ref() {
            children[expected.bones.iter().position(|b| &b.id == parent).unwrap()].push(i)
        } else {
            roots.push(i)
        }
    }
    assert_eq!(doc["scenes"][0]["nodes"], serde_json::json!(roots));
    for (i, node) in nodes.iter().enumerate() {
        let t = &expected.snapshot_local[i];
        assert_eq!(node["name"], expected.bones[i].display_name);
        assert_eq!(node["translation"], serde_json::json!(t.position));
        assert_eq!(node["rotation"], serde_json::json!(t.quaternion));
        assert_eq!(node["scale"], serde_json::json!(t.scale));
        if children[i].is_empty() {
            assert!(node.get("children").is_none())
        } else {
            assert_eq!(node["children"], serde_json::json!(children[i]))
        }
    }
    assert_eq!(doc["animations"].as_array().unwrap().len(), 1);
    let anim = &doc["animations"][0];
    assert_eq!(anim["name"], expected.name);
    let channels = anim["channels"].as_array().unwrap();
    assert_eq!(channels.len(), expected.channels.len());
    let mut nt = 0;
    let mut nv = 0;
    let mut end = 0f32;
    for (ch, expect) in channels.iter().zip(&expected.channels) {
        let index = usize_value(&ch["target"]["node"]);
        assert_eq!(expected.bones[index].id, expect.bone_id);
        assert_eq!(ch["target"]["path"], expect.path);
        let sampler = &anim["samplers"][usize_value(&ch["sampler"])];
        assert_eq!(sampler["interpolation"], expect.interpolation);
        let (times, n, w) = accessor(&doc, bin, usize_value(&sampler["input"]));
        assert_eq!(w, 1);
        let (vals, nv_count, wv) = accessor(&doc, bin, usize_value(&sampler["output"]));
        assert_eq!(nv_count, n);
        nt += n;
        nv += n * wv;
        assert_eq!(sha(times), expect.times_sha256);
        assert_eq!(sha(vals), expect.values_sha256);
        let key_times = floats(times);
        assert!(key_times.windows(2).all(|p| p[1] > p[0]));
        end = end.max(*key_times.last().unwrap());
    }
    assert_eq!((nt, nv), (expected.times, expected.values));
    assert_eq!(f64::from(end), expected.duration_seconds);
}
