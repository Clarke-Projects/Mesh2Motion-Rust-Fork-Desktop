//! Explicit Create reference-fit and geometry chain review wire operations.
//! The native GUI worker retains source and preview authority.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    AutoFitTemplate,
    SuggestGeometry,
    PreviewChain,
    AcceptChain,
    CancelReview,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub chain_index: usize,
    /// Full ordered chain including its locked endpoints, not just interior
    /// proposal rows. The host checks exact membership against current review.
    pub joint_indices: Vec<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_state_token: String,
    pub action: Action,
    pub expected_source_generation: Option<String>,
    pub selection: Option<Selection>,
}

impl Request {
    pub fn validate(&self) -> Result<(), &'static str> {
        use Action::*;
        use crate::managed_upload_policy::valid_lower_digest;
        if !valid_lower_digest(&self.expected_state_token) {
            return Err("Exact current Create state token required");
        }
        let needs_generation = matches!(self.action, PreviewChain | AcceptChain | CancelReview);
        if needs_generation != self.expected_source_generation.is_some()
            || self.expected_source_generation.as_ref().is_some_and(|s| !valid_lower_digest(s))
        {
            return Err("Exact review generation is required only for preview, accept and cancel");
        }
        if matches!(self.action, PreviewChain | AcceptChain) != self.selection.is_some() {
            return Err("Preview and accept require the full exact ordered chain selection");
        }
        if let Some(s) = &self.selection {
            let distinct = s.joint_indices.iter().copied().collect::<BTreeSet<_>>();
            if s.chain_index >= 128 || !(3..=128).contains(&s.joint_indices.len())
                || distinct.len() != s.joint_indices.len()
                || s.joint_indices.iter().any(|&i| i >= 4096)
            {
                return Err("Bounded exact ordered chain with distinct joint indices required");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exact_action_scope_and_generation_fields() {
        let token = "1".repeat(64);
        let generation = "2".repeat(64);
        let mut r = Request { expected_state_token: token.clone(), action: Action::AutoFitTemplate,
            expected_source_generation: None, selection: None };
        assert!(r.validate().is_ok());
        r.action = Action::SuggestGeometry;
        assert!(r.validate().is_ok());
        r.action = Action::PreviewChain;
        assert!(r.validate().is_err());
        r.expected_source_generation = Some(generation.clone());
        assert!(r.validate().is_err());
        r.selection = Some(Selection { chain_index: 0, joint_indices: vec![4,1,7] });
        assert!(r.validate().is_ok());
        r.action = Action::AcceptChain;
        assert!(r.validate().is_ok());
        r.selection.as_mut().unwrap().joint_indices = vec![4,1,1];
        assert!(r.validate().is_err());
        r.action = Action::CancelReview;
        assert!(r.validate().is_err());
        r.selection = None;
        assert!(r.validate().is_ok());
        r.expected_source_generation = Some("A".repeat(64));
        assert!(r.validate().is_err());
        assert!(serde_json::from_value::<Request>(json!({"expected_state_token":token,"action":"bind"})).is_err());
        assert!(serde_json::from_value::<Request>(json!({"expected_state_token":token,"action":"suggest_geometry","apply":true})).is_err());
        assert!(serde_json::from_value::<Request>(json!({"expected_state_token":token,"action":"preview_chain","expected_source_generation":generation,"selection":{"chain_index":0,"joint_indices":[1,2,3],"positions":[]}})).is_err());
    }
}
