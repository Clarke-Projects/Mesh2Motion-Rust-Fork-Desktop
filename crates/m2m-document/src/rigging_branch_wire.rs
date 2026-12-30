//! Dedicated explicit Create branch review; never an auto-discovery command.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
pub const MAX_REVIEW_BRANCHES: usize = 16;
pub const MAX_REVIEW_BATCH_JOINTS: usize = 128;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Open,
    Preview,
    Accept,
    Undo,
    Redo,
    Cancel,
    DiscardSource,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub name: String,
    pub world_position: [f64; 3],
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub min_segment_length: f64,
    pub max_projection_distance: f64,
    pub distance_tie_tolerance: f64,
    pub arclength_tolerance: f64,
    pub equivalence_tolerance: f64,
    pub fade_distance: f64,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    /// Exact pre-existing donor ID/slot from opened review.
    pub parent_bone_id: String,
    pub parent_slot: usize,
    pub instance: u32,
    pub primitive: u32,
    pub points: Vec<u32>,
    pub equivalent_points: Vec<Vec<u32>>,
    pub chain: Vec<Point>,
    pub policy: Policy,
}
impl Intent {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.parent_bone_id.is_empty()
            || self.parent_bone_id.len() > 1024
            || self.parent_slot >= 256
            || self.points.is_empty()
            || self.points.len() > 8192
            || self.equivalent_points.len() > 8192
            || !(2..=32).contains(&self.chain.len())
        {
            return Err("Bounded explicit donor, component and ordered branch required");
        }
        let points = self.points.iter().copied().collect::<BTreeSet<_>>();
        let mut eq = BTreeSet::new();
        if points.len() != self.points.len()
            || self.equivalent_points.iter().any(|g| {
                !(2..=64).contains(&g.len())
                    || g.iter().any(|p| !points.contains(p) || !eq.insert(*p))
            })
        {
            return Err("Duplicate, partial or invalid reviewed source point membership");
        }
        let mut names = BTreeSet::new();
        if self.chain.iter().any(|j| {
            j.name.is_empty()
                || j.name.len() > 128
                || j.name.trim() != j.name
                || j.name.chars().any(char::is_control)
                || !names.insert(j.name.as_str())
                || j.world_position
                    .iter()
                    .any(|v| !v.is_finite() || v.abs() > 1000.)
        }) {
            return Err("Finite absolute world positions and distinct exact joint names required");
        }
        self.policy.validate()
    }
}
impl Policy {
    /// Shared identical manual/candidate projection metric admission; wire
    /// shape and bounds of the legacy Intent are unchanged.
    pub fn validate(&self) -> Result<(), &'static str> {
        let p = self;
        if [
            p.min_segment_length,
            p.max_projection_distance,
            p.distance_tie_tolerance,
            p.arclength_tolerance,
            p.equivalence_tolerance,
            p.fade_distance,
        ]
        .iter()
        .any(|n| !n.is_finite() || *n < 0. || *n > 1000.)
            || p.min_segment_length <= 0.
            || p.fade_distance <= 0.
            || p.arclength_tolerance >= p.min_segment_length / 2.
        {
            return Err("Invalid explicit projection or base fade policy");
        }
        Ok(())
    }
}
/// Bound independent intents; actual native transaction validates source
/// ownership and overlap against the immutable reviewed mesh.
pub fn validate_batch(intents: &[Intent]) -> Result<(), &'static str> {
    if intents.is_empty() || intents.len() > MAX_REVIEW_BRANCHES {
        return Err("Supply one to sixteen explicitly reviewed branch intents");
    }
    let mut joints = 0usize;
    for intent in intents {
        intent.validate()?;
        joints = joints
            .checked_add(intent.chain.len())
            .ok_or("Batch joint budget exceeded")?;
        if joints > MAX_REVIEW_BATCH_JOINTS {
            return Err("Batch joint budget exceeded");
        }
    }
    Ok(())
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_state_token: String,
    pub action: Action,
    pub expected_review_token: Option<String>,
    pub expected_proposal_token: Option<String>,
    /// Legacy single-component preview. Mutually exclusive with intents.
    pub intent: Option<Intent>,
    /// Ordered atomic disjoint-component preview, never automatic discovery.
    pub intents: Option<Vec<Intent>>,
}
impl Request {
    pub fn validate(&self) -> Result<(), &'static str> {
        use crate::managed_upload_policy::valid_lower_digest;
        use Action::*;
        if !valid_lower_digest(&self.expected_state_token)
            || (self.action != Open) != self.expected_review_token.is_some()
            || matches!(self.action, Accept | Undo | Redo) != self.expected_proposal_token.is_some()
            || (self.action == Preview) != (self.intent.is_some() || self.intents.is_some())
            || (self.intent.is_some() && self.intents.is_some())
            || self
                .expected_review_token
                .as_ref()
                .is_some_and(|s| !valid_lower_digest(s))
            || self
                .expected_proposal_token
                .as_ref()
                .is_some_and(|s| !valid_lower_digest(s))
        {
            return Err("Require fresh state token, exact opened review/proposal tokens by action, and exactly one of intent or intents only for preview");
        }
        if let Some(i) = &self.intent {
            i.validate()?;
        }
        if let Some(items) = &self.intents {
            validate_batch(items)?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn single_and_batch_are_exclusive_and_preview_only() {
        let intent = serde_json::json!({
            "parent_bone_id":"id", "parent_slot":0, "instance":0, "primitive":0,
            "points":[1], "equivalent_points":[],
            "chain":[{"name":"a","world_position":[0.,1.,0.]},{"name":"b","world_position":[0.,2.,0.]}],
            "policy":{"min_segment_length":0.1,"max_projection_distance":1.,
                "distance_tie_tolerance":0.,"arclength_tolerance":0.,
                "equivalence_tolerance":0.,"fade_distance":0.2}
        });
        let mut r = serde_json::from_value::<Request>(serde_json::json!({
            "expected_state_token":"1".repeat(64),"action":"preview",
            "expected_review_token":"2".repeat(64),"intent":intent
        }))
        .unwrap();
        assert!(r.validate().is_ok());
        r.intents = Some(vec![r.intent.clone().unwrap()]);
        assert!(r.validate().is_err());
        r.intent = None;
        assert!(r.validate().is_ok());
        let item = r.intents.as_ref().unwrap()[0].clone();
        r.intents = Some(vec![]);
        assert!(r.validate().is_err());
        r.intents = Some(vec![item.clone(); MAX_REVIEW_BRANCHES + 1]);
        assert!(r.validate().is_err());
        let mut long = item.clone();
        long.chain = (0..32)
            .map(|i| Point {
                name: format!("j{i}"),
                world_position: [0., i as f64, 0.],
            })
            .collect();
        r.intents = Some(vec![long; 5]);
        assert!(r.validate().is_err());
        r.intents = Some(vec![item]);
        r.action = Action::Cancel;
        assert!(r.validate().is_err());
        r.intents = None;
        assert!(r.validate().is_ok());
    }
    #[test]
    fn exact_action_and_tokens() {
        let mut r = Request {
            expected_state_token: "1".repeat(64),
            action: Action::Open,
            expected_review_token: None,
            expected_proposal_token: None,
            intent: None,
            intents: None,
        };
        assert!(r.validate().is_ok());
        r.action = Action::Accept;
        assert!(r.validate().is_err());
        r.expected_review_token = Some("2".repeat(64));
        assert!(r.validate().is_err());
        r.expected_proposal_token = Some("3".repeat(64));
        assert!(r.validate().is_ok());
        r.action = Action::Preview;
        assert!(r.validate().is_err());
        assert!(serde_json::from_value::<Request>(serde_json::json!({"expected_state_token":"1".repeat(64),"action":"open","auto_discover":true})).is_err());
    }
}
