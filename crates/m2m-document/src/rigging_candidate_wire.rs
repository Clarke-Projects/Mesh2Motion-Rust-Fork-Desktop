//! Explicit support/qualified path selection. Separate additive wire from
//! manual rigging_branch_wire: old descriptors, requests and Accept semantics
//! remain unchanged. No raw geometry/path/coordinates, discovery command,
//! implicit policy, proposal acceptance or caller-supplied path synthesis.
use crate::{managed_upload_policy::valid_lower_digest, rigging_branch_wire::Policy};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    ReviewSupport,
    PreviewCandidate,
}
impl Action {
    /// Native dispatcher may recognize these two exact new action strings
    /// BEFORE old manual BranchRequest parsing; all other strings are not
    /// candidate operations. This is classification, not authorization.
    pub fn recognizes(value: &str) -> bool {
        matches!(value, "review_support" | "preview_candidate")
    }
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreviewSelection {
    /// Exact worker-sealed digest from the currently reviewed support.
    pub candidate_digest: String,
    /// Exact original donor ID/slot, never infer by name or rank.
    pub donor_slot: usize,
    pub donor_bone_id: String,
    /// All six values are required, identical to the legacy manual metric
    /// policy. The sealed path remains owned only by the native review.
    pub policy: Policy,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_state_token: String,
    pub action: Action,
    pub expected_review_token: String,
    pub expected_source_generation: String,
    /// The original source_revision exposed by opened Branch Review, not
    /// the evolving application revision after support/preview operations.
    pub expected_source_revision: u64,
    /// Exact source component identifier from current support options.
    pub support_identifier: u32,
    /// Must be absent/null for review_support, complete for preview_candidate.
    pub preview: Option<PreviewSelection>,
}
impl Request {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !valid_lower_digest(&self.expected_state_token)
            || !valid_lower_digest(&self.expected_review_token)
            || !valid_lower_digest(&self.expected_source_generation)
        {
            return Err(
                "Require exact fresh state token, opened review token and source generation",
            );
        }
        if self.support_identifier >= 200_000 {
            return Err("Require exact bounded source component identifier");
        }
        if (self.action == Action::PreviewCandidate) != self.preview.is_some() {
            return Err(
                "Only preview_candidate requires a complete sealed path/donor/projection selection",
            );
        }
        if let Some(p) = &self.preview {
            if !valid_lower_digest(&p.candidate_digest)
                || p.donor_slot >= 256
                || p.donor_bone_id.is_empty()
                || p.donor_bone_id.len() > 1024
                || p.donor_bone_id.trim() != p.donor_bone_id
                || p.donor_bone_id.chars().any(char::is_control)
            {
                return Err("Require exact current sealed candidate digest and explicit original donor ID/slot");
            }
            p.policy.validate()?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    fn support() -> Value {
        json!({"expected_state_token":"1".repeat(64),"action":"review_support","expected_review_token":"2".repeat(64),"expected_source_generation":"3".repeat(64),"expected_source_revision":41,"support_identifier":0})
    }
    fn preview() -> Value {
        json!({"candidate_digest":"4".repeat(64),"donor_slot":0,"donor_bone_id":"fish-bone-0","policy":{"min_segment_length":0.01,"max_projection_distance":0.1,"distance_tie_tolerance":0.,"arclength_tolerance":0.,"equivalence_tolerance":0.,"fade_distance":0.05}})
    }
    fn valid(v: Value) -> bool {
        serde_json::from_value::<Request>(v).is_ok_and(|r| r.validate().is_ok())
    }
    #[test]
    fn support_and_preview_are_explicit_and_exclusive() {
        let mut s = support();
        assert!(valid(s.clone()));
        s["preview"] = preview();
        assert!(!valid(s.clone()));
        s["action"] = json!("preview_candidate");
        assert!(valid(s.clone()));
        for field in ["candidate_digest", "donor_slot", "donor_bone_id", "policy"] {
            let mut b = s.clone();
            b["preview"].as_object_mut().unwrap().remove(field);
            assert!(!valid(b));
        }
        for field in [
            "min_segment_length",
            "max_projection_distance",
            "distance_tie_tolerance",
            "arclength_tolerance",
            "equivalence_tolerance",
            "fade_distance",
        ] {
            let mut b = s.clone();
            b["preview"]["policy"]
                .as_object_mut()
                .unwrap()
                .remove(field);
            assert!(!valid(b));
        }
        for field in [
            "expected_state_token",
            "expected_review_token",
            "expected_source_generation",
            "expected_source_revision",
            "support_identifier",
            "action",
        ] {
            let mut b = s.clone();
            b.as_object_mut().unwrap().remove(field);
            assert!(!valid(b));
        }
        let mut b = s.clone();
        b["preview"] = Value::Null;
        assert!(!valid(b));
        for action in [
            "open",
            "preview",
            "accept",
            "undo",
            "redo",
            "cancel",
            "discard_source",
            "discover",
            "bind",
        ] {
            let mut b = support();
            b["action"] = json!(action);
            assert!(!valid(b));
            assert!(!Action::recognizes(action));
        }
        assert!(Action::recognizes("review_support") && Action::recognizes("preview_candidate"));
    }
    #[test]
    fn rejects_unknown_raw_payloads_bad_digests_and_policy() {
        for key in [
            "path",
            "file_name",
            "intent",
            "intents",
            "expected_proposal_token",
            "auto_apply",
            "donor_bone_id",
            "points",
        ] {
            let mut b = support();
            b[key] = json!("not allowed");
            assert!(!valid(b));
        }
        for key in [
            "expected_state_token",
            "expected_review_token",
            "expected_source_generation",
        ] {
            let mut b = support();
            b[key] = json!("A".repeat(64));
            assert!(!valid(b));
        }
        let mut b = support();
        b["expected_source_revision"] = json!(-1);
        assert!(!valid(b));
        let mut b = support();
        b["support_identifier"] = json!(200_000);
        assert!(!valid(b));
        let mut v = support();
        v["action"] = json!("preview_candidate");
        v["preview"] = preview();
        for (key, bad) in [
            ("candidate_digest", json!("D".repeat(64))),
            ("donor_slot", json!(256)),
            ("donor_bone_id", json!("\n")),
        ] {
            let mut b = v.clone();
            b["preview"][key] = bad;
            assert!(!valid(b));
        }
        let mut b = v.clone();
        b["preview"]["path"] = json!([1., 2., 3.]);
        assert!(!valid(b));
        let mut b = v.clone();
        b["preview"]["policy"]["fade_distance"] = json!(0.);
        assert!(!valid(b));
        let mut b = v;
        b["preview"]["policy"]["arclength_tolerance"] = json!(0.005);
        assert!(!valid(b));
    }
}
