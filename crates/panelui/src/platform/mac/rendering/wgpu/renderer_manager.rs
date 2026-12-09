use std::cell::RefCell;

use crate::rendering::wgpu::{Renderer, Resources};
use crate::rendering::GlyphConfig;

pub struct WindowResources {
    // Each AppKit window opens its own wgpu device. Drop the renderer's GPU
    // resources with that window, before dropping the device and surface.
    renderer: RefCell<Option<Renderer>>,
    pub(crate) resources: Resources,
}

impl WindowResources {
    pub(super) fn new(resources: Resources) -> Self {
        Self {
            renderer: RefCell::new(None),
            resources,
        }
    }

    pub(in crate::platform::mac::rendering) fn with_renderer(&self, f: impl FnOnce(&mut Renderer)) {
        let mut renderer = self.renderer.borrow_mut();
        let renderer =
            renderer.get_or_insert_with(|| Renderer::new(&self.resources, GlyphConfig::default()));
        f(renderer);
    }
}
