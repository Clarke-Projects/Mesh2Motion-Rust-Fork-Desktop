//! Source glTF primitive modes converted to a triangle-list without changing
//! authored winding, vertex identities, or attribute values. Three r187's
//! toTrianglesDrawMode preserves even degenerate strip connector faces and
//! reverses odd strip rows as [i+2,i+1,i].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriangleTopology {
    List,
    Strip,
    Fan,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopologyError {
    UnsupportedMode,
    InvalidCount,
    ResourceLimit,
}
impl std::fmt::Display for TopologyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::UnsupportedMode => "only glTF triangle list, strip and fan are supported",
            Self::InvalidCount => "invalid triangle topology index count",
            Self::ResourceLimit => "expanded triangle index resource limit",
        })
    }
}
impl std::error::Error for TopologyError {}
impl TryFrom<usize> for TriangleTopology {
    type Error = TopologyError;
    fn try_from(mode: usize) -> Result<Self, Self::Error> {
        match mode {
            4 => Ok(Self::List),
            5 => Ok(Self::Strip),
            6 => Ok(Self::Fan),
            _ => Err(TopologyError::UnsupportedMode),
        }
    }
}
impl TriangleTopology {
    /// Preflight expansion before allocating any canonical corner buffer.
    pub fn expanded_len(self, count: usize, cap: usize) -> Result<usize, TopologyError> {
        if count < 3 || (self == Self::List && !count.is_multiple_of(3)) {
            return Err(TopologyError::InvalidCount);
        }
        let len = match self {
            Self::List => count,
            Self::Strip | Self::Fan => (count - 2)
                .checked_mul(3)
                .ok_or(TopologyError::ResourceLimit)?,
        };
        if len > cap || count > cap {
            return Err(TopologyError::ResourceLimit);
        }
        Ok(len)
    }
    pub fn expand(self, indices: Vec<u32>, cap: usize) -> Result<Vec<u32>, TopologyError> {
        let n = self.expanded_len(indices.len(), cap)?;
        if self == Self::List {
            return Ok(indices);
        }
        let mut out = Vec::with_capacity(n);
        for i in 0..indices.len() - 2 {
            match self {
                Self::Fan => out.extend_from_slice(&[indices[0], indices[i + 1], indices[i + 2]]),
                Self::Strip if i.is_multiple_of(2) => {
                    out.extend_from_slice(&[indices[i], indices[i + 1], indices[i + 2]])
                }
                Self::Strip => out.extend_from_slice(&[indices[i + 2], indices[i + 1], indices[i]]),
                Self::List => unreachable!(),
            }
        }
        Ok(out)
    }
}
