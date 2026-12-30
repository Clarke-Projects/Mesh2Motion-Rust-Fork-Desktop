//! Exact evidence for ordinary linear Blender armature associate metadata.
//! The redundant authored matrix is not interpreted as additive skinning.
//! Explicit modes, ambiguous ancestor/pose identity and mismatches fail closed.
use super::editor_raw::{self, Diagnostic, Error, SourceId};
use super::{check_walk, decode_array_bytes, CheckedRecord, Cursor};
use std::collections::{BTreeMap, BTreeSet};

type MatrixBits = [u64; 16];
type PoseNodes = BTreeMap<SourceId, MatrixBits>;
type Poses = BTreeMap<SourceId, PoseNodes>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdinaryAssociateProof {
    pub cluster: SourceId,
    pub bone: SourceId,
    pub armature: SourceId,
    pub pose: SourceId,
}
#[derive(Debug)]
pub struct QualifiedOrdinarySource {
    pub diagnostic: Diagnostic,
    pub associate_proofs: Vec<OrdinaryAssociateProof>,
}
#[derive(Default)]
struct Pending {
    node: Option<SourceId>,
    matrix: Option<MatrixBits>,
}
#[derive(Default)]
struct PoseCollector {
    objects: bool,
    pose: Option<SourceId>,
    pending: Option<Pending>,
    poses: Poses,
}
fn source_id(r: CheckedRecord<'_>) -> Result<SourceId, String> {
    if !r.leaf || r.nprops != 1 {
        return Err("pose node ID property extent".into());
    }
    let mut c = Cursor { b: r.props, pos: 0 };
    if c.u8() != Some(b'L') {
        return Err("pose node ID not a signed 64-bit source ID".into());
    }
    let id = c.i64().ok_or("truncated pose node ID")?;
    if id == 0 || c.pos != r.props.len() {
        return Err("invalid pose node ID".into());
    }
    Ok(SourceId(id))
}
fn matrix(r: CheckedRecord<'_>) -> Result<MatrixBits, String> {
    if !r.leaf || r.nprops != 1 {
        return Err("pose matrix property extent".into());
    }
    let bytes =
        decode_array_bytes(r.props, 0, r.props.len(), b'd').ok_or("pose matrix exact f64 array")?;
    if bytes.len() != 128 {
        return Err("pose matrix length".into());
    }
    let mut out = [0; 16];
    for (dst, chunk) in out.iter_mut().zip(bytes.as_chunks::<8>().0) {
        *dst = u64::from_le_bytes(*chunk);
        if !f64::from_bits(*dst).is_finite() {
            return Err("nonfinite pose matrix".into());
        }
    }
    Ok(out)
}
impl PoseCollector {
    fn flush(&mut self) -> Result<(), String> {
        if let Some(row) = self.pending.take() {
            let pose = self.pose.ok_or("pose node outside authored bind pose")?;
            let node = row.node.ok_or("missing pose node ID")?;
            let matrix = row.matrix.ok_or("missing pose node matrix")?;
            let entries = self
                .poses
                .get_mut(&pose)
                .ok_or("missing bind pose identity")?;
            if entries.len() >= 65536 || entries.insert(node, matrix).is_some() {
                return Err("duplicate or oversized bind pose node inventory".into());
            }
        }
        Ok(())
    }
    fn visit(
        &mut self,
        r: CheckedRecord<'_>,
        offsets: &BTreeMap<usize, SourceId>,
    ) -> Result<(), String> {
        if r.depth <= 2 {
            self.flush()?
        }
        if r.depth == 0 {
            self.objects = r.name == b"Objects";
            self.pose = None;
            return Ok(());
        }
        if !self.objects {
            return Ok(());
        }
        if r.depth == 1 {
            self.pose = offsets.get(&r.record_start).copied();
            if let Some(pose) = self.pose {
                if r.name != b"Pose" || self.poses.insert(pose, BTreeMap::new()).is_some() {
                    return Err("duplicate bind pose identity".into());
                }
            }
        } else if self.pose.is_some() && r.depth == 2 && r.name == b"PoseNode" {
            if r.leaf || r.nprops != 0 {
                return Err("invalid PoseNode extent".into());
            }
            self.pending = Some(Pending::default());
        } else if let Some(row) = self.pending.as_mut() {
            if r.depth != 3 {
                return Err("nested pose-node field".into());
            }
            match r.name {
                b"Node" if row.node.is_none() => row.node = Some(source_id(r)?),
                b"Matrix" if row.matrix.is_none() => row.matrix = Some(matrix(r)?),
                _ => return Err("duplicate or unqualified pose-node field".into()),
            }
        }
        Ok(())
    }
}
fn collect_poses(bytes: &[u8], d: &Diagnostic) -> Result<Poses, Error> {
    if !bytes.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return collect_ascii_poses(bytes, d);
    }

    // The existing raw acquisition already validated document identity/version,
    // extents and limits. Use the same bounded record walker for pose arrays.
    let offsets = d
        .evidence
        .objects
        .iter()
        .filter(|o| o.kind == b"Pose" && o.subtype == b"BindPose")
        .map(|o| (o.record_offset, o.id))
        .collect::<BTreeMap<_, _>>();
    let mut collector = PoseCollector::default();
    check_walk(
        bytes,
        27,
        bytes.len(),
        d.evidence.version >= 7500,
        0,
        false,
        &mut |r| collector.visit(r, &offsets),
    )
    .map_err(Error::Raw)?;
    collector.flush().map_err(Error::Raw)?;
    Ok(collector.poses)
}
fn collect_ascii_poses(bytes: &[u8], d: &Diagnostic) -> Result<Poses, Error> {
    use editor_raw::ascii_editor::{id, matrix, parse};
    let doc = parse(bytes)?;
    let mut children = vec![Vec::<usize>::new(); doc.nodes.len()];
    for (i, n) in doc.nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            children[p].push(i);
        }
    }
    let mut poses = Poses::new();
    for (i, n) in doc.nodes.iter().enumerate() {
        if n.name != b"Pose"
            || n.parent
                .is_none_or(|p| doc.nodes[p].name != b"Objects" || doc.nodes[p].parent.is_some())
        {
            continue;
        }
        let offset = (n.name.as_ptr() as usize)
            .checked_sub(bytes.as_ptr() as usize)
            .ok_or(Error::InvalidAssociation("ASCII pose offset"))?;
        let Some(pose) =
            d.evidence.objects.iter().find(|r| {
                r.record_offset == offset && r.kind == b"Pose" && r.subtype == b"BindPose"
            })
        else {
            continue;
        };
        let mut rows = PoseNodes::new();
        for &j in &children[i] {
            let entry = &doc.nodes[j];
            if entry.name != b"PoseNode" {
                continue;
            }
            if !entry.properties.is_empty() {
                return Err(Error::InvalidAssociation("ASCII PoseNode extent"));
            }
            let mut node = None;
            let mut bits = None;
            for &k in &children[j] {
                let field = &doc.nodes[k];
                let props = &doc.properties[field.properties.clone()];
                if !children[k].is_empty() || props.len() != 1 {
                    return Err(Error::InvalidAssociation("ASCII pose field extent"));
                }
                match field.name {
                    b"Node" if node.is_none() => node = Some(id(&props[0])?),
                    b"Matrix" if bits.is_none() => bits = Some(matrix(&props[0])?),
                    _ => {
                        return Err(Error::InvalidAssociation(
                            "ASCII duplicate/unqualified pose field",
                        ))
                    }
                }
            }
            let node = node
                .filter(|n| n.0 != 0)
                .ok_or(Error::InvalidAssociation("ASCII pose node missing"))?;
            let bits = bits.ok_or(Error::InvalidAssociation("ASCII pose matrix missing"))?;
            if rows.len() >= 65536 || rows.insert(node, bits).is_some() {
                return Err(Error::InvalidAssociation(
                    "ASCII duplicate/oversized pose inventory",
                ));
            }
        }
        if poses.insert(pose.id, rows).is_some() {
            return Err(Error::InvalidAssociation("ASCII duplicate pose"));
        }
    }
    Ok(poses)
}
fn same_matrix(a: &MatrixBits, b: &MatrixBits) -> bool {
    a.iter()
        .zip(b)
        .all(|(&x, &y)| f64::from_bits(x) == f64::from_bits(y))
}
fn prove(d: &Diagnostic, poses: &Poses) -> Result<Vec<OrdinaryAssociateProof>, Error> {
    let objects = d
        .evidence
        .objects
        .iter()
        .map(|o| (o.id, o))
        .collect::<BTreeMap<_, _>>();
    let mut result = Vec::new();
    for c in &d.clusters {
        let raw = objects
            .get(&c.source)
            .ok_or(Error::InvalidAssociation("missing raw ordinary cluster"))?;
        let Some(associate) = raw
            .matrices
            .iter()
            .find(|m| m.name == b"TransformAssociateModel")
        else {
            continue;
        };
        if !raw.link_modes.is_empty() {
            return Err(Error::Capability("explicit associate link mode"));
        }
        let mut owners = d
            .scene
            .skin_deformers()
            .iter()
            .filter(|s| s.clusters.contains(&c.index));
        let skin = owners
            .next()
            .ok_or(Error::InvalidAssociation("associate cluster without skin"))?;
        if owners.next().is_some()
            || skin.skinning_method != fbx_rs::SkinningMethod::Linear
            || !skin.dq_vertices.is_empty()
        {
            return Err(Error::Capability("associate metadata on nonordinary skin"));
        }
        let nodes = d.scene.nodes();
        let target = nodes
            .get(c.target)
            .filter(|n| n.bone().is_some())
            .ok_or(Error::InvalidAssociation("associate target not bone"))?;
        let bone = SourceId(
            target
                .source_id()
                .ok_or(Error::InvalidAssociation("associate bone source identity"))?,
        );
        let mut idx = c.target;
        let mut seen = BTreeSet::new();
        loop {
            if !seen.insert(idx) {
                return Err(Error::InvalidAssociation("associate bone hierarchy cycle"));
            }
            let node = nodes
                .get(idx)
                .ok_or(Error::InvalidAssociation("associate ancestor index"))?;
            if node.bone().is_none() {
                break;
            }
            idx = node.parent().ok_or(Error::Capability(
                "associate cluster lacks ordinary armature ancestor",
            ))?;
        }
        let armature = SourceId(
            nodes[idx]
                .source_id()
                .ok_or(Error::Capability("associate generated armature ancestor"))?,
        );
        let arm = objects
            .get(&armature)
            .ok_or(Error::InvalidAssociation("associate raw armature identity"))?;
        if arm.kind != b"Model" || arm.subtype != b"Null" {
            return Err(Error::Capability(
                "associate ancestor is not ordinary Null armature",
            ));
        }
        let link = raw
            .matrices
            .iter()
            .find(|m| m.name == b"TransformLink")
            .ok_or(Error::InvalidAssociation(
                "associate missing link bind matrix",
            ))?;
        let mut candidates = poses
            .iter()
            .filter(|(_, nodes)| nodes.contains_key(&bone) && nodes.contains_key(&armature));
        let (pose, nodes) = candidates.next().ok_or(Error::Capability(
            "associate lacks matching authored armature bind pose",
        ))?;
        if candidates.next().is_some() {
            return Err(Error::Capability("ambiguous associate armature bind pose"));
        }
        if !same_matrix(&nodes[&armature], &associate.f64_bits)
            || !same_matrix(&nodes[&bone], &link.f64_bits)
        {
            return Err(Error::Capability(
                "associate differs from exact armature/bone bind pose",
            ));
        }
        let mut effective = d
            .scene
            .poses()
            .iter()
            .filter(|p| p.source_id == Some(pose.0) && p.is_bind_pose);
        let selected = effective.next().ok_or(Error::InvalidAssociation(
            "associate effective bind pose identity",
        ))?;
        if effective.next().is_some()
            || !selected.bone_poses.iter().any(|r| r.bone_node == idx)
            || !selected.bone_poses.iter().any(|r| r.bone_node == c.target)
        {
            return Err(Error::InvalidAssociation(
                "associate effective bind pose membership",
            ));
        }
        result.push(OrdinaryAssociateProof {
            cluster: c.source,
            bone,
            armature,
            pose: *pose,
        });
    }
    Ok(result)
}
/// One exact source-byte acquisition. The returned diagnostic still retains
/// raw evidence/blockers; callers must additionally qualify actual LBS bind
/// and deformation semantics before admitting an ordinary editor scene.
pub fn acquire_ordinary(bytes: &[u8]) -> Result<QualifiedOrdinarySource, Error> {
    let diagnostic = editor_raw::acquire_texture_sampler_evidence(bytes)?;
    let associate_proofs = if diagnostic
        .blockers
        .contains(&editor_raw::Blocker::AssociateMatrixNotQualified)
    {
        let poses = collect_poses(bytes, &diagnostic)?;
        let proofs = prove(&diagnostic, &poses)?;
        if proofs.is_empty() {
            return Err(Error::Capability("missing ordinary associate proof"));
        }
        proofs
    } else {
        Vec::new()
    };
    Ok(QualifiedOrdinarySource {
        diagnostic,
        associate_proofs,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_blender_transformed_and_animated_armature_bind_association() {
        for bytes in [
            include_bytes!("../tests/fixtures/fixture-oracle-bind.fbx").as_slice(),
            include_bytes!("../tests/fixtures/fixture-armature-anim.fbx").as_slice(),
        ] {
            let qualified = acquire_ordinary(bytes).unwrap();
            assert_eq!(qualified.associate_proofs.len(), 2);
            assert_eq!(
                qualified.associate_proofs[0].armature,
                qualified.associate_proofs[1].armature
            );
            let d = qualified.diagnostic;
            let mut poses = collect_poses(bytes, &d).unwrap();
            let proof = &qualified.associate_proofs[0];
            poses
                .get_mut(&proof.pose)
                .unwrap()
                .get_mut(&proof.armature)
                .unwrap()[12] = 99f64.to_bits();
            assert!(matches!(
                prove(&d, &poses),
                Err(Error::Capability(
                    "associate differs from exact armature/bone bind pose"
                ))
            ));
        }
    }
    #[test]
    fn ordinary_owned_fixture_without_associate_matrix_keeps_original_authority() {
        let bytes = include_bytes!(
            "../../m2m-fbx-transfer/tests/fixtures/owned-interchange/owned-multijoint-textured.fbx"
        );
        let source = acquire_ordinary(bytes).unwrap();
        assert!(source.associate_proofs.is_empty());
    }
}
