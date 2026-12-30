//! Read-only application phase policy. The host observes lifecycle flags;
//! Rust owns priority and the empty observation defaults. No permission,
//! transport, session lifecycle or sequence authority is changed.
use serde_json::{json, Value};

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Closed,
    Fatal,
    Uninitialized,
    Degraded,
    Ready,
    Loading,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Fatal => "fatal",
            Self::Uninitialized => "uninitialized",
            Self::Degraded => "degraded",
            Self::Ready => "ready",
            Self::Loading => "loading",
        }
    }
}

/// Bits in observed order: session closed, observation closed, fatal,
/// attached, context lost, loop stopped, first frame, loaded model.
pub fn derive_phase(flags: u32) -> Option<Phase> {
    if flags > 255 {
        return None;
    }
    Some(if flags & 3 != 0 {
        Phase::Closed
    } else if flags & 4 != 0 {
        Phase::Fatal
    } else if flags & 8 == 0 {
        Phase::Uninitialized
    } else if flags & 48 != 0 {
        Phase::Degraded
    } else if flags & 192 == 192 {
        Phase::Ready
    } else {
        Phase::Loading
    })
}

pub fn empty_observation() -> Value {
    json!({
        "page": "unknown", "version": "unknown", "build": "unknown",
        "diagnostics_enabled": false, "engine_attached": false,
        "first_frame_rendered": false, "has_loaded_model": false,
        "active_meshes": 0, "vertex_count": 0, "renderer_created": false,
        "context_lost": false, "render_loop_stopped": false, "render_failures": 0,
        "canvas_width": 0, "canvas_height": 0,
        "rigs": [], "animations": [], "scene": null
    })
}
