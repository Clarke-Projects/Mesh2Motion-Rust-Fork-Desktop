//! HumanChainConfig — STRING/DATA logic (retarget cluster 6/6).
//!
//! Two static bone-name tables + three builder methods that filter/map bone names through
//! a `bone_mapping` (`Map<other_rig_bone, mesh2motion_bone>`, passed as ordered
//! `(other_rig, mesh2motion)` pairs) and the TS-only
//! `RetargetUtils.reverse_bone_mapping_one_to_one` dependency. JS `Map`/object insertion
//! order is load-bearing (`structuredClone`, `for...in`, `Object.entries` all preserve it),
//! so a chain config is an ORDERED `Vec<(chain, bones)>`.
//!
//! Frozen oracle: `tests/fixtures/retarget_humanchainconfig_oracle_frozen.json`. The
//! reverse mapping's callback param names read inversely to its doc comment; the
//! first-wins-on-collision direction is pinned by the oracle's collision case, not inferred.

use std::collections::HashSet;

/// Ordered chain config: `(chain_name, bone_names)`. Order is load-bearing (mirrors the
/// TS `Record<string, string[]>` insertion order preserved through `structuredClone`).
pub type ChainConfig = Vec<(String, Vec<String>)>;

// ---- static tables (bone names byte-exact from the frozen oracle) ----
pub const MESH2MOTION_CONFIG: &[(&str, &[&str])] = &[
    ("pelvis", &["pelvis"]),
    ("spine", &["spine_01", "spine_02", "spine_03"]),
    ("head", &["neck_01", "head"]),
    ("armL", &["upperarm_l", "lowerarm_l", "hand_l"]),
    ("armR", &["upperarm_r", "lowerarm_r", "hand_r"]),
    ("legL", &["thigh_l", "calf_l", "foot_l"]),
    ("legR", &["thigh_r", "calf_r", "foot_r"]),
    (
        "fingersThumbL",
        &["thumb_01_l", "thumb_02_l", "thumb_03_l", "thumb_04_leaf_l"],
    ),
    (
        "fingersThumbR",
        &["thumb_01_r", "thumb_02_r", "thumb_03_r", "thumb_04_leaf_r"],
    ),
    (
        "fingersIndexL",
        &["index_01_l", "index_02_l", "index_03_l", "index_04_leaf_l"],
    ),
    (
        "fingersIndexR",
        &["index_01_r", "index_02_r", "index_03_r", "index_04_leaf_r"],
    ),
    (
        "fingersMiddleL",
        &[
            "middle_01_l",
            "middle_02_l",
            "middle_03_l",
            "middle_04_leaf_l",
        ],
    ),
    (
        "fingersMiddleR",
        &[
            "middle_01_r",
            "middle_02_r",
            "middle_03_r",
            "middle_04_leaf_r",
        ],
    ),
    (
        "fingersRingL",
        &["ring_01_l", "ring_02_l", "ring_03_l", "ring_04_leaf_l"],
    ),
    (
        "fingersRingR",
        &["ring_01_r", "ring_02_r", "ring_03_r", "ring_04_leaf_r"],
    ),
    (
        "fingersPinkyL",
        &["pinky_01_l", "pinky_02_l", "pinky_03_l", "pinky_04_leaf_l"],
    ),
    (
        "fingersPinkyR",
        &["pinky_01_r", "pinky_02_r", "pinky_03_r", "pinky_04_leaf_r"],
    ),
];

pub const MIXAMO_CONFIG: &[(&str, &[&str])] = &[
    ("pelvis", &["mixamorigHips"]),
    (
        "spine",
        &["mixamorigSpine", "mixamorigSpine1", "mixamorigSpine2"],
    ),
    ("head", &["mixamorigNeck", "mixamorigHead"]),
    (
        "armL",
        &[
            "mixamorigLeftArm",
            "mixamorigLeftForeArm",
            "mixamorigLeftHand",
        ],
    ),
    (
        "armR",
        &[
            "mixamorigRightArm",
            "mixamorigRightForeArm",
            "mixamorigRightHand",
        ],
    ),
    (
        "legL",
        &[
            "mixamorigLeftUpLeg",
            "mixamorigLeftLeg",
            "mixamorigLeftFoot",
        ],
    ),
    (
        "legR",
        &[
            "mixamorigRightUpLeg",
            "mixamorigRightLeg",
            "mixamorigRightFoot",
        ],
    ),
    (
        "fingersThumbL",
        &[
            "mixamorigLeftHandThumb1",
            "mixamorigLeftHandThumb2",
            "mixamorigLeftHandThumb3",
            "mixamorigLeftHandThumb4",
        ],
    ),
    (
        "fingersThumbR",
        &[
            "mixamorigRightHandThumb1",
            "mixamorigRightHandThumb2",
            "mixamorigRightHandThumb3",
            "mixamorigRightHandThumb4",
        ],
    ),
    (
        "fingersIndexL",
        &[
            "mixamorigLeftHandIndex1",
            "mixamorigLeftHandIndex2",
            "mixamorigLeftHandIndex3",
            "mixamorigLeftHandIndex4",
        ],
    ),
    (
        "fingersIndexR",
        &[
            "mixamorigRightHandIndex1",
            "mixamorigRightHandIndex2",
            "mixamorigRightHandIndex3",
            "mixamorigRightHandIndex4",
        ],
    ),
    (
        "fingersMiddleL",
        &[
            "mixamorigLeftHandMiddle1",
            "mixamorigLeftHandMiddle2",
            "mixamorigLeftHandMiddle3",
            "mixamorigLeftHandMiddle4",
        ],
    ),
    (
        "fingersMiddleR",
        &[
            "mixamorigRightHandMiddle1",
            "mixamorigRightHandMiddle2",
            "mixamorigRightHandMiddle3",
            "mixamorigRightHandMiddle4",
        ],
    ),
    (
        "fingersRingL",
        &[
            "mixamorigLeftHandRing1",
            "mixamorigLeftHandRing2",
            "mixamorigLeftHandRing3",
            "mixamorigLeftHandRing4",
        ],
    ),
    (
        "fingersRingR",
        &[
            "mixamorigRightHandRing1",
            "mixamorigRightHandRing2",
            "mixamorigRightHandRing3",
            "mixamorigRightHandRing4",
        ],
    ),
    (
        "fingersPinkyL",
        &[
            "mixamorigLeftHandPinky1",
            "mixamorigLeftHandPinky2",
            "mixamorigLeftHandPinky3",
            "mixamorigLeftHandPinky4",
        ],
    ),
    (
        "fingersPinkyR",
        &[
            "mixamorigRightHandPinky1",
            "mixamorigRightHandPinky2",
            "mixamorigRightHandPinky3",
            "mixamorigRightHandPinky4",
        ],
    ),
];

/// `RetargetUtils.reverse_bone_mapping_one_to_one` — reverse `bone_mapping`
/// (`other_rig -> mesh2motion`) into `(mesh2motion -> other_rig)`, FIRST-WINS on collision
/// (TS `if (!reverse.has(value)) reverse.set(value, key)`). Pairs are `(other_rig, mesh2motion)`.
pub fn reverse_bone_mapping_one_to_one<'a, 'b>(
    bone_mapping: &[(&'a str, &'b str)],
) -> Vec<(&'b str, &'a str)> {
    let mut seen: HashSet<&'b str> = HashSet::new();
    let mut out: Vec<(&'b str, &'a str)> = Vec::new();
    for &(other_rig, mesh2motion) in bone_mapping {
        if seen.insert(mesh2motion) {
            out.push((mesh2motion, other_rig));
        }
    }
    out
}

/// `build_custom_source_config` — keep the Mesh2Motion bones that appear as mapping VALUES;
/// replace every other bone with `""` (TS `bone_names_in_chain[i] = ''`).
pub fn build_custom_source_config(bone_mapping: &[(&str, &str)]) -> ChainConfig {
    let values: HashSet<&str> = bone_mapping.iter().map(|&(_, m)| m).collect();
    MESH2MOTION_CONFIG
        .iter()
        .map(|&(chain, bones)| {
            (
                chain.to_string(),
                bones
                    .iter()
                    .map(|&b| {
                        if values.contains(b) {
                            b.to_string()
                        } else {
                            String::new()
                        }
                    })
                    .collect(),
            )
        })
        .collect()
}

/// `build_custom_target_config` — reverse-map each source (Mesh2Motion) bone to its
/// `other_rig` name; `""` source bones are skipped (stay `""`); an unmapped source bone
/// becomes `""` (TS `console.warn`s — a side effect with no output effect).
pub fn build_custom_target_config(
    source: &ChainConfig,
    bone_mapping: &[(&str, &str)],
) -> ChainConfig {
    let reverse = reverse_bone_mapping_one_to_one(bone_mapping);
    source
        .iter()
        .map(|(chain, bones)| {
            let nb: Vec<String> = bones
                .iter()
                .map(|sb| {
                    if sb.is_empty() {
                        return String::new();
                    }
                    reverse
                        .iter()
                        .find(|entry| entry.0 == sb.as_str())
                        .map(|entry| entry.1.to_string())
                        .unwrap_or_default()
                })
                .collect();
            (chain.clone(), nb)
        })
        .collect()
}

/// `build_mapped_chain_configs` — `(mesh2motion_config, other_rig_config)`.
pub fn build_mapped_chain_configs(bone_mapping: &[(&str, &str)]) -> (ChainConfig, ChainConfig) {
    let mesh2motion_config = build_custom_source_config(bone_mapping);
    let other_rig_config = build_custom_target_config(&mesh2motion_config, bone_mapping);
    (mesh2motion_config, other_rig_config)
}
