//! Strict native adaptive-chain selection wire. No native solver types or
//! model names; current geometry and pose identity are checked by the host.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    SelectedChainsOnly,
    SelectedChainOverrideExistingMappedMotion,
}
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    UpperLeft,
    UpperRight,
    LowerLeft,
    LowerRight,
    Trunk,
    UpperAxial,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Parity {
    Proper,
    Reflected,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Axes {
    pub side: [f64; 3],
    pub up: [f64; 3],
    pub forward: [f64; 3],
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub source: Axes,
    pub target: Axes,
    pub expected_parity: Parity,
    /// Must be explicit true only after independent anatomical observation.
    pub independently_confirmed: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    pub role: Role,
    pub source_ids: Vec<String>,
    pub target_ids: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_state_token: String,
    pub scope: Scope,
    /// Full ordered stable joint IDs from current functional_chain_review.
    /// Empty selection with omitted/null frame explicitly clears policy.
    pub selections: Vec<Selection>,
    pub frame: Option<Frame>,
}
impl Request {
    pub fn valid(&self) -> bool {
        if self.expected_state_token.len() != 64
            || !self
                .expected_state_token
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
            || self.selections.len() > 6
        {
            return false;
        }
        if self.selections.is_empty() {
            return self.frame.is_none();
        }
        let Some(f) = self.frame else { return false };
        if !f.independently_confirmed
            || [
                f.source.side,
                f.source.up,
                f.source.forward,
                f.target.side,
                f.target.up,
                f.target.forward,
            ]
            .iter()
            .any(|a| a.iter().any(|v| !v.is_finite()) || a.iter().all(|v| *v == 0.))
        {
            return false;
        }
        let mut roles = BTreeSet::new();
        let mut src = BTreeSet::new();
        let mut tar = BTreeSet::new();
        self.selections.iter().all(|a| {
            roles.insert(a.role)
                && (2..=4096).contains(&a.source_ids.len())
                && (2..=4096).contains(&a.target_ids.len())
                && a.source_ids
                    .iter()
                    .all(|id| !id.is_empty() && id.len() <= 512 && src.insert(id.as_str()))
                && a.target_ids
                    .iter()
                    .all(|id| !id.is_empty() && id.len() <= 512 && tar.insert(id.as_str()))
                && src.len() <= 4096
                && tar.len() <= 4096
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn a() -> Axes {
        Axes {
            side: [1., 0., 0.],
            up: [0., 1., 0.],
            forward: [0., 0., 1.],
        }
    }
    #[test]
    fn explicit_scope_frame_and_clear() {
        let mut p = Request {
            expected_state_token: "a".repeat(64),
            scope: Scope::SelectedChainsOnly,
            selections: vec![Selection {
                role: Role::UpperLeft,
                source_ids: vec!["a".into(), "b".into()],
                target_ids: vec!["c".into(), "d".into()],
            }],
            frame: Some(Frame {
                source: a(),
                target: a(),
                expected_parity: Parity::Proper,
                independently_confirmed: true,
            }),
        };
        assert!(p.valid());
        p.frame.as_mut().unwrap().independently_confirmed = false;
        assert!(!p.valid());
        p.frame.as_mut().unwrap().independently_confirmed = true;
        p.selections.push(p.selections[0].clone());
        assert!(!p.valid());
        p.selections.clear();
        assert!(!p.valid());
        p.frame = None;
        assert!(p.valid());
        let mut v = serde_json::to_value(p).unwrap();
        v["automatic"] = serde_json::json!(true);
        assert!(serde_json::from_value::<Request>(v).is_err());
    }
}
