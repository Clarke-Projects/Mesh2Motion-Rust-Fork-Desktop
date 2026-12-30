//! Bounded, read-only native graph mapping wire boundary.
//! Hashing the exact UTF-8 request binds the receipt to graph order and the
//! caller's opaque state token. The host/UI must still verify ownership and
//! current state before publishing any result; this never edits a rig.
use crate::{auto_map_graphs, GraphBone, GraphMappingError, MappingType, Pass, UnmappedReason};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

pub const MAX_WIRE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    id: u32,
    name: String,
    #[serde(deserialize_with = "required_parent")]
    parent: Option<u32>,
}
fn required_parent<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u32>, D::Error> {
    Option::<u32>::deserialize(deserializer)
}

impl From<Node> for GraphBone {
    fn from(node: Node) -> Self {
        Self {
            id: node.id,
            name: node.name,
            parent: node.parent,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    state_token: String,
    source: Vec<Node>,
    target: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WirePair {
    pub target: u32,
    pub source: u32,
    pub evidence: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WireUnmapped {
    pub target: u32,
    pub reason: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WireReceipt {
    pub state_token: String,
    pub request_sha256: String,
    pub source_count: usize,
    pub target_count: usize,
    pub mapping_type: &'static str,
    pub pairs: Vec<WirePair>,
    pub unmapped: Vec<WireUnmapped>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    TooLarge,
    Malformed,
    InvalidStateToken,
    Graph(GraphMappingError),
}

/// No path, URL, process state or app data is accessed by this boundary.
pub fn calculate_wire(raw: &str) -> Result<WireReceipt, WireError> {
    if raw.len() > MAX_WIRE_BYTES {
        return Err(WireError::TooLarge);
    }
    let request: Request = serde_json::from_str(raw).map_err(|_| WireError::Malformed)?;
    if request.state_token.len() != 64
        || !request
            .state_token
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(WireError::InvalidStateToken);
    }
    let source = request
        .source
        .into_iter()
        .map(GraphBone::from)
        .collect::<Vec<_>>();
    let target = request
        .target
        .into_iter()
        .map(GraphBone::from)
        .collect::<Vec<_>>();
    let mapped = auto_map_graphs(&source, &target).map_err(WireError::Graph)?;
    Ok(WireReceipt {
        state_token: request.state_token,
        request_sha256: Sha256::digest(raw.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        source_count: source.len(),
        target_count: target.len(),
        mapping_type: match mapped.kind {
            MappingType::Mixamo => "mixamo",
            MappingType::Rigify => "rigify",
            MappingType::Mesh2Motion => "mesh2motion",
            MappingType::Custom => "custom",
        },
        pairs: mapped
            .report
            .pairs
            .into_iter()
            .map(|pair| WirePair {
                source: pair.source,
                target: pair.target,
                evidence: match pair.pass {
                    Pass::Existing => "existing",
                    Pass::Exact => "exact",
                    Pass::Canonical => "canonical",
                    Pass::Loose => "loose",
                    Pass::Template => "template",
                },
            })
            .collect(),
        unmapped: mapped
            .report
            .unmapped
            .into_iter()
            .map(|entry| WireUnmapped {
                target: entry.target,
                reason: match entry.reason {
                    UnmappedReason::NoMatch => "no_match",
                    UnmappedReason::AmbiguousNormalizedKey => "ambiguous_normalized_key",
                    UnmappedReason::EmptyNormalizedKey => "empty_normalized_key",
                },
            })
            .collect(),
    })
}
