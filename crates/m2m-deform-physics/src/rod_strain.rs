//! Optional explicit engineering axial-strain acceptance policy.
//! Observes actual committed solver coordinates; never clamps, projects,
//! substitutes motion or changes the pinned stretch/bend/optimizer passes.
//! Uses immutable exact represented source-rest positions, not last frame.
const MAX_PARTICLES: usize = 16_384;
const MAX_SEGMENTS: usize = 16_384;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxialStrainLimits {
    /// Maximum allowed positive engineering compression 1-l/l0 in [0,1).
    pub compression: f64,
    /// Maximum allowed positive engineering tension l/l0-1.
    pub tension: f64,
}
impl AxialStrainLimits {
    fn valid(self) -> bool {
        self.compression.is_finite()
            && self.compression >= 0.
            && self.compression < 1.
            && self.tension.is_finite()
            && self.tension >= 0.
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxialViolation {
    pub segment: usize,
    pub nodes: [u32; 2],
    pub rest_length_m: f64,
    pub current_length_m: f64,
    pub ratio: f64,
    pub limits: AxialStrainLimits,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AxialStrainError {
    InvalidLimits,
    InvalidInventory,
    InvalidRest { segment: usize },
    NonfiniteState { segment: usize },
    Violation(AxialViolation),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AxialStrainEvidence {
    pub min_ratio: f64,
    pub max_ratio: f64,
    pub max_absolute_change_m: f64,
}
#[derive(Clone, Copy, Debug)]
struct Segment {
    nodes: [u32; 2],
    rest_length_m: f64,
}
#[derive(Clone, Debug)]
pub struct AxialStrainMonitor {
    count: usize,
    limits: AxialStrainLimits,
    reference: Vec<Segment>,
}
fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}
fn xyz(row: [f32; 4]) -> [f64; 3] {
    [f64::from(row[0]), f64::from(row[1]), f64::from(row[2])]
}
impl AxialStrainMonitor {
    pub fn from_rest(
        rest: &[[f32; 4]],
        nodes: &[[u32; 2]],
        limits: AxialStrainLimits,
    ) -> Result<Self, AxialStrainError> {
        use AxialStrainError::*;
        if !limits.valid() {
            return Err(InvalidLimits);
        }
        if rest.is_empty()
            || rest.len() > MAX_PARTICLES
            || nodes.is_empty()
            || nodes.len() > MAX_SEGMENTS
        {
            return Err(InvalidInventory);
        }
        let mut reference = Vec::with_capacity(nodes.len());
        let mut unique = std::collections::BTreeSet::new();
        for (i, &[a, b]) in nodes.iter().enumerate() {
            if a == b || !unique.insert((a.min(b), a.max(b))) {
                return Err(InvalidRest { segment: i });
            }
            let p = rest.get(a as usize).ok_or(InvalidRest { segment: i })?;
            let q = rest.get(b as usize).ok_or(InvalidRest { segment: i })?;
            let length = distance(xyz(*p), xyz(*q));
            // Same minimum as the pinned rod segment admission. No fitted
            // model scale, epsilon relaxation, or frame-to-frame reset.
            if !length.is_finite() || length <= 1e-5 {
                return Err(InvalidRest { segment: i });
            }
            reference.push(Segment {
                nodes: [a, b],
                rest_length_m: length,
            });
        }
        Ok(Self {
            count: rest.len(),
            limits,
            reference,
        })
    }
    pub fn inspect_points(
        &self,
        points: &[[f64; 3]],
    ) -> Result<AxialStrainEvidence, AxialStrainError> {
        self.inspect(points.len(), |i| points[i])
    }
    pub fn inspect_rows(&self, rows: &[[f32; 4]]) -> Result<AxialStrainEvidence, AxialStrainError> {
        self.inspect(rows.len(), |i| xyz(rows[i]))
    }
    /// Borrowed readback accessor for the actual strict GPU commit mapping.
    /// No second copy or shadow state; count is checked before invoking it.
    pub(crate) fn inspect(
        &self,
        n: usize,
        mut point: impl FnMut(usize) -> [f64; 3],
    ) -> Result<AxialStrainEvidence, AxialStrainError> {
        use AxialStrainError::*;
        if n != self.count {
            return Err(InvalidInventory);
        }
        let mut evidence = AxialStrainEvidence {
            min_ratio: f64::INFINITY,
            max_ratio: 0.,
            max_absolute_change_m: 0.,
        };
        for (i, s) in self.reference.iter().enumerate() {
            let a = point(s.nodes[0] as usize);
            let b = point(s.nodes[1] as usize);
            let length = distance(a, b);
            let ratio = length / s.rest_length_m;
            if !length.is_finite() || !ratio.is_finite() {
                return Err(NonfiniteState { segment: i });
            }
            if ratio < 1. - self.limits.compression || ratio > 1. + self.limits.tension {
                return Err(Violation(AxialViolation {
                    segment: i,
                    nodes: s.nodes,
                    rest_length_m: s.rest_length_m,
                    current_length_m: length,
                    ratio,
                    limits: self.limits,
                }));
            }
            evidence.min_ratio = evidence.min_ratio.min(ratio);
            evidence.max_ratio = evidence.max_ratio.max(ratio);
            evidence.max_absolute_change_m = evidence
                .max_absolute_change_m
                .max((length - s.rest_length_m).abs());
        }
        Ok(evidence)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_rest_and_rigid_coordinates_preserve_lengths() {
        let rest = [[0., 0., 0., 1.], [1., 0., 0., 1.], [1., 2., 0., 1.]];
        let monitor = AxialStrainMonitor::from_rest(
            &rest,
            &[[0, 1], [1, 2]],
            AxialStrainLimits {
                compression: 0.05,
                tension: 0.05,
            },
        )
        .unwrap();
        assert_eq!(
            monitor.inspect_rows(&rest).unwrap(),
            AxialStrainEvidence {
                min_ratio: 1.,
                max_ratio: 1.,
                max_absolute_change_m: 0.
            }
        );
        assert_eq!(
            monitor
                .inspect_points(&[[2., 2., 2.], [2., 3., 2.], [0., 3., 2.]])
                .unwrap()
                .min_ratio,
            1.
        );
    }
    #[test]
    fn invalid_or_excessive_strain_refused_without_mutation() {
        let rest = [[0., 0., 0., 1.], [1., 0., 0., 1.], [2., 0., 0., 1.]];
        let monitor = AxialStrainMonitor::from_rest(
            &rest,
            &[[0, 1], [1, 2]],
            AxialStrainLimits {
                compression: 0.05,
                tension: 0.05,
            },
        )
        .unwrap();
        for (p, ratio) in [
            ([[0., 0., 0.], [0.05, 0., 0.], [1.05, 0., 0.]], 0.05),
            ([[0., 0., 0.], [1., 0., 0.], [3., 0., 0.]], 2.),
        ] {
            let AxialStrainError::Violation(v) = monitor.inspect_points(&p).unwrap_err() else {
                panic!("expected axial refusal")
            };
            assert_eq!(v.ratio, ratio);
        }
        assert!(matches!(
            monitor.inspect_points(&[[0., 0., 0.], [f64::NAN, 0., 0.], [2., 0., 0.]]),
            Err(AxialStrainError::NonfiniteState { .. })
        ));
        assert!(matches!(
            monitor.inspect_rows(&rest[..2]),
            Err(AxialStrainError::InvalidInventory)
        ));
        assert_eq!(monitor.inspect_rows(&rest).unwrap().min_ratio, 1.);
    }
}
