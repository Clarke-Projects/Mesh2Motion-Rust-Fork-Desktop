use m2m_document::{
    rig_identity_v1, rig_quantize_v1, stable_bone_id, AnimationBone, AnimationRestTransform,
    RigIdentityError, RigRestBone, MAX_BONES, MAX_BONE_NAME_BYTES, MAX_RIG_IDENTIFIER_BYTES,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Oracle {
    schema: String,
    #[serde(rename = "zeroBranches")]
    zero_branches: ZeroBranches,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct ZeroBranches {
    inverse: Rest,
    fallback: Rest,
    fingerprint: String,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    identifier: String,
    bones: Vec<Bone>,
    signature: String,
    fingerprint: String,
    identities: Vec<AnimationBone>,
    rejected: Option<String>,
    provenance: Option<Provenance>,
}
#[derive(Deserialize)]
struct Provenance {
    fingerprint: String,
}
#[derive(Deserialize)]
struct Bone {
    name: String,
    parent: Option<usize>,
    rest: Rest,
}
#[derive(Deserialize)]
struct Rest {
    position: [String; 3],
    quaternion: [String; 4],
    scale: [String; 3],
}
impl Rest {
    fn decode(&self) -> AnimationRestTransform {
        let f = |s: &String| f64::from_bits(u64::from_str_radix(s, 16).unwrap());
        AnimationRestTransform {
            position: self.position.each_ref().map(f),
            quaternion: self.quaternion.each_ref().map(f),
            scale: self.scale.each_ref().map(f),
        }
    }
}
fn oracle() -> Oracle {
    serde_json::from_str(include_str!("fixtures/rig-identity-oracle.json")).unwrap()
}
fn refusal(value: &str) -> RigIdentityError {
    match value {
        "InvalidIdentifier" => RigIdentityError::InvalidIdentifier,
        "BoneLimit" => RigIdentityError::BoneLimit,
        "NameLimit" => RigIdentityError::NameLimit,
        "AmbiguousName" => RigIdentityError::AmbiguousName,
        "UnsupportedRestValue" => RigIdentityError::UnsupportedRestValue,
        _ => panic!("unknown oracle refusal {value}"),
    }
}

#[test]
fn exact_v1_signatures_and_digests_match_actual_typescript_all_nine_rigs() {
    let oracle = oracle();
    assert_eq!(oracle.schema, "m2m-rig-identity-oracle/v1");
    assert_eq!(oracle.cases.len(), 26);
    let mut native_rig_count = 0;
    for case in oracle.cases {
        let bones = case
            .bones
            .iter()
            .map(|b| RigRestBone {
                name: b.name.clone(),
                parent: b.parent,
                rest: b.rest.decode(),
            })
            .collect::<Vec<_>>();
        let result = rig_identity_v1(&case.identifier, &bones);
        if let Some(reason) = case.rejected {
            assert_eq!(result, Err(refusal(&reason)), "{}", case.name);
        } else {
            let result = result.unwrap();
            assert_eq!(result.signature, case.signature, "{}", case.name);
            assert_eq!(result.fingerprint, case.fingerprint, "{}", case.name);
            assert_eq!(result.bones, case.identities, "{}", case.name);
            if let Some(provenance) = case.provenance {
                native_rig_count += 1;
                assert_eq!(result.fingerprint, provenance.fingerprint, "{}", case.name);
            }
        }
    }
    assert_eq!(native_rig_count, 9);
}
#[test]
fn exact_zero_branch_witness_and_known_delimiter_collision() {
    let oracle = oracle();
    let inverse = oracle.zero_branches.inverse.decode();
    let fallback = oracle.zero_branches.fallback.decode();
    assert_eq!(inverse.position[0].to_bits(), 0);
    assert_eq!(fallback.position[0].to_bits(), 1u64 << 63);
    for rest in [inverse, fallback] {
        let identity = rig_identity_v1(
            "human",
            &[RigRestBone {
                name: String::new(),
                parent: None,
                rest,
            }],
        )
        .unwrap();
        assert_eq!(identity.fingerprint, oracle.zero_branches.fingerprint);
    }
    let case = |name| oracle.cases.iter().find(|c| c.name == name).unwrap();
    // Distinct valid JS inputs really collide in the old delimiter encoding.
    let real = case("delimiter-collision-real-two");
    let forged = case("delimiter-collision-forged-one");
    assert_eq!(real.signature, forged.signature);
    assert_eq!(real.fingerprint, forged.fingerprint);
    assert_eq!(forged.rejected.as_deref(), Some("AmbiguousName"));
}
#[test]
fn typed_refusals_and_stable_id_bounds() {
    let rest = AnimationRestTransform {
        position: [0.; 3],
        quaternion: [0., 0., 0., 1.],
        scale: [1.; 3],
    };
    assert_eq!(
        rig_identity_v1(
            "x",
            &[RigRestBone {
                name: "root".into(),
                parent: Some(1),
                rest
            }]
        ),
        Err(RigIdentityError::InvalidParentIndex)
    );
    assert_eq!(stable_bone_id("🐦", MAX_BONES - 1).unwrap(), "🐦:bone:255");
    assert_eq!(
        stable_bone_id("x", MAX_BONES),
        Err(RigIdentityError::BoneLimit)
    );
    assert_eq!(
        stable_bone_id("", 0),
        Err(RigIdentityError::InvalidIdentifier)
    );
    assert_eq!(MAX_BONE_NAME_BYTES, 1024);
    assert_eq!(MAX_RIG_IDENTIFIER_BYTES, 1024);
    assert_eq!(rig_quantize_v1(-0.).unwrap(), "0.000000");
    assert_eq!(rig_quantize_v1(-1e-300).unwrap(), "-0.000000");
    assert_eq!(rig_quantize_v1(0.0078125).unwrap(), "0.007813");
    assert_eq!(rig_quantize_v1(-0.0078125).unwrap(), "-0.007813");
    assert_eq!(
        rig_quantize_v1(1e21),
        Err(RigIdentityError::UnsupportedRestValue)
    );
}

#[test]
fn rejects_impossible_parent_cycles_but_preserves_valid_forests_and_order() {
    fn bone(name: &str, parent: Option<usize>) -> RigRestBone {
        RigRestBone {
            name: name.into(),
            parent,
            rest: AnimationRestTransform {
                position: [0.; 3],
                quaternion: [0., 0., 0., 1.],
                scale: [1.; 3],
            },
        }
    }
    for graph in [
        vec![bone("self", Some(0))],
        vec![bone("a", Some(1)), bone("b", Some(0))],
        vec![
            bone("incoming", Some(1)),
            bone("a", Some(2)),
            bone("b", Some(3)),
            bone("c", Some(1)),
            bone("independent", None),
        ],
    ] {
        assert_eq!(
            rig_identity_v1("x", &graph),
            Err(RigIdentityError::InvalidParentTopology)
        );
    }
    let valid = vec![
        bone("child", Some(2)),
        bone("other root", None),
        bone("root", None),
        bone("sibling", Some(2)),
    ];
    let actual = rig_identity_v1("x", &valid).unwrap();
    assert_eq!(
        actual
            .bones
            .iter()
            .map(|b| b.display_name.as_str())
            .collect::<Vec<_>>(),
        ["child", "other root", "root", "sibling"]
    );
    assert_eq!(actual.bones[0].parent_id.as_deref(), Some("x:bone:002"));
    assert_eq!(actual.bones[1].parent_id, None);
    assert_eq!(actual.bones[3].parent_id.as_deref(), Some("x:bone:002"));
    let empty = rig_identity_v1("empty", &[]).unwrap();
    assert_eq!(empty.signature, "");
    assert_eq!(
        empty.fingerprint,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert!(empty.bones.is_empty());
}
