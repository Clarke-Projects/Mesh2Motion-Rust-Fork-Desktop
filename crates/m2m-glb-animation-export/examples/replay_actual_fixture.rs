//! Test-only independent Three/Blender readback fixture producer. Binary GLB
//! stdout only; caller selects explicit disposable output path by redirecting.
#[path = "../tests/support/mod.rs"]
#[allow(dead_code)]
mod support;
use m2m_glb_animation_export::write_animation_glb;
use std::io::Write;
fn main() {
    let arg = std::env::args().nth(1).expect("004z or c4 fixture");
    let expected = support::reference(match arg.as_str() {
        "004z" => support::REF_004Z,
        "c4" => support::REF_C4,
        _ => panic!("unknown fixture"),
    });
    let clip = if arg == "004z" {
        support::prepared_004z(&expected)
    } else {
        support::prepared_c4(&expected)
    };
    let data = write_animation_glb(&support::trusted(&expected), &[clip]).unwrap();
    std::io::stdout().write_all(&data).unwrap();
}
