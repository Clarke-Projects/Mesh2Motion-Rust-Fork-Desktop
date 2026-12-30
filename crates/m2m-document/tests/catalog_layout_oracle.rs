use m2m_document::catalog_layout as c;
use serde_json::{json, Value};
#[test]
fn actual_legacy_catalog_layout() {
    let root: Value =
        serde_json::from_str(include_str!("fixtures/catalog-layout-actual-original.json")).unwrap();
    let cases = root["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 363);
    for case in cases {
        let i = &case["input"];
        let n = |key: &str| i[key].as_f64().unwrap();
        let width = c::effective_width(n("width"), 10.);
        let desired = i["desired"].as_f64().unwrap_or(0.);
        let cols = c::columns(width, desired, 103., 4.);
        let (w, h) = if desired > 0. && width > 0. {
            let w = c::adaptive_width(width, cols, 4.);
            (w, c::adaptive_height(w))
        } else {
            (103., 160.)
        };
        let over = c::overscan(n("overscan"));
        let rh = h + 4.;
        let total = c::total_height(n("count"), cols, rh, 4.);
        let first = c::first_index(n("scroll"), rh, over, cols);
        let last = c::last_index(n("height"), rh, over, cols, n("count"), first);
        let tiles:Vec<Value>=((first as usize)..(last as usize)).map(|idx| {
   let f=idx as f64;
   json!({"id":idx,"left":(f%cols*(w+4.)) as i64,"top":((f/cols).floor()*rh) as i64,"width":w as i64,"height":h as i64})
  }).collect();
        let expected = &case["output"];
        for (key, value) in [
            ("columns", cols),
            ("width", w),
            ("height", h),
            ("overscan", over),
            ("total", total),
            (
                "firstVisible",
                c::first_visible(n("scroll"), rh, cols, n("count")),
            ),
            ("footerTop", total),
        ] {
            assert_eq!(expected[key].as_f64().unwrap(), value, "{key} input={i}");
        }
        assert_eq!(expected["tiles"], json!(tiles), "{i}");
    }
}
