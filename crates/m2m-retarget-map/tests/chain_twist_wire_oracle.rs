use m2m_retarget_map::rig_assembly_wire::run_chain_twist_wire;
use serde_json::Value;

#[test]
fn actual_legacy_chain_twist_domain_wire() {
    let frozen: Value =
        serde_json::from_str(include_str!("fixtures/chain_twist_actual_original.json")).unwrap();
    let cases = frozen["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 12);
    let intrinsic: Value = serde_json::from_str(include_str!(
        "fixtures/chain_twist_intrinsic_observations.json"
    ))
    .unwrap();
    let observations = intrinsic["observations"].as_array().unwrap();
    assert_eq!(observations.len(), cases.len());
    for (c, observation) in cases.iter().zip(observations) {
        let mut request = c["input"].clone();
        assert_eq!(request["angle"], observation["angle"]);
        request["half_sin"] = observation["half_sin"].clone();
        request["half_cos"] = observation["half_cos"].clone();
        let i = &request;
        let result: Value =
            serde_json::from_slice(&run_chain_twist_wire(&serde_json::to_vec(i).unwrap()).unwrap())
                .unwrap();
        let angle = f64::from_bits(u64::from_str_radix(i["angle"].as_str().unwrap(), 16).unwrap());
        if angle == 0.0 {
            assert!(result.is_null());
            assert_eq!(i["working"], c["output"]);
            continue;
        }
        let idx = i["start"].as_u64().unwrap() as usize;
        assert_eq!(result["index"], i["start"]);
        let mut reconstructed = i["working"].clone();
        reconstructed["joints"][idx]["local"]["rot"] = result["rot"].clone();
        assert_eq!(reconstructed, c["output"], "{}", c["name"]);
    }
}
#[test]
fn invalid_topology_and_index_refuse() {
    let frozen: Value =
        serde_json::from_str(include_str!("fixtures/chain_twist_actual_original.json")).unwrap();
    let mut i = frozen["cases"][2]["input"].clone();
    let intrinsic: Value = serde_json::from_str(include_str!(
        "fixtures/chain_twist_intrinsic_observations.json"
    ))
    .unwrap();
    let observation = &intrinsic["observations"][2];
    i["half_sin"] = observation["half_sin"].clone();
    i["half_cos"] = observation["half_cos"].clone();
    i["working"]["joints"][0]["pindex"] = Value::from(0);
    assert!(run_chain_twist_wire(&serde_json::to_vec(&i).unwrap()).is_err());
    i = frozen["cases"][2]["input"].clone();
    i["half_sin"] = observation["half_sin"].clone();
    i["half_cos"] = observation["half_cos"].clone();
    i["start"] = Value::from(-1);
    assert!(run_chain_twist_wire(&serde_json::to_vec(&i).unwrap()).is_err());
}
