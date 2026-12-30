use m2m_retarget_map::wire::{calculate_wire, WireError, MAX_WIRE_BYTES};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[test]
fn actual_pinned_graphs_through_exact_json_wire() {
    let corpus: Value = serde_json::from_str(include_str!("fixtures/ts-oracle.json")).unwrap();
    let mut total = 0;
    for case in corpus["mappings"].as_array().unwrap() {
        let source = &corpus["rigs"][case["source"].as_str().unwrap()]["graph"];
        let target = &corpus["rigs"][case["target"].as_str().unwrap()]["graph"];
        let raw = json!({"state_token":TOKEN,"source":source,"target":target}).to_string();
        let receipt = calculate_wire(&raw).unwrap();
        assert_eq!(receipt.state_token, TOKEN);
        assert_eq!(
            receipt.request_sha256,
            Sha256::digest(raw.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        assert_eq!(receipt.mapping_type, case["type"].as_str().unwrap());
        assert_eq!(receipt.source_count, source.as_array().unwrap().len());
        assert_eq!(receipt.target_count, target.as_array().unwrap().len());
        let pairs = receipt
            .pairs
            .iter()
            .map(|p| [p.target, p.source])
            .collect::<Vec<_>>();
        let expected = serde_json::from_value::<Vec<[u32; 2]>>(case["pairs"].clone()).unwrap();
        assert_eq!(pairs, expected);
        total += pairs.len();
    }
    assert_eq!(total, 944);
}
#[test]
fn invalid_wire_and_graph_return_no_mapping_receipt() {
    let node = json!({"id":1,"name":"root","parent":null});
    let good = json!({"state_token":TOKEN,"source":[node.clone()],"target":[node.clone()]});
    let mut wrong = good.clone();
    wrong["state_token"] = json!("bad");
    assert_eq!(
        calculate_wire(&wrong.to_string()),
        Err(WireError::InvalidStateToken)
    );
    let mut wrong = good.clone();
    wrong["target"][0]["extra"] = json!(true);
    assert_eq!(
        calculate_wire(&wrong.to_string()),
        Err(WireError::Malformed)
    );
    let mut missing = good.clone();
    missing["target"][0]
        .as_object_mut()
        .unwrap()
        .remove("parent");
    assert_eq!(
        calculate_wire(&missing.to_string()),
        Err(WireError::Malformed)
    );
    let mut wrong = good.clone();
    wrong["source"][0]["parent"] = json!(3);
    assert!(matches!(
        calculate_wire(&wrong.to_string()),
        Err(WireError::Graph(_))
    ));
    assert_eq!(
        calculate_wire(&" ".repeat(MAX_WIRE_BYTES + 1)),
        Err(WireError::TooLarge)
    );
    // Whitespace changes exact request bytes, not semantic result.
    let a = calculate_wire(&good.to_string()).unwrap();
    assert_eq!(
        a.request_sha256,
        "bf07dce2598d64ccd363ea4f86f0b56deb36e312402f3fce61e3b8d3e14776f0"
    );
    let b = calculate_wire(&format!(" {}", good)).unwrap();
    assert_ne!(a.request_sha256, b.request_sha256);
    assert_eq!(a.pairs, b.pairs);
}
