//! Read-only private stock bind for reviewed detached component donor
//! proposals. Connected shared-surface anatomy needs a separately qualified
//! face partition; this host currently refuses mixed membership.
use super::{
    component_rows, identity_palette, parent_evidence, scene, BranchComponentIntent, BranchError,
    BranchParentEvidence, BranchScope, RiggingDraft,
};
use crate::import_scene::SourceScene;
use m2m_skin_core::{
    attachment_donor::{review_attachment_donor, Report, ReviewPolicy, SupportFace},
    SkinVertex,
};
use std::collections::BTreeSet;

#[derive(Debug)]
pub struct DetachedDonorReport {
    pub scope: BranchScope,
    pub root_world_m: [f64; 3],
    pub component_index: usize,
    pub support: Report,
    /// Exact stable NodeId + palette slot/name/world for review only. This
    /// does not accept a branch nor establish the semantic root or donor.
    pub suggested_parent: Option<BranchParentEvidence>,
}
impl RiggingDraft {
    /// All detached regions and complete held-out support triangle IDs must
    /// be supplied by the approved geometry review. No body definition,
    /// anatomical roots, material or fade is inferred from this evidence.
    /// The private clone uses the identical stock skin solver as normal
    /// binding, once for all requested roots, without publishing any edit.
    pub fn review_detached_donors(
        &self,
        scope: &BranchScope,
        components: &[BranchComponentIntent],
        body_faces: &[u32],
        roots: &[(usize, [f64; 3])],
        policy: ReviewPolicy,
    ) -> Result<Vec<DetachedDonorReport>, BranchError> {
        if self.branch_scope(scope.revision)? != *scope {
            return Err(BranchError::StaleReview);
        }
        if components.is_empty()
            || components.len() > super::MAX_BRANCHES
            || roots.is_empty()
            || roots.len() > super::MAX_BRANCHES
        {
            return Err(BranchError::ResourceLimit);
        }
        let first = &components[0];
        let SourceScene::Glb(source) = &self.model.source else {
            return Err(BranchError::Unsupported("Contained ordinary GLB required"));
        };
        let primitive = source
            .scene()
            .primitives
            .get(first.primitive.index())
            .ok_or(BranchError::StaleReview)?;
        let mut excluded = BTreeSet::new();
        for c in components {
            if c.instance != first.instance || c.primitive != first.primitive {
                return Err(BranchError::Unsupported("Multiple source primitives"));
            }
            component_rows(self, c)?;
            if c.points.iter().any(|&p| !excluded.insert(p)) {
                return Err(BranchError::InvalidComponent(
                    "Overlapping detached regions",
                ));
            }
        }
        let mut roots_seen = BTreeSet::new();
        if roots
            .iter()
            .any(|(i, _)| *i >= components.len() || !roots_seen.insert(*i))
        {
            return Err(BranchError::InvalidComponent(
                "Duplicate or unknown prospective root",
            ));
        }
        let geometry = source
            .geometry_world(first.instance)
            .ok_or(BranchError::StaleReview)?;
        let reflected =
            crate::import_scene::reflected_affine(geometry).map_err(BranchError::Native)?;
        let mut expected = BTreeSet::new();
        for (i, t) in primitive.triangles.iter().enumerate() {
            let count = t
                .iter()
                .filter(|&&c| excluded.contains(&primitive.corner_to_position[c as usize]))
                .count();
            if count == 0 {
                expected.insert(u32::try_from(i).map_err(|_| BranchError::ResourceLimit)?);
            } else if count != 3 {
                return Err(BranchError::Unsupported(
                    "Connected or incomplete region: reviewed support face partition required",
                ));
            }
        }
        let supplied = body_faces.iter().copied().collect::<BTreeSet<_>>();
        if supplied.len() != body_faces.len() || supplied != expected || supplied.len() > 100_000 {
            return Err(BranchError::InvalidComponent(
                "Complete held-out body face inventory required",
            ));
        }
        let source_scene = scene(&self.preview, scope.source_sha256)?;
        let mut baseline = self.clone();
        baseline.bind().map_err(BranchError::Bind)?;
        if !identity_palette(&baseline.preview)
            || baseline.preview.joint_nodes != self.preview.joint_nodes
        {
            return Err(BranchError::HeldoutChanged);
        }
        let faces = supplied
            .into_iter()
            .map(|id| {
                let mut corners = primitive.triangles[id as usize];
                if reflected {
                    corners.swap(1, 2);
                }
                let source_points = corners.map(|c| primitive.corner_to_position[c as usize]);
                let rows = self.mesh.triangles[id as usize];
                let positions_m = rows.map(|r| self.mesh.positions[r as usize]);
                let base_skin = rows.map(|r| {
                    let v = &baseline.preview.vertices[r as usize];
                    SkinVertex {
                        joints: v.joints.map(u32::from),
                        weights: v.weights.map(f64::from),
                    }
                });
                SupportFace {
                    source_face: id,
                    source_points,
                    positions_m,
                    base_skin,
                }
            })
            .collect::<Vec<_>>();
        roots
            .iter()
            .map(|&(i, root)| {
                let support =
                    review_attachment_donor(root, &faces, self.preview.joint_nodes.len(), policy)
                        .map_err(|e| {
                        BranchError::Native(format!("Attachment donor evidence refused: {e:?}"))
                    })?;
                let suggested_parent = support
                    .suggested_slot
                    .ok()
                    .map(|j| parent_evidence(&self.preview, &source_scene, j as usize))
                    .transpose()?;
                Ok(DetachedDonorReport {
                    scope: scope.clone(),
                    root_world_m: root,
                    component_index: i,
                    support,
                    suggested_parent,
                })
            })
            .collect()
    }
}
