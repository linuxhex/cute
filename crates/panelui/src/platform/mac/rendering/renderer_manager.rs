use super::metal;
use super::renderer::{Device, Renderer};

pub struct RendererManager {
    metal_renderer_manager: metal::RendererManager,
}

impl Default for RendererManager {
    fn default() -> Self {
        Self::new()
    }
}

impl RendererManager {
    pub fn new() -> Self {
        Self {
            metal_renderer_manager: metal::RendererManager::new(),
        }
    }

    pub fn with_renderer(&mut self, device: &Device, f: impl FnOnce(&mut dyn Renderer)) {
        match device {
            Device::Metal(device) => f(self.metal_renderer_manager.renderer_for_device(device)),
            #[cfg(wgpu)]
            Device::WGPU(window_resources) => {
                window_resources.with_renderer(|renderer| f(renderer))
            }
        }
    }
}
