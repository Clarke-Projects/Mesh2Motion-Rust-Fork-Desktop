//! Backend classification and sanitised adapter descriptions.

use serde::Serialize;

/// Closed set of graphics backends reported to the UI and MCP bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BackendKind {
    #[serde(rename = "vulkan")]
    Vulkan,
    #[serde(rename = "metal")]
    Metal,
    #[serde(rename = "dx12")]
    Dx12,
    #[serde(rename = "gl")]
    Gl,
    #[serde(rename = "webgpu")]
    WebGpu,
    #[serde(rename = "unknown")]
    Unknown,
}

impl BackendKind {
    pub fn from_wgpu(backend: wgpu::Backend) -> Self {
        match backend {
            wgpu::Backend::Vulkan => Self::Vulkan,
            wgpu::Backend::Metal => Self::Metal,
            wgpu::Backend::Dx12 => Self::Dx12,
            wgpu::Backend::Gl => Self::Gl,
            wgpu::Backend::BrowserWebGpu => Self::WebGpu,
            wgpu::Backend::Empty => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vulkan => "vulkan",
            Self::Metal => "metal",
            Self::Dx12 => "dx12",
            Self::Gl => "gl",
            Self::WebGpu => "webgpu",
            Self::Unknown => "unknown",
        }
    }
}

/// Vendor/device identifiers and driver names are numeric/opaque strings; no
/// file paths or user data are included in this summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdapterSummary {
    pub name: String,
    pub backend: BackendKind,
    pub device: u32,
    pub vendor: u32,
    pub device_type: String,
    pub driver: String,
}

impl AdapterSummary {
    pub fn from_info(info: &wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name.clone(),
            backend: BackendKind::from_wgpu(info.backend),
            device: info.device,
            vendor: info.vendor,
            device_type: format!("{:?}", info.device_type),
            driver: info.driver.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_wgpu_backend_maps_to_the_closed_enum() {
        for (backend, expected) in [
            (wgpu::Backend::Vulkan, BackendKind::Vulkan),
            (wgpu::Backend::Metal, BackendKind::Metal),
            (wgpu::Backend::Dx12, BackendKind::Dx12),
            (wgpu::Backend::Gl, BackendKind::Gl),
            (wgpu::Backend::BrowserWebGpu, BackendKind::WebGpu),
            (wgpu::Backend::Empty, BackendKind::Unknown),
        ] {
            assert_eq!(BackendKind::from_wgpu(backend), expected);
        }
        assert_eq!(BackendKind::Unknown.as_str(), "unknown");
    }

    #[test]
    fn summary_serialises_to_stable_snake_case_fields() {
        let summary = AdapterSummary {
            name: "Test Adapter".to_owned(),
            backend: BackendKind::Vulkan,
            device: 7,
            vendor: 3,
            device_type: "DiscreteGpu".to_owned(),
            driver: "test".to_owned(),
        };
        let value = serde_json::to_value(&summary).unwrap();
        for field in [
            "name",
            "backend",
            "device",
            "vendor",
            "device_type",
            "driver",
        ] {
            assert!(value.get(field).is_some(), "missing {field}");
        }
        assert_eq!(value["backend"], "vulkan");
    }
}
