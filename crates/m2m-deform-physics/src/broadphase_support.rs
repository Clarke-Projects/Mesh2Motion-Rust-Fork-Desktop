//! Pinned upstream exclusive prefix sums, pair overflow check/dispatch and
//! indirect contact dispatch sizing. This module owns only pipeline objects,
//! not scene allocation or broadphase state. The latter must validate all
//! indices and storage extents before GPU dispatch.
pub const SCAN_BLOCK: u32 = 1024;
pub const STATE_WORDS: u32 = 16;
pub const STATE_H: usize = 0;
pub const STATE_KEPT: usize = 1;
pub const STATE_H_LIMIT: usize = 2;
pub const STATE_MAX_TOTAL: usize = 4;
pub const STATE_OVERFLOWS: usize = 5;
pub const STATE_BROADPHASES: usize = 6;
pub const STATE_MAX_H: usize = 7;
pub const STATE_H_CAPPED: usize = 8;
const SHADER: &str = include_str!("../third_party/tiny_nedo/shaders/broadphase_support.wgsl");
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupportError {
    Extent,
    Overlap,
    Limit,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanPlan {
    pub count: u32,
    pub source: u32,
    pub destination: u32,
}
impl ScanPlan {
    pub fn words(self) -> [u32; 4] {
        [self.count, self.source, self.destination, 0]
    }
    pub fn workgroups(
        self,
        buffer_words: u32,
        scratch_words: u32,
        limit: u32,
    ) -> Result<u32, SupportError> {
        if self.count == 0 {
            return Err(SupportError::Extent);
        }
        let src_end = self
            .source
            .checked_add(self.count)
            .ok_or(SupportError::Extent)?;
        let dst_end = self
            .destination
            .checked_add(self.count)
            .ok_or(SupportError::Extent)?;
        if src_end > buffer_words || dst_end > buffer_words {
            return Err(SupportError::Extent);
        }
        if self.source < dst_end && self.destination < src_end {
            return Err(SupportError::Overlap);
        }
        let groups = self.count.div_ceil(SCAN_BLOCK);
        if groups > scratch_words || groups > limit {
            return Err(SupportError::Limit);
        }
        Ok(groups)
    }
}
pub struct SupportPipelines {
    pub scan_blocks: wgpu::ComputePipeline,
    pub scan_add: wgpu::ComputePipeline,
    pub check: wgpu::ComputePipeline,
    pub build_indirect: wgpu::ComputePipeline,
}
impl SupportPipelines {
    pub fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("pinned tinyNeDO broadphase support"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let make = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: entry,
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            scan_blocks: make("scan_blocks"),
            scan_add: make("scan_add"),
            check: make("bp_check"),
            build_indirect: make("build_indirect"),
        }
    }
}
