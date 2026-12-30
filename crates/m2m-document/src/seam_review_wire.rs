//! Retarget source seam read/review and explicit ephemeral quality evaluation.
//! No repair apply, file export or source mutation operation.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub source_sha256: String,
    pub node: u32,
    pub binding: u32,
    pub mesh: u32,
    pub primitive: u32,
    pub mesh_primitive: u32,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub members: Vec<u32>,
    pub copy_from: u32,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Candidate {
    Authority {
        choices: Vec<Choice>,
    },
    Reconcile {
        groups: Vec<Vec<u32>>,
        editable: Vec<u32>,
        iterations: usize,
    },
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Evaluation {
    pub clip_ids: Vec<String>,
    pub candidate: Candidate,
}
impl Evaluation {
    pub fn validate(&self) -> Result<(), &'static str> {
        use std::collections::BTreeSet;
        let sorted = |m: &[u32]| (2..=64).contains(&m.len()) && m.windows(2).all(|p| p[0] < p[1]);
        let mut ids = BTreeSet::new();
        if !(1..=8).contains(&self.clip_ids.len())
            || self
                .clip_ids
                .iter()
                .any(|id| id.is_empty() || id.len() > 160 || !ids.insert(id))
        {
            return Err("Choose 1–8 distinct exact source clip IDs");
        }
        let mut points = BTreeSet::new();
        match &self.candidate {
            Candidate::Authority { choices }
                if (1..=16).contains(&choices.len())
                    && choices.iter().all(|c| {
                        sorted(&c.members)
                            && c.members.contains(&c.copy_from)
                            && c.members.iter().all(|v| points.insert(*v))
                    }) =>
            {
                Ok(())
            }
            Candidate::Reconcile {
                groups,
                editable,
                iterations,
            } if (1..=16).contains(&groups.len())
                && (2..=128).contains(&editable.len())
                && editable.windows(2).all(|p| p[0] < p[1])
                && (1..=128).contains(iterations)
                && groups.iter().all(|g| {
                    sorted(g) && g.iter().all(|v| editable.contains(v) && points.insert(*v))
                }) =>
            {
                Ok(())
            }
            _ => Err("Explicit exact disjoint seam groups, bounded region and authority required"),
        }
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobAction {
    Poll,
    Cancel,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct JobControl {
    pub job_id: u64,
    pub action: JobAction,
}
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub expected_state_token: String,
    /// Omit to discover exact accepted source scopes.
    pub scope: Option<Scope>,
    /// Exact sorted group membership from a fresh group page. Supply only to
    /// read authority rows for that group, never to choose or apply a repair.
    pub members: Option<Vec<u32>>,
    /// Offset in the corresponding scope/group/authority inventory.
    pub offset: Option<usize>,
    /// Limits: scope inventory 1–64; groups 1–16; authority rows 1–8.
    pub limit: Option<usize>,
    /// Ephemeral private candidate evaluation; requires scope, no paging.
    pub evaluate: Option<Evaluation>,
    /// Poll/cancel the exact private job from the originating MCP session.
    /// Reuse the state token returned by the original submit receipt.
    pub job: Option<JobControl>,
}
impl Request {
    pub fn page(&self) -> (usize, usize) {
        (
            self.offset.unwrap_or(0),
            self.limit.unwrap_or(if self.members.is_some() {
                8
            } else if self.scope.is_some() {
                16
            } else {
                64
            }),
        )
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if !crate::managed_upload_policy::valid_lower_digest(&self.expected_state_token) {
            return Err("exact current native Retarget state token required");
        }
        if let Some(job) = &self.job {
            if job.job_id == 0
                || self.scope.is_some()
                || self.members.is_some()
                || self.offset.is_some()
                || self.limit.is_some()
                || self.evaluate.is_some()
            {
                return Err(
                    "Exact private seam job poll/cancel without other mode inputs required",
                );
            }
            return Ok(());
        }
        if let Some(eval) = &self.evaluate {
            if self
                .scope
                .as_ref()
                .is_none_or(|s| !crate::managed_upload_policy::valid_lower_digest(&s.source_sha256))
                || self.members.is_some()
                || self.offset.is_some()
                || self.limit.is_some()
            {
                return Err("Private evaluation requires exact source scope without page inputs");
            }
            return eval.validate();
        }
        let (offset, limit) = self.page();
        match (&self.scope, &self.members) {
            (None, None) if offset <= 1024 && (1..=64).contains(&limit) => Ok(()),
            (None, _) => Err("scope discovery requires no group members and bounded scope page"),
            (Some(s), m) => {
                if !crate::managed_upload_policy::valid_lower_digest(&s.source_sha256) {
                    return Err("exact source scope SHA-256 required");
                }
                if let Some(m) = m {
                    if !(2..=64).contains(&m.len())
                        || m.windows(2).any(|p| p[0] >= p[1])
                        || offset > m.len()
                        || !(1..=8).contains(&limit)
                    {
                        return Err("exact sorted distinct group membership and bounded authority row page required");
                    }
                } else if offset > 200_000 || !(1..=16).contains(&limit) {
                    return Err("bounded exact seam group page required");
                }
                Ok(())
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn req() -> Request {
        Request {
            expected_state_token: "a".repeat(64),
            scope: None,
            members: None,
            offset: None,
            limit: None,
            evaluate: None,
            job: None,
        }
    }
    fn scope() -> Scope {
        Scope {
            source_sha256: "b".repeat(64),
            node: 4,
            binding: 1,
            mesh: 2,
            primitive: 5,
            mesh_primitive: 0,
        }
    }
    #[test]
    fn request_modes_and_caps() {
        let mut r = req();
        assert!(r.validate().is_ok());
        assert_eq!(r.page(), (0, 64));
        r.members = Some(vec![2, 4]);
        assert!(r.validate().is_err());
        r.scope = Some(scope());
        assert!(r.validate().is_ok());
        assert_eq!(r.page(), (0, 8));
        r.members = Some(vec![4, 2]);
        assert!(r.validate().is_err());
        r.members = Some(vec![2, 2]);
        assert!(r.validate().is_err());
        r.members = None;
        assert_eq!(r.page(), (0, 16));
        r.limit = Some(17);
        assert!(r.validate().is_err());
        r.limit = None;
        r.scope.as_mut().unwrap().source_sha256 = "bad".into();
        assert!(r.validate().is_err());
    }
    #[test]
    fn no_repair_inputs_in_wire() {
        let mut json = serde_json::to_value(req()).unwrap();
        json["copy_from"] = serde_json::json!(4);
        assert!(serde_json::from_value::<Request>(json).is_err());
    }
    #[test]
    fn explicit_evaluation_modes_refuse_stale_or_ambiguous_request() {
        let mut r = req();
        r.evaluate = Some(Evaluation {
            clip_ids: vec!["Bow".into()],
            candidate: Candidate::Authority {
                choices: vec![Choice {
                    members: vec![2, 9],
                    copy_from: 9,
                }],
            },
        });
        assert!(r.validate().is_err());
        r.scope = Some(scope());
        assert!(r.validate().is_ok());
        r.limit = Some(1);
        assert!(r.validate().is_err());
        r.limit = None;
        r.evaluate.as_mut().unwrap().clip_ids.push("Bow".into());
        assert!(r.validate().is_err());
        r.evaluate = Some(Evaluation {
            clip_ids: vec!["Bow".into()],
            candidate: Candidate::Reconcile {
                groups: vec![vec![2, 9]],
                editable: vec![2, 3, 9],
                iterations: 128,
            },
        });
        assert!(r.validate().is_ok());
        if let Candidate::Reconcile { editable, .. } = &mut r.evaluate.as_mut().unwrap().candidate {
            editable.pop();
        }
        assert!(r.validate().is_err());
    }
    #[test]
    fn job_control_is_exclusive_and_requires_exact_token_and_id() {
        let mut r = req();
        r.job = Some(JobControl {
            job_id: 42,
            action: JobAction::Poll,
        });
        assert!(r.validate().is_ok());
        r.job.as_mut().unwrap().action = JobAction::Cancel;
        assert!(r.validate().is_ok());
        r.scope = Some(scope());
        assert!(r.validate().is_err());
        r.scope = None;
        r.evaluate = Some(Evaluation {
            clip_ids: vec!["Bow".into()],
            candidate: Candidate::Authority {
                choices: vec![Choice {
                    members: vec![2, 9],
                    copy_from: 9,
                }],
            },
        });
        assert!(r.validate().is_err());
        r.evaluate = None;
        r.job.as_mut().unwrap().job_id = 0;
        assert!(r.validate().is_err());
        r.job.as_mut().unwrap().job_id = 42;
        r.expected_state_token = "bad".into();
        assert!(r.validate().is_err());
    }
}
