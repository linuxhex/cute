use crate::platform::mac::rendering::Device;
use crate::platform::mac::window::WindowState;
use crate::rendering::wgpu::{Renderer, Resources};
use crate::{fonts, Scene};

/// Number of consecutive frames that may fail with `Occluded` before we force
/// a surface reconfiguration. On macOS, the CAMetalLayer's occlusion state can
/// occasionally get stuck (e.g. after switching Spaces or un-occluding a
/// window), which causes every subsequent frame to be skipped and leaves the
/// window permanently frozen even though the process is healthy. Reconfiguring
/// the surface recovers from this state.
const MAX_CONSECUTIVE_OCCLUDED_FRAMES: usize = 30;

impl Renderer {
    fn render_frame(
        &mut self,
        scene: &Scene,
        window: &WindowState,
        font_cache: &fonts::Cache,
    ) -> Result<(), crate::rendering::wgpu::renderer::Error> {
        Renderer::render(
            self,
            scene,
            window.unwrap_wgpu_resources(),
            &|glyph_key, scale, subpixel_alignment, glyph_config, format| {
                font_cache.rasterized_glyph(
                    glyph_key,
                    scale,
                    subpixel_alignment,
                    glyph_config,
                    format,
                )
            },
            &|glyph_key, scale, alignment| {
                font_cache.glyph_raster_bounds(glyph_key, scale, alignment)
            },
            window.physical_size(),
            None,
            window.capture_callback.borrow_mut().take(),
        )
    }
}

impl super::super::Renderer for Renderer {
    fn render(&mut self, scene: &Scene, window: &WindowState, font_cache: &fonts::Cache) {
        match self.render_frame(scene, window, font_cache) {
            Ok(()) => {
                self.consecutive_occluded_frames = 0;
            }
            Err(err) => {
                let is_occluded = matches!(
                    err,
                    crate::rendering::wgpu::renderer::Error::SurfaceError(
                        crate::rendering::wgpu::renderer::GetSurfaceTextureError::Occluded
                    )
                );
                if is_occluded {
                    self.consecutive_occluded_frames += 1;
                    if self.consecutive_occluded_frames >= MAX_CONSECUTIVE_OCCLUDED_FRAMES {
                        log::warn!(
                            "Window reported occluded for {} consecutive frames; \
                             reconfiguring the surface to recover...",
                            self.consecutive_occluded_frames
                        );
                        self.consecutive_occluded_frames = 0;
                        let _ = window
                            .unwrap_wgpu_resources()
                            .update_surface_size(window.physical_size());
                    }
                } else {
                    // Non-occlusion errors (device lost, surface lost, etc.)
                    // are logged here; they were previously silently discarded.
                    log::warn!("Failed to render frame: {err:#}");
                }
            }
        }
    }

    fn resize(&mut self, window: &WindowState) {
        let _ = window
            .unwrap_wgpu_resources()
            .update_surface_size(window.physical_size());
    }
}

impl WindowState {
    fn unwrap_wgpu_resources(&self) -> &Resources {
        match self.device().unwrap() {
            Device::Metal(_) => {
                panic!("called the WGPU renderer with a metal device");
            }
            Device::WGPU(resources) => resources,
        }
    }
}
