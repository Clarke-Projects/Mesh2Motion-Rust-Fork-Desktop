//! Native GTK host. The Rust catalog and renderer remain the actual owners
//! of the shipped model data and viewport. No scratch directories or
//! simulated IPC status are used by this crate.
pub mod author;
pub mod author_gizmo_meshes;
pub mod author_gizmo_viewport;
pub mod author_library;
pub mod author_manipulation;
pub mod author_manipulation_gizmo;
pub mod author_manipulation_host;
pub mod author_view;
pub mod catalog;
pub mod chain_coverage_native;
pub mod source_face_native;
pub mod chain_coverage_ui;
pub mod explore;
pub mod import_scene;
pub mod poster;
pub mod remix_core;
pub mod remix_ui;
pub mod retarget;
pub mod retarget_view;
pub mod rigging;
pub mod rigging_edit;
pub mod rigging_view;
pub mod rigging_weights;
pub mod settings;
pub mod source_animation;
pub mod viewport;

pub mod app_state;
pub mod managed_artifact;
pub mod managed_incoming;
pub mod mcp;
pub mod mcp_controller;
pub mod mcp_ui;

pub mod animation_ingress;
pub mod display_adjustment;
pub mod display_export;
pub mod fbx_export;
mod file_access;
mod scoped_fs;
pub mod full_glb_export;
pub mod gltf_ingress;
mod morph_surface;
pub mod native_materials;
pub mod observation_ipc;
pub mod persistence;
pub mod pose_capture;
pub mod props;
pub mod workshop;

pub mod retarget_seam_review;
pub mod seam_review_ui;

pub mod retarget_seam_metrics;

pub mod retarget_refinement;
pub mod retarget_pose_refinement;
