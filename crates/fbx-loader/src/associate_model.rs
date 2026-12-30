//! Narrow legacy-codec raw cluster provenance from the *same* strict record
//! walker used by the editor acquisition trial. No second binary walker,
//! no transform or link-mode interpretation; fbx-rs omits this source field.
use super::{check_walk, decode_array_bytes, CheckedRecord, Cursor};
use fbx_rs::syntax::{AsciiValue, Document, Property};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug)]
pub(crate) enum ScanError {
    Malformed(String),
    Unsupported { cluster: i64, reason: &'static str },
}

#[derive(Debug, Clone)]
pub(crate) struct AssociateFact {
    pub matrix: [f64; 16],
    pub target_source_id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjectKind {
    Model,
    Skin,
    Cluster,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Edge {
    from: i64,
    to: i64,
    oo: bool,
}

#[derive(Default)]
struct Collector {
    objects_section: bool,
    connections_section: bool,
    cluster_scope: bool,
    cluster_id: Option<i64>,
    objects: BTreeMap<i64, ObjectKind>,
    duplicate_ids: BTreeSet<i64>,
    matrices: BTreeMap<i64, [f64; 16]>,
    explicit_modes: BTreeSet<i64>,
    allow_unassociated_nonordinary: bool,
    edges: Vec<Edge>,
    edge_schema_unqualified: bool,
    unsupported: Option<(i64, &'static str)>,
}

fn raw_string<'a>(c: &mut Cursor<'a>) -> Option<&'a [u8]> {
    if c.u8()? != b'S' {
        return None;
    }
    let n = c.u32()? as usize;
    let end = c.pos.checked_add(n)?;
    let out = c.b.get(c.pos..end)?;
    c.pos = end;
    Some(out)
}
fn raw_id(c: &mut Cursor) -> Option<i64> {
    (c.u8()? == b'L').then_some(())?;
    c.i64()
}
fn object_identity(record: CheckedRecord<'_>) -> Option<(i64, &[u8])> {
    if record.nprops != 3 {
        return None;
    }
    let mut c = Cursor {
        b: record.props,
        pos: 0,
    };
    let id = raw_id(&mut c)?;
    raw_string(&mut c)?;
    let subtype = raw_string(&mut c)?;
    (c.pos == record.props.len()).then_some((id, subtype))
}
fn edge(record: CheckedRecord<'_>) -> Option<Edge> {
    if record.name != b"C" {
        return None;
    }
    let mut c = Cursor {
        b: record.props,
        pos: 0,
    };
    let kind = raw_string(&mut c)?;
    let from = raw_id(&mut c)?;
    let to = raw_id(&mut c)?;
    let oo = match (kind, record.nprops) {
        (b"OO", 3) => true,
        (b"OP", 4) => {
            raw_string(&mut c)?;
            false
        }
        _ => return None,
    };
    (c.pos == record.props.len()).then_some(Edge { from, to, oo })
}

/// Shared raw matrix primitive: a direct leaf, one d[16] property, exact
/// declared extent, exact compressed consumption and finite ordered f64 bits.
fn matrix(record: CheckedRecord<'_>) -> Result<[f64; 16], String> {
    let describe = || {
        format!(
            "raw associate matrix at record {} (property {}..{}, node end {})",
            record.record_start, record.props_start, record.props_end, record.node_end
        )
    };
    if record.nprops != 1 || !record.leaf {
        return Err(format!("{}: expected one leaf property", describe()));
    }
    if record.props.get(1..5) != Some(16u32.to_le_bytes().as_slice()) {
        return Err(format!(
            "{}: expected exactly 16 declared elements",
            describe()
        ));
    }
    let decoded = decode_array_bytes(record.props, 0, record.props.len(), b'd')
        .ok_or_else(|| format!("{}: invalid array", describe()))?;
    if decoded.len() != 16 * 8 {
        return Err(format!("{}: expected exactly 16 f64 values", describe()));
    }
    let mut out = [0.0; 16];
    for (slot, raw) in out.iter_mut().zip(decoded.as_chunks::<8>().0) {
        *slot = f64::from_le_bytes(*raw);
        if !slot.is_finite() {
            return Err(format!("{}: nonfinite value", describe()));
        }
    }
    Ok(out)
}

impl Collector {
    fn refuse(&mut self, reason: &'static str) -> Result<(), String> {
        let cluster = self
            .cluster_id
            .ok_or("unqualified cluster lacks numeric source identity")?;
        self.unsupported = Some((cluster, reason));
        Err("unsupported cluster association evidence".into())
    }
    fn visit(&mut self, record: CheckedRecord<'_>) -> Result<(), String> {
        if record.depth == 0 {
            self.objects_section = record.name == b"Objects";
            self.connections_section = record.name == b"Connections";
            self.cluster_scope = false;
            self.cluster_id = None;
        } else if record.depth == 1 && self.objects_section {
            self.cluster_scope = record.name == b"Deformer";
            self.cluster_id = None;
            if let Some((id, subtype)) = object_identity(record) {
                let kind = match (record.name, subtype) {
                    (b"Model", _) => ObjectKind::Model,
                    (b"Deformer", b"Skin") => ObjectKind::Skin,
                    (b"Deformer", b"Cluster") => ObjectKind::Cluster,
                    _ => ObjectKind::Other,
                };
                // Bound the additional provenance inventory before storing
                // untrusted source object IDs; matrix arrays already have
                // a strict per-array count cap in the shared decoder.
                if self.objects.len() >= 1_000_000 {
                    return Err("FBX associate provenance object budget exceeded".into());
                }
                if self.objects.insert(id, kind).is_some() {
                    self.duplicate_ids.insert(id);
                }
                self.cluster_scope = kind == ObjectKind::Cluster;
                if self.cluster_scope {
                    self.cluster_id = Some(id);
                }
            }
        } else if record.depth == 1 && self.connections_section {
            if let Some(edge) = edge(record) {
                if self.edges.len() >= 2_000_000 {
                    return Err("FBX associate provenance connection budget exceeded".into());
                }
                self.edges
                    .try_reserve(1)
                    .map_err(|_| "FBX associate provenance allocation failed")?;
                self.edges.push(edge);
            } else {
                self.edge_schema_unqualified = true;
            }
        } else if self.cluster_scope && record.depth >= 2 {
            match record.name {
                b"TransformAssociateModel" => {
                    if record.depth != 2 {
                        return self.refuse("unqualified nested associate matrix");
                    }
                    let id = self
                        .cluster_id
                        .ok_or("associate matrix lacks numeric source cluster identity")?;
                    if id == 0 {
                        return Err(
                            "associate matrix uses reserved source cluster identity 0".into()
                        );
                    }
                    if self.matrices.contains_key(&id) {
                        return Err(format!("cluster {id}: duplicate TransformAssociateModel"));
                    }
                    self.matrices.insert(id, matrix(record)?);
                }
                b"Mode" | b"LinkMode" => {
                    let mut cursor = Cursor {
                        b: record.props,
                        pos: 0,
                    };
                    let mode = raw_string(&mut cursor);
                    let allowed = mode == Some(b"Normalize")
                        || (self.allow_unassociated_nonordinary
                            && matches!(mode, Some(b"TotalOne") | Some(b"Additive")));
                    if record.depth != 2
                        || !record.leaf
                        || record.nprops != 1
                        || !allowed
                        || cursor.pos != record.props.len()
                    {
                        return self.refuse("explicit non-normalized cluster mode is unqualified");
                    }
                    let cluster = self
                        .cluster_id
                        .ok_or("explicit mode lacks cluster identity")?;
                    if !self.explicit_modes.insert(cluster) {
                        return self.refuse("duplicate explicit normalized cluster mode");
                    }
                }
                b"AssociateModel" => {
                    return self.refuse("explicit cluster associate identity is unqualified")
                }
                b"P" | b"Property" => {
                    // A raw P70/P60 declaration is also evidence, not a
                    // permission to guess a mode from its textual spelling.
                    let mut c = Cursor {
                        b: record.props,
                        pos: 0,
                    };
                    if raw_string(&mut c).is_some_and(|n| {
                        matches!(
                            n,
                            b"Mode" | b"LinkMode" | b"AssociateModel" | b"TransformAssociateModel"
                        )
                    }) {
                        return self.refuse("explicit cluster association property is unqualified");
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn finish(self) -> Result<BTreeMap<i64, AssociateFact>, ScanError> {
        // Matrix-bearing cluster identities/edges must be unambiguous. Other
        // legacy ordinary clusters keep the existing behavior; this is not
        // a generic full source graph validation or additive implementation.
        let mut result = BTreeMap::new();
        for (cluster, matrix) in self.matrices {
            if self.allow_unassociated_nonordinary {
                return Err(ScanError::Unsupported {
                    cluster,
                    reason: "nonordinary source lane requires unassociated cluster transforms",
                });
            }
            if self.explicit_modes.contains(&cluster) {
                return Err(ScanError::Unsupported { cluster, reason:"explicit normalized cluster with authored associate matrix requires separate proof" });
            }
            if self.edge_schema_unqualified || self.duplicate_ids.contains(&cluster) {
                return Err(ScanError::Malformed(format!(
                    "cluster {cluster}: incomplete or duplicate source identity/edges"
                )));
            }
            let incoming: Vec<_> = self.edges.iter().filter(|e| e.to == cluster).collect();
            let outgoing: Vec<_> = self.edges.iter().filter(|e| e.from == cluster).collect();
            let ([target], [skin]) = (incoming.as_slice(), outgoing.as_slice()) else {
                return Err(ScanError::Unsupported {
                    cluster,
                    reason:
                        "associate matrix cluster requires exactly one bone model and one skin link",
                });
            };
            if !target.oo
                || !skin.oo
                || self.objects.get(&target.from) != Some(&ObjectKind::Model)
                || self.objects.get(&skin.to) != Some(&ObjectKind::Skin)
                || self.duplicate_ids.contains(&target.from)
                || self.duplicate_ids.contains(&skin.to)
            {
                return Err(ScanError::Unsupported {
                    cluster,
                    reason: "unqualified associate matrix cluster connections",
                });
            }
            result.insert(
                cluster,
                AssociateFact {
                    matrix,
                    target_source_id: target.from,
                },
            );
        }
        Ok(result)
    }
}

/// Legacy binary preflight and per-cluster associate evidence in one strict
/// traversal. The default route keeps an empty visitor.
pub(crate) fn scan(bytes: &[u8]) -> Result<BTreeMap<i64, AssociateFact>, ScanError> {
    scan_with_visitor(bytes, &mut |_, _| Ok(()))
}

/// The editor's scoped collector observes the same checked record stream.
/// An associate matrix is decoded and validated by the legacy collector only
/// once; its exact ordered f64 values are handed to the observer.
pub(super) fn scan_with_visitor(
    bytes: &[u8],
    visitor: &mut impl FnMut(CheckedRecord<'_>, Option<[f64; 16]>) -> Result<(), String>,
) -> Result<BTreeMap<i64, AssociateFact>, ScanError> {
    scan_with_mode(bytes, visitor, false)
}

/// Source-only binary mode evidence. Never admits explicit associate identity
/// or any explicit mode with a TransformAssociateModel.
pub(super) fn scan_with_nonordinary_visitor(
    bytes: &[u8],
    visitor: &mut impl FnMut(CheckedRecord<'_>, Option<[f64; 16]>) -> Result<(), String>,
) -> Result<BTreeMap<i64, AssociateFact>, ScanError> {
    scan_with_mode(bytes, visitor, true)
}

fn scan_with_mode(
    bytes: &[u8],
    visitor: &mut impl FnMut(CheckedRecord<'_>, Option<[f64; 16]>) -> Result<(), String>,
    allow_unassociated_nonordinary: bool,
) -> Result<BTreeMap<i64, AssociateFact>, ScanError> {
    if !bytes.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return Ok(BTreeMap::new());
    }
    let version = u32::from_le_bytes(
        bytes
            .get(23..27)
            .ok_or_else(|| ScanError::Malformed("truncated binary FBX version".into()))?
            .try_into()
            .unwrap(),
    );
    let mut collector = Collector {
        allow_unassociated_nonordinary,
        ..Collector::default()
    };
    if let Err(message) = check_walk(
        bytes,
        27,
        bytes.len(),
        version >= 7500,
        0,
        false,
        &mut |r| {
            collector.visit(r)?;
            let assoc = if r.name == b"TransformAssociateModel" && collector.cluster_scope {
                collector
                    .cluster_id
                    .and_then(|id| collector.matrices.get(&id))
                    .copied()
            } else {
                None
            };
            visitor(r, assoc)
        },
    ) {
        if let Some((cluster, reason)) = collector.unsupported {
            return Err(ScanError::Unsupported { cluster, reason });
        }
        return Err(ScanError::Malformed(message));
    }
    collector.finish()
}

// ---------------------------------------------------------------------------
// ASCII acquisition over the pinned bounded syntax layer (M2M-035-R1 Route 1).
//
// The binary `scan` above refuses non-binary input (empty fact map). For ASCII
// FBX the authoritative raw facts are acquired from the SAME bounded parser the
// crate already pins — `fbx_rs::syntax::parse` — walking its typed `Document`
// (no second binary walker, no permissive ASCII token scanner). The exact
// authored f64/i64 values are preserved losslessly, and the SAME qualification
// logic (`Collector` fields + `finish()` pairing) is reused so ASCII and binary
// can never diverge on what counts as an unambiguous associate association.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Objects,
    Connections,
    Other,
}

/// Property value as text (ASCII strings and bare words both carry the same
/// authored bytes; the binary path reads the equivalent S-prop). The returned
/// slice borrows from the `Property`, independent of the input-document
/// lifetime carried inside it.
fn ascii_prop_str<'a, 'b>(p: &'b Property<'a>) -> Option<&'b [u8]> {
    match p {
        Property::String(s) => Some(&s[..]),
        Property::AsciiBare(s) => Some(s),
        _ => None,
    }
}
/// Property value as a signed integer (I64 native; I32 widened losslessly).
fn ascii_prop_i64(p: &Property) -> Option<i64> {
    match p {
        Property::I64(v) => Some(*v),
        Property::I32(v) => Some(*v as i64),
        _ => None,
    }
}
/// An authored 16-element associate matrix: exactly one array property, 16
/// finite f64 values in raw order. ASCII arrays are untyped, so integer tokens
/// are accepted as exact integers and floats as their authored bit patterns;
/// anything else (bare words, short/long arrays, non-finite) refuses.
fn ascii_matrix(p: &Property) -> Option<[f64; 16]> {
    let values = match p {
        Property::AsciiArray(v) => v,
        _ => return None,
    };
    if values.len() != 16 {
        return None;
    }
    let mut out = [0.0; 16];
    for (slot, v) in out.iter_mut().zip(values.iter()) {
        *slot = match v {
            AsciiValue::F64(bits) => f64::from_bits(*bits),
            AsciiValue::I64(n) => *n as f64,
            AsciiValue::NegativeZero => -0.0,
            AsciiValue::Bare(_) => return None,
        };
        if !slot.is_finite() {
            return None;
        }
    }
    Some(out)
}
/// Connections `C` edge: `"OO" from to` (object-object) or `"OP" from to x`
/// (object-property). Mirrors the binary `edge()` qualification.
fn ascii_edge(props: &[Property]) -> Option<Edge> {
    let kind = ascii_prop_str(props.first()?)?;
    let from = ascii_prop_i64(props.get(1)?)?;
    let to = ascii_prop_i64(props.get(2)?)?;
    let oo = match (kind, props.len()) {
        (b"OO", 3) => true,
        (b"OP", 4) => false,
        _ => return None,
    };
    Some(Edge { from, to, oo })
}

fn ascii_walk(
    doc: &Document<'_>,
    idx: usize,
    depth: usize,
    section: Section,
    children: &[Vec<usize>],
    collector: &mut Collector,
) -> Result<(), String> {
    let node = &doc.nodes[idx];
    let name = node.name;
    let props: &[Property] = &doc.properties[node.properties.clone()];
    if depth == 1 && section == Section::Objects {
        // Reset per object exactly like the binary visitor so scope never
        // leaks across sibling objects.
        collector.cluster_scope = false;
        collector.cluster_id = None;
        if props.len() == 3 {
            if let (Some(id), Some(subtype)) =
                (ascii_prop_i64(&props[0]), ascii_prop_str(&props[2]))
            {
                let kind = match (name, subtype) {
                    (b"Model", _) => ObjectKind::Model,
                    (b"Deformer", b"Skin") => ObjectKind::Skin,
                    (b"Deformer", b"Cluster") => ObjectKind::Cluster,
                    _ => ObjectKind::Other,
                };
                if collector.objects.len() >= 1_000_000 {
                    return Err("FBX associate provenance object budget exceeded".into());
                }
                if collector.objects.insert(id, kind).is_some() {
                    collector.duplicate_ids.insert(id);
                }
                collector.cluster_scope = kind == ObjectKind::Cluster;
                if kind == ObjectKind::Cluster {
                    collector.cluster_id = Some(id);
                }
            }
        }
    } else if depth == 1 && section == Section::Connections {
        if name == b"C" {
            if let Some(e) = ascii_edge(props) {
                if collector.edges.len() >= 2_000_000 {
                    return Err("FBX associate provenance connection budget exceeded".into());
                }
                collector.edges.push(e);
            } else {
                collector.edge_schema_unqualified = true;
            }
        }
    } else if collector.cluster_scope && depth >= 2 {
        match name {
            b"TransformAssociateModel" => {
                if depth != 2 {
                    return collector.refuse("unqualified nested associate matrix");
                }
                let id = collector
                    .cluster_id
                    .ok_or("associate matrix lacks numeric source cluster identity")?;
                if id == 0 {
                    return Err("associate matrix uses reserved source cluster identity 0".into());
                }
                if collector.matrices.contains_key(&id) {
                    return Err(format!("cluster {id}: duplicate TransformAssociateModel"));
                }
                if props.len() != 1 {
                    return Err(format!(
                        "cluster {id}: TransformAssociateModel expected one leaf property"
                    ));
                }
                let m = ascii_matrix(&props[0]).ok_or(format!(
                    "cluster {id}: invalid associate matrix (expected 16 finite f64)"
                ))?;
                collector.matrices.insert(id, m);
            }
            b"Mode" | b"LinkMode" => {
                if depth != 2
                    || props.len() != 1
                    || props.first().and_then(ascii_prop_str) != Some(b"Normalize")
                {
                    return collector.refuse("explicit non-normalized cluster mode is unqualified");
                }
                let cluster = collector
                    .cluster_id
                    .ok_or("explicit mode lacks cluster identity")?;
                if !collector.explicit_modes.insert(cluster) {
                    return collector.refuse("duplicate explicit normalized cluster mode");
                }
            }
            b"AssociateModel" => {
                return collector.refuse("explicit cluster associate identity is unqualified")
            }
            b"P" | b"Property" => {
                if let Some(field) = props.first().and_then(ascii_prop_str) {
                    if matches!(
                        field,
                        b"Mode" | b"LinkMode" | b"AssociateModel" | b"TransformAssociateModel"
                    ) {
                        return collector
                            .refuse("explicit cluster association property is unqualified");
                    }
                }
            }
            _ => {}
        }
    }
    for &j in &children[idx] {
        ascii_walk(doc, j, depth + 1, section, children, collector)?;
    }
    Ok(())
}

/// ASCII associate acquisition: parse-free (the caller supplies the already
/// bounded `syntax::parse` Document), qualification identical to binary.
pub(crate) fn scan_ascii(doc: &Document<'_>) -> Result<BTreeMap<i64, AssociateFact>, ScanError> {
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); doc.nodes.len()];
    for (j, n) in doc.nodes.iter().enumerate() {
        if let Some(p) = n.parent {
            if p < children.len() {
                children[p].push(j);
            }
        }
    }
    let mut collector = Collector::default();
    let tops: Vec<usize> = (0..doc.nodes.len())
        .filter(|&i| doc.nodes[i].parent.is_none())
        .collect();
    for &i in &tops {
        let name = doc.nodes[i].name;
        let section = if name == b"Objects" {
            Section::Objects
        } else if name == b"Connections" {
            Section::Connections
        } else {
            Section::Other
        };
        if section == Section::Other {
            continue;
        }
        if let Err(message) = ascii_walk(doc, i, 0, section, &children, &mut collector) {
            if let Some((cluster, reason)) = collector.unsupported {
                return Err(ScanError::Unsupported { cluster, reason });
            }
            return Err(ScanError::Malformed(message));
        }
    }
    collector.finish()
}
