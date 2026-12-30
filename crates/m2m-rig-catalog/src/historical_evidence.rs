//! Historical rig qualification evidence — M2M-035 ledger row 284
//! (`lib/referenceRig/historicalRigEvidence.ts`).
//!
//! Frozen oracle: `tests/fixtures/historical_evidence_frozen.json` — captured from the
//! ACTUAL TS `HISTORICAL_RIG_EVIDENCE` const (zero-dependency pure data). Transcribed
//! machine-from-the-oracle; the parity test re-checks every field against the fixture.
//!
//! Observed native rig identity (all-rigs-corrected-quaternion-retry catalogs); asset
//! bytes independently SHA-256 checked. Historical qualification evidence only —
//! never assigned to live skeletons.

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct AssetRef {
    pub path: &'static str,
    pub sha256: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RigEvidence {
    pub bone_count: u32,
    pub reference_fingerprint: &'static str,
    pub legacy_fingerprint: &'static str,
    pub reference_model: AssetRef,
    pub reference_template: AssetRef,
    pub legacy_model: AssetRef,
}

/// The historically-qualified families (lookup is by key; order is not semantic).
pub const FAMILIES: [&str; 9] = [
    "bird", "dragon", "fish", "fox", "horse", "human", "kaiju", "snake", "spider",
];

pub const HISTORICAL_RIG_EVIDENCE: [(&str, RigEvidence); 9] = [
    (
        "bird",
        RigEvidence {
            bone_count: 55,
            reference_fingerprint:
                "f55158dc72fe7847eb409aae5fcc88fe3dbdb2017115933cf7d24ef71737a992",
            legacy_fingerprint: "34556e20ff3186ac03ed5a58346f06b28caf6fd24be5f5cf2f790a147eba82a2",
            reference_model: AssetRef {
                path: "assets/bird/model.glb",
                sha256: "dd13844423b47525481fed32233f590465ef73384a1c06ca1954e09316a848e6",
            },
            reference_template: AssetRef {
                path: "assets/bird/skeleton.glb",
                sha256: "4b81a922c963a12af38270305fabaf4d7f57b5cb8266016f089cdbe8d424a081",
            },
            legacy_model: AssetRef {
                path: "assets/bird/variations/seagull.glb",
                sha256: "ece6abb2400c6267115fe0bb168b086491e2ce4ab25751e9759d957b3c70c4d5",
            },
        },
    ),
    (
        "dragon",
        RigEvidence {
            bone_count: 99,
            reference_fingerprint:
                "70b6f58cb25cfca81b0cc0e432f9be36d12cc553d42dc206bc16449a50a2f445",
            legacy_fingerprint: "851d65bd5acd8775743ff5fb82d12c39530477f0c98fecebbdf3c8454aa6c5df",
            reference_model: AssetRef {
                path: "assets/dragon/model.glb",
                sha256: "ef7210fa742197fc884e4f8df78f8472c1e42afd9d2f59698faa60cd1cbcb479",
            },
            reference_template: AssetRef {
                path: "assets/dragon/skeleton.glb",
                sha256: "612125877851828db8e514513fe7c693881be4ac32e8a5c036b603ca0ce1cf72",
            },
            legacy_model: AssetRef {
                path: "assets/dragon/model.glb",
                sha256: "ef7210fa742197fc884e4f8df78f8472c1e42afd9d2f59698faa60cd1cbcb479",
            },
        },
    ),
    (
        "fish",
        RigEvidence {
            bone_count: 33,
            reference_fingerprint:
                "308f1ffa7d89873de7e6db1ae17cbbc78faba1d8064118b2fd5f388a1568cc6c",
            legacy_fingerprint: "d577cf9b447ee725d23441b9e173799800bb74548feaea3e515d8d9b88ccda33",
            reference_model: AssetRef {
                path: "assets/shark/model.glb",
                sha256: "7cd1436b8927fd6e9228dbc4ed5d4cd515044b8a30632f8eae2a3a8d1760cc46",
            },
            reference_template: AssetRef {
                path: "assets/shark/skeleton.glb",
                sha256: "ecec9ab1c5f13137010be0bbd554d904eb7152ba2cbab71755d1d4935d1f92f4",
            },
            legacy_model: AssetRef {
                path: "assets/shark/variations/shark.glb",
                sha256: "7cd1436b8927fd6e9228dbc4ed5d4cd515044b8a30632f8eae2a3a8d1760cc46",
            },
        },
    ),
    (
        "fox",
        RigEvidence {
            bone_count: 53,
            reference_fingerprint:
                "dc3d621ac079103eada734b0a5ca445716b0c3e2aab20176829bb5260ecd6b31",
            legacy_fingerprint: "acb90e453f0b16394b4b4f21ce899568fe650127a9e2fabb8f5e70ef14249c1f",
            reference_model: AssetRef {
                path: "assets/fox/model.glb",
                sha256: "b4aa9fdfeb70e248681a289da6fdee5bc0884ad42403222e95ec2303f48f2edb",
            },
            reference_template: AssetRef {
                path: "assets/fox/skeleton.glb",
                sha256: "495e98bc3d36e103c1380d757ad816e12d6c7e21360e546df30af1c25c9ac257",
            },
            legacy_model: AssetRef {
                path: "assets/fox/variations/base.glb",
                sha256: "b49a8f74c53aa905f537e36b51c718c4bd84accd11c0da2b2b85290396f20c21",
            },
        },
    ),
    (
        "horse",
        RigEvidence {
            bone_count: 56,
            reference_fingerprint:
                "bbb764843bc4a6c8fdead1a6db2cbb3c53a7f9ebe71799038e67bf022e2ce3c4",
            legacy_fingerprint: "2f121c5bbced42ebb513dd712603cf046230a6776ef379fa7aa4ca347a992808",
            reference_model: AssetRef {
                path: "assets/horse/model.glb",
                sha256: "7d783e721e611f3624bba5644907a7193c2c12266e328985ae1e4f5bab33af18",
            },
            reference_template: AssetRef {
                path: "assets/horse/skeleton.glb",
                sha256: "52205da7fe180af9644259d2c601c3b1b9aa26ccc018f2e878dedb0abadfdeec",
            },
            legacy_model: AssetRef {
                path: "assets/horse/model.glb",
                sha256: "7d783e721e611f3624bba5644907a7193c2c12266e328985ae1e4f5bab33af18",
            },
        },
    ),
    (
        "human",
        RigEvidence {
            bone_count: 66,
            reference_fingerprint:
                "1a167d80d91326d763af6c04914790d814010341d843008129ca2102d7f4c31d",
            legacy_fingerprint: "e02f544092433209e1360d242ed35e969bb50688d12cdc7136c5a51b61e4280a",
            reference_model: AssetRef {
                path: "assets/human/model.glb",
                sha256: "bce15f56f0ca4daf4e085337b2412116ab18d3165cb51ea672d1cb9f1194b37f",
            },
            reference_template: AssetRef {
                path: "assets/human/skeleton.glb",
                sha256: "1784d9aa20e24dee3233d97a8ac2f2e0d72cc74f0692b44fcded87d2d3e33f9c",
            },
            legacy_model: AssetRef {
                path: "assets/human/variations/base.glb",
                sha256: "0f4d69ed8c9a8b7ff4a4567c1ef8aa192a791837d00fc2944d3b9a68d1a475a6",
            },
        },
    ),
    (
        "kaiju",
        RigEvidence {
            bone_count: 58,
            reference_fingerprint:
                "170c4a2fd6a3e10f3e6e426e408aef7a2f8d5bff835aa760b9bcd622ca5d6a9e",
            legacy_fingerprint: "39ba40fccd5ca15a89ee03760215c582c13fb5ea5f43ffe9d46f48e284fd1875",
            reference_model: AssetRef {
                path: "assets/kaiju/model.glb",
                sha256: "63dfb588899be26d94f496f72f4e9b55cb35d72a9b37aaa5b1b23aee48e850bf",
            },
            reference_template: AssetRef {
                path: "assets/kaiju/skeleton.glb",
                sha256: "3eb7888242c2eadac882e2d7a25ad0f9d714b9866fcc6dfad45a4336a7456ce9",
            },
            legacy_model: AssetRef {
                path: "assets/kaiju/variations/base.glb",
                sha256: "e4789ffa51bc8adf6af12f58b37b3155a6bbe140968c5c1c52a13a68025f3d9a",
            },
        },
    ),
    (
        "snake",
        RigEvidence {
            bone_count: 28,
            reference_fingerprint:
                "555e79ea80ad6cb965f5ac0d1959e78eef37b6dd5ec41045c676c4c802844210",
            legacy_fingerprint: "60a1090f83658ac527d5a056fd381802c992839d972be2aefdd5a2d3ce344b31",
            reference_model: AssetRef {
                path: "assets/snake/model.glb",
                sha256: "265ee01b665e21650ede581659fda432b7827ba59454cbac6975c2169f984091",
            },
            reference_template: AssetRef {
                path: "assets/snake/skeleton.glb",
                sha256: "fe67536ed3d49d2f71988106bd2bf30960a4d860934b3f9c3143a34a1332c284",
            },
            legacy_model: AssetRef {
                path: "assets/snake/model.glb",
                sha256: "265ee01b665e21650ede581659fda432b7827ba59454cbac6975c2169f984091",
            },
        },
    ),
    (
        "spider",
        RigEvidence {
            bone_count: 56,
            reference_fingerprint:
                "1d2930f9b052d5122c8a8a40892a2f278142c67f9ab2c093b352f2e4394beb3c",
            legacy_fingerprint: "02c81bd77c9409b62937720fba06ee87f5fe0ea5d5c2006464ae3fc75bd9d6eb",
            reference_model: AssetRef {
                path: "assets/spider/model.glb",
                sha256: "568d6284001bab00890aedec598f9db101db9610247edbdc3733dded3438ed2a",
            },
            reference_template: AssetRef {
                path: "assets/spider/skeleton.glb",
                sha256: "4e24af4e495ece1165b41f40495488ea6c864c542d9cc67a661bbaa1bc75a53a",
            },
            legacy_model: AssetRef {
                path: "assets/spider/model.glb",
                sha256: "568d6284001bab00890aedec598f9db101db9610247edbdc3733dded3438ed2a",
            },
        },
    ),
];

/// Frozen original TypeScript object enumeration order. The lookup table is
/// alphabetic, but existing callers enumerate the historical UI object.
pub const HISTORICAL_PRESENTATION_ORDER: [&str; 9] = [
    "human", "fox", "bird", "dragon", "kaiju", "spider", "snake", "fish", "horse",
];

pub fn ordered_historical_evidence() -> Option<Vec<(&'static str, &'static RigEvidence)>> {
    HISTORICAL_PRESENTATION_ORDER
        .into_iter()
        .map(|family| historical_evidence(family).map(|evidence| (family, evidence)))
        .collect()
}

/// TS `evidence_for`: hasOwnProperty lookup, `None` for unknown families.
pub fn historical_evidence(family: &str) -> Option<&'static RigEvidence> {
    HISTORICAL_RIG_EVIDENCE
        .iter()
        .find(|(key, _)| *key == family)
        .map(|(_, evidence)| evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordered_projection_matches_frozen_evidence() {
        let rows = ordered_historical_evidence().expect("all original families");
        assert_eq!(rows.len(), 9);
        assert_eq!(
            rows.iter().map(|(family, _)| *family).collect::<Vec<_>>(),
            HISTORICAL_PRESENTATION_ORDER
        );
        let raw: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/historical_evidence_frozen.json"
        ))
        .unwrap();
        for (family, evidence) in rows {
            assert_eq!(
                serde_json::to_value(evidence).unwrap(),
                raw["historical_rig_evidence"][family]
            );
        }
    }

    /// Parity against the frozen TS oracle fixture: every family, every field,
    /// compared directly against the captured JSON (no serde derive on the data).
    #[test]
    fn matches_frozen_ts_oracle() {
        let raw = include_str!("../tests/fixtures/historical_evidence_frozen.json");
        let value: serde_json::Value = serde_json::from_str(raw).expect("fixture json");
        let oracle = value["historical_rig_evidence"].as_object().expect("map");
        assert_eq!(oracle.len(), HISTORICAL_RIG_EVIDENCE.len(), "family count");
        for (family, e) in HISTORICAL_RIG_EVIDENCE {
            let o = &oracle[family];
            assert_eq!(
                e.bone_count,
                o["bone_count"].as_u64().unwrap() as u32,
                "{family} bone_count"
            );
            assert_eq!(
                e.reference_fingerprint,
                o["reference_fingerprint"].as_str().unwrap(),
                "{family} ref_fp"
            );
            assert_eq!(
                e.legacy_fingerprint,
                o["legacy_fingerprint"].as_str().unwrap(),
                "{family} legacy_fp"
            );
            assert_eq!(
                e.reference_model.path,
                o["reference_model"]["path"].as_str().unwrap(),
                "{family} ref_model.path"
            );
            assert_eq!(
                e.reference_model.sha256,
                o["reference_model"]["sha256"].as_str().unwrap(),
                "{family} ref_model.sha256"
            );
            assert_eq!(
                e.reference_template.path,
                o["reference_template"]["path"].as_str().unwrap(),
                "{family} ref_template.path"
            );
            assert_eq!(
                e.reference_template.sha256,
                o["reference_template"]["sha256"].as_str().unwrap(),
                "{family} ref_template.sha256"
            );
            assert_eq!(
                e.legacy_model.path,
                o["legacy_model"]["path"].as_str().unwrap(),
                "{family} legacy_model.path"
            );
            assert_eq!(
                e.legacy_model.sha256,
                o["legacy_model"]["sha256"].as_str().unwrap(),
                "{family} legacy_model.sha256"
            );
        }
    }

    #[test]
    fn lookup_is_by_key_and_refuses_unknown() {
        assert_eq!(historical_evidence("human").map(|e| e.bone_count), Some(66));
        assert_eq!(
            historical_evidence("fish").map(|e| e.reference_model.path),
            Some("assets/shark/model.glb")
        );
        assert!(historical_evidence("dragon").is_some());
        assert!(historical_evidence("nonexistent").is_none());
        assert!(historical_evidence("").is_none());
    }

    /// Dragon reuses the reference model path for legacy (frozen quirk — historical
    /// authoring used the concrete model, not a variation).
    #[test]
    fn dragon_legacy_reuses_reference_model() {
        let e = historical_evidence("dragon").expect("known");
        assert_eq!(e.legacy_model.path, e.reference_model.path);
        assert_eq!(e.legacy_model.sha256, e.reference_model.sha256);
    }
}
