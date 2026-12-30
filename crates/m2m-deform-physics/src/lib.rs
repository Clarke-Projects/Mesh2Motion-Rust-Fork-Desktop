//! Optional native deformable-physics components. First qualified slice:
//! the pinned tinyNeDO elastic rod gradient kernel. This crate is not yet a
//! complete rod or cloth solver and is not wired to the normal app.
pub mod broadphase;
pub mod broadphase_support;
pub mod conformance;
pub mod coupled;
pub mod dat;
pub mod forward;
pub mod gradient;
pub mod mesh_build;
pub mod intrinsic_rod_bend;
pub mod kinematic_contact;
pub mod prepare;
pub mod rod;
pub mod rod_strain;
pub mod simulation;
pub mod step;
pub mod reviewed_cloth;
pub mod reviewed_rod_material;
pub const UPSTREAM_REVISION: &str = "4add69b0a58375a8cace0a77036ca5d99e071dfa";
pub const PINNED_FP32_WEIGHTS: &[u8] =
    include_bytes!("../third_party/tiny_nedo/weights/tiny_nedo_v3_w32.f32.bin");

pub mod intrinsic_rod_scatter;
