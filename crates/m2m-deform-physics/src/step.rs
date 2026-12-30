//! Bounded native dispatch plan for the pinned tinyNeDO step_sequence.js.
//! Separates order and dimensions from device resources. The plan explicitly
//! keeps optional rod/cloth hooks, prediction truncation, VT/EE pair discovery,
//! deterministic rebuild, gradient accumulation, the optimizer and DAT accept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepPlan {
    pub verts: u32,
    pub faces: u32,
    pub hinges: u32,
    pub edges: u32,
    pub tets: u32,
    pub clusters: u32,
    pub supers: u32,
    pub substeps: u32,
    pub iterations: u32,
    pub broadphase_every: u32,
    pub buckets: u32,
    pub enable_ee: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dispatch {
    Direct(&'static str, u32),
    PairIndirect(&'static str, u64),
    RebuildIndirect(&'static str, u64),
    Hook(&'static str),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    Inventory,
    Schedule,
    Overflow,
}
const MAX_DISPATCHES: usize = 262_144;
impl StepPlan {
    pub fn encode(self) -> Result<Vec<Dispatch>, PlanError> {
        if self.verts == 0
            || self.verts > 262_144
            || self.clusters == 0
            || self.clusters > self.verts
            || self.supers > self.clusters
            || [self.faces, self.hinges, self.edges, self.tets]
                .iter()
                .any(|&v| v > 524_288)
            || !self.buckets.is_power_of_two()
            || self.buckets < 1024
            || self.buckets < self.faces.max(self.edges)
            || self.buckets > 524_288
            || (self.enable_ee && self.edges == 0)
        {
            return Err(PlanError::Inventory);
        }
        if self.substeps == 0
            || self.iterations == 0
            || self.substeps > 64
            || self.iterations > 64
            || self.broadphase_every > 64
        {
            return Err(PlanError::Schedule);
        }
        let wg = |x: u32| x.div_ceil(64);
        let wg_v = wg(self.verts);
        let wg_c = wg(self.clusters);
        let wg_b = wg(self.buckets);
        let scan_b = self.buckets.div_ceil(1024);
        let mut out = Vec::new();
        fn direct(out: &mut Vec<Dispatch>, name: &'static str, n: u32) {
            if n > 0 {
                out.push(Dispatch::Direct(name, n));
            }
        }
        fn pairs(out: &mut Vec<Dispatch>, name: &'static str, offset: u64) {
            out.push(Dispatch::PairIndirect(name, offset));
        }
        let broadphase = |out: &mut Vec<Dispatch>| {
            direct(out, "bpClear", wg_b.max(wg_v));
            if self.faces > 0 {
                for (s, n) in [
                    ("bpExtent", wg(self.faces)),
                    ("bpCount", wg(self.faces)),
                    ("bpScan", scan_b),
                    ("bpScanAdd", scan_b),
                    ("bpScatter", wg(self.faces)),
                    ("bpQuery", wg_v),
                ] {
                    direct(out, s, n);
                }
            }
            if self.enable_ee {
                direct(out, "bpClearEE", wg_b);
                for (s, n) in [
                    ("bpExtentEE", wg(self.edges)),
                    ("bpCountEE", wg(self.edges)),
                    ("bpScanEE", scan_b),
                    ("bpScanAddEE", scan_b),
                    ("bpScatterEE", wg(self.edges)),
                    ("bpQueryEE", wg(self.edges)),
                ] {
                    direct(out, s, n);
                }
            }
            direct(out, "bpCheck", 1);
            if self.faces > 0 {
                for (s, off) in [
                    ("bpRebuildScan", 0),
                    ("bpRebuildScanAdd", 16),
                    ("bpRebuild", 32),
                ] {
                    out.push(Dispatch::RebuildIndirect(s, off));
                }
            }
            if self.enable_ee {
                for (s, off) in [
                    ("bpRebuildScanEE", 48),
                    ("bpRebuildScanAddEE", 64),
                    ("bpRebuildEE", 80),
                ] {
                    out.push(Dispatch::RebuildIndirect(s, off));
                }
            }
            direct(out, "buildIndirect", 1);
        };
        for _ in 0..self.substeps {
            direct(&mut out, "prepare", wg_v);
            broadphase(&mut out);
            out.push(Dispatch::Hook("beforeDat"));
            direct(&mut out, "datInit", wg_v);
            pairs(&mut out, "datVtPred", 0);
            if self.enable_ee {
                pairs(&mut out, "datEePred", 16);
            }
            direct(&mut out, "datApplyPred", wg_v);
            out.push(Dispatch::Hook("afterPredict"));
            for it in 0..self.iterations {
                if self.broadphase_every > 0 && it % self.broadphase_every == 0 {
                    broadphase(&mut out);
                }
                direct(&mut out, "vertexGrad", wg_v);
                if self.faces > 0 || self.hinges > 0 {
                    direct(&mut out, "elasticGrad", wg(self.faces.max(self.hinges)));
                }
                if self.tets > 0 {
                    direct(&mut out, "tetElastic", wg(self.tets));
                }
                out.push(Dispatch::Hook("afterElastic"));
                if self.faces > 0 {
                    pairs(&mut out, "vtContactGrad", 0);
                }
                if self.enable_ee {
                    pairs(&mut out, "eeContactGrad", 16);
                }
                out.push(Dispatch::Hook("afterContact"));
                for (s, n) in [
                    ("gradResolve", wg_v),
                    ("nedoReduce", wg_v),
                    ("nedoEncode", wg_v),
                    ("nedoRestrict", wg_v),
                    ("nedoCoarse1", wg_c),
                ] {
                    direct(&mut out, s, n);
                }
                if self.supers > 0 {
                    for (s, n) in [
                        ("superClear", wg(self.supers * 32)),
                        ("superRestrict", wg_c),
                        ("superHop1", wg(self.supers)),
                        ("superHop2", wg(self.supers)),
                        ("superProlong", wg_c),
                    ] {
                        direct(&mut out, s, n);
                    }
                }
                for (s, n) in [
                    ("nedoCoarse2", wg_c),
                    ("nedoProlong", wg_v),
                    ("nedoUpdate", wg_v),
                    ("nedoFinish", wg_v),
                ] {
                    direct(&mut out, s, n);
                }
                out.push(Dispatch::Hook("beforeDat"));
                direct(&mut out, "datInit", wg_v);
                pairs(&mut out, "datVt", 0);
                if self.enable_ee {
                    pairs(&mut out, "datEe", 16);
                }
                direct(&mut out, "datApply", wg_v);
                out.push(Dispatch::Hook("afterApply"));
                direct(&mut out, "datCommitScale", 1);
                if out.len() > MAX_DISPATCHES {
                    return Err(PlanError::Overflow);
                }
            }
            direct(&mut out, "finishStep", wg_v);
            out.push(Dispatch::Hook("afterSubstep"));
        }
        Ok(out)
    }
}
