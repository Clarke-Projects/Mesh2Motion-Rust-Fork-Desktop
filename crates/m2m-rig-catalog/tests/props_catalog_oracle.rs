//! Full-catalog parity against the frozen legacy TS `PropCatalog` oracle
//! (M2M-035 ledger row 136, Hermes props lane).
//!
//! The frozen oracle was captured from the ACTUAL TypeScript service
//! (pinned three ^0.187.0, vitest 5.1.0, Node 26) over the shipped manifest —
//! see `coordination/reports/M2M-035-PROP-CATALOG/`. Every one of the 48
//! definitions is compared field-for-field (identity, display name, category,
//! paths, offsets, mount-offset structure, ordering), plus the warning set.

use m2m_rig_catalog::props::{project_catalog, PropSide, PropsManifest};

const FIXTURE: &str = include_str!("fixtures/props_manifest.json");
const ORACLE: &str = include_str!("fixtures/propcatalog_oracle_frozen.json");

#[derive(serde::Deserialize)]
struct MountOffset {
    along_hand: f64,
    below_palm: f64,
    /// TS `Euler` serialized as [x, y, z, order] (mixed array).
    rotation: Vec<serde_json::Value>,
}

#[derive(serde::Deserialize)]
struct DefaultOffsets {
    left: MountOffset,
    right: MountOffset,
}

#[derive(serde::Deserialize)]
struct OracleDefinition {
    id: String,
    display_name: String,
    category: String,
    asset_path: String,
    preview_path: String,
    model_offset_y: f64,
    default_mount_offsets: DefaultOffsets,
    rig_mount_offsets_keys: Vec<String>,
}

#[derive(serde::Deserialize)]
struct OracleFile {
    supported_skeleton_types: Vec<String>,
    warning_count: usize,
    warnings: Vec<String>,
    definition_count: usize,
    definitions: Vec<OracleDefinition>,
}

fn assert_mount_offset_matches(
    rust: &m2m_rig_catalog::props::MountOffset,
    oracle: &MountOffset,
    id: &str,
) {
    assert_eq!(rust.along_hand, oracle.along_hand, "{id}: along_hand");
    assert_eq!(rust.below_palm, oracle.below_palm, "{id}: below_palm");
    // Identity Euler: [0, 0, 0, 'XYZ'].
    assert_eq!(oracle.rotation.len(), 4, "{id}: Euler shape");
    for (index, value) in oracle.rotation.iter().take(3).enumerate() {
        assert_eq!(value.as_f64(), Some(0.0), "{id}: Euler axis {index}");
    }
    assert_eq!(
        oracle.rotation[3].as_str(),
        Some("XYZ"),
        "{id}: Euler order"
    );
    assert_eq!(rust.rotation, [0.0, 0.0, 0.0], "{id}: rotation");
}

#[test]
fn full_catalog_matches_frozen_ts_oracle() {
    let manifest: PropsManifest = serde_json::from_str(FIXTURE).expect("fixture manifest parses");
    assert_eq!(
        manifest.props.len(),
        48,
        "shipped manifest carries 48 props"
    );

    let result = project_catalog(&manifest);
    let oracle: OracleFile = serde_json::from_str(ORACLE).expect("frozen oracle parses");

    // Static supported list.
    assert_eq!(oracle.supported_skeleton_types, vec!["human", "kaiju"]);

    // Warnings: the shipped manifest contains every configured name -> none.
    // The oracle's warning LIST is compared as data (not just the count).
    assert_eq!(oracle.warning_count, result.warnings.len());
    assert_eq!(result.warnings, oracle.warnings, "warning set parity");

    // Ordering + count.
    assert_eq!(result.definitions.len(), oracle.definition_count);
    assert_eq!(result.definitions.len(), 48);

    for (definition, expected) in result.definitions.iter().zip(&oracle.definitions) {
        assert_eq!(definition.id, expected.id, "order/identity");
        assert_eq!(
            definition.display_name, expected.display_name,
            "{}: display_name",
            expected.id
        );
        assert_eq!(
            definition.category, expected.category,
            "{}: category",
            expected.id
        );
        assert_eq!(
            definition.asset_path, expected.asset_path,
            "{}: asset_path",
            expected.id
        );
        assert_eq!(
            definition.preview_path, expected.preview_path,
            "{}: preview_path",
            expected.id
        );
        assert_eq!(
            definition.model_offset_y, expected.model_offset_y,
            "{}: model_offset_y",
            expected.id
        );

        let left = definition
            .default_mount_offsets
            .get(&PropSide::Left)
            .expect("left default");
        let right = definition
            .default_mount_offsets
            .get(&PropSide::Right)
            .expect("right default");
        assert_mount_offset_matches(left, &expected.default_mount_offsets.left, &expected.id);
        assert_mount_offset_matches(right, &expected.default_mount_offsets.right, &expected.id);

        // TS initialises rig_mount_offsets {} and the projection never fills it.
        assert!(
            definition.rig_mount_offsets.is_empty(),
            "{}: rig offsets empty",
            expected.id
        );
        assert!(
            expected.rig_mount_offsets_keys.is_empty(),
            "{}: oracle rig keys",
            expected.id
        );
    }
}

#[test]
fn shipped_props_catalog_equals_actual_source_projection_and_is_immutable() {
    use m2m_rig_catalog::props::shipped_props_catalog;
    let actual: PropsManifest = serde_json::from_str(include_str!(
        "../../../native-assets/assets/props_manifest.json"
    ))
    .unwrap();
    let shipped = shipped_props_catalog().unwrap();
    assert_eq!(shipped, &project_catalog(&actual));
    assert!(std::ptr::eq(shipped, shipped_props_catalog().unwrap()));
    assert_eq!(shipped.definitions.len(), 48);
    assert_eq!(
        shipped,
        &project_catalog(&serde_json::from_str(FIXTURE).unwrap())
    );
}
