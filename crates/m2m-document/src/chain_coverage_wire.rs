//! Bounded read-only Retarget chain diagnostic request. No mutation operation.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[derive(
    Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord,
)]
#[serde(deny_unknown_fields)]
pub struct SourceFace {
    pub primitive: u32,
    pub triangle: u32,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub max_segment_length: f64,
    pub distal_corridor_radius: f64,
    pub min_tip_extension: f64,
    pub min_tail_mass_fraction: f64,
    pub max_off_axis_fraction: f64,
    pub tip_quantile: f64,
    pub max_forward_gap: f64,
    pub max_new_joints: usize,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_state_token: String,
    pub mesh_node: u32,
    /// Exact stable target bone IDs in parent-child order.
    pub path: Vec<String>,
    /// Explicit nonempty unique subset of path IDs.
    pub support_bones: Vec<String>,
    /// Omit for weight-only UNVERIFIED evidence. Supply only an explicitly
    /// confirmed intended source face selection; exact edge connectivity is
    /// independently checked natively. This is diagnostic, not authorization
    /// for a model change.
    pub confirmed_faces: Option<Vec<SourceFace>>,
    pub options: Options,
}
impl Request {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !crate::managed_upload_policy::valid_lower_digest(&self.expected_state_token) {
            return Err("exact current 64-hex Retarget state token required");
        }
        let valid_id = |s: &String| !s.is_empty() && s.len() <= 256;
        if !(2..=256).contains(&self.path.len()) || self.path.iter().any(|id| !valid_id(id)) {
            return Err("bounded exact stable target path IDs required");
        }
        let path = self.path.iter().collect::<BTreeSet<_>>();
        let support = self.support_bones.iter().collect::<BTreeSet<_>>();
        if path.len() != self.path.len()
            || support.is_empty()
            || support.len() != self.support_bones.len()
            || !support.is_subset(&path)
        {
            return Err("unique support IDs must be explicit subset of unique path IDs");
        }
        if self.confirmed_faces.as_ref().is_some_and(|faces| {
            faces.is_empty()
                || faces.len() > 1024
                || faces.iter().collect::<BTreeSet<_>>().len() != faces.len()
        }) {
            return Err("confirmed face selection must contain 1..1024 distinct source face IDs");
        }
        let o = self.options;
        if [
            o.max_segment_length,
            o.distal_corridor_radius,
            o.max_forward_gap,
        ]
        .iter()
        .any(|x| !(1e-6..=1e6).contains(x))
            || !(0. ..=1e6).contains(&o.min_tip_extension)
            || !(0. ..=1.).contains(&o.min_tail_mass_fraction)
            || !(0. ..=1.).contains(&o.max_off_axis_fraction)
            || !(0.5..=1.).contains(&o.tip_quantile)
            || o.max_new_joints > 128
        {
            return Err("invalid bounded chain diagnostic options");
        }
        // JSON string escaping can enlarge stable IDs; enforce serialized frame
        // headroom independently of element counts.
        if serde_json::to_vec(self).map_or(true, |bytes| bytes.len() > 192 * 1024) {
            return Err("chain diagnostic request exceeds bounded IPC payload");
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Request {
        Request {
            expected_state_token: "a".repeat(64),
            mesh_node: 7,
            path: vec!["a".into(), "b".into()],
            support_bones: vec!["b".into()],
            confirmed_faces: None,
            options: Options {
                max_segment_length: 0.1,
                distal_corridor_radius: 0.2,
                min_tip_extension: 0.025,
                min_tail_mass_fraction: 0.1,
                max_off_axis_fraction: 0.2,
                tip_quantile: 0.95,
                max_forward_gap: 0.05,
                max_new_joints: 30,
            },
        }
    }
    #[test]
    fn read_only_request_shape_bounds() {
        let mut r = request();
        assert!(r.validate().is_ok());
        r.support_bones.push("unknown".into());
        assert!(r.validate().is_err());
        let mut r = request();
        r.confirmed_faces = Some(vec![
            SourceFace {
                primitive: 0,
                triangle: 0
            };
            2
        ]);
        assert!(r.validate().is_err());
        let mut r = request();
        r.expected_state_token = "stale".into();
        assert!(r.validate().is_err());
        let mut r = request();
        r.options.tip_quantile = f64::NAN;
        assert!(r.validate().is_err());
        let mut r = request();
        r.options.max_new_joints = 129;
        assert!(r.validate().is_err());
    }
}
