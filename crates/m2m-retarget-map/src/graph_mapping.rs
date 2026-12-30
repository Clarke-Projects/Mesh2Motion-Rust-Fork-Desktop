//! One native automatic mapping transaction over the two resolved bone graphs.
//! No mutations, name guesses or partial result on a rejected hierarchy.
//! The caller owns the current source/target identities and must revalidate
//! them before applying any returned pairs to an editor.
use crate::{
    detect_type, map_resolved, resolve_hierarchy, GraphBone, HierarchyError, MappingError,
    MappingType, Report,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphMappingError {
    Source(HierarchyError),
    Target(HierarchyError),
    Mapping(MappingError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphMapping {
    pub kind: MappingType,
    pub report: Report,
}

/// The auto-map UI replaces all mappings. This calculation never consumes or
/// clears the currently displayed map. A refused graph leaves that map intact.
pub fn auto_map_graphs(
    source: &[GraphBone],
    target: &[GraphBone],
) -> Result<GraphMapping, GraphMappingError> {
    let source = resolve_hierarchy(source)
        .map_err(GraphMappingError::Source)?
        .into_iter()
        .map(|bone| bone.resolved)
        .collect::<Vec<_>>();
    let target = resolve_hierarchy(target)
        .map_err(GraphMappingError::Target)?
        .into_iter()
        .map(|bone| bone.resolved)
        .collect::<Vec<_>>();
    let kind = detect_type(&source, &target).map_err(GraphMappingError::Mapping)?;
    let report = map_resolved(&source, &target, kind, &[]).map_err(GraphMappingError::Mapping)?;
    Ok(GraphMapping { kind, report })
}
