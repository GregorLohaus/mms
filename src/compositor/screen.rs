use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};

use super::{Compositor, Gpu, Scene};

/// The compositor on egui's own GPU device, showing its output as an egui texture.
pub struct Screen {
    render: egui_wgpu::RenderState,
    compositor: Compositor,
    texture: Option<(egui::TextureId, u64)>,
}

impl Screen {
    pub fn new(render: egui_wgpu::RenderState) -> Self {
        let gpu = Gpu { device: render.device.clone(), queue: render.queue.clone() };
        Self { render, compositor: Compositor::new(gpu), texture: None }
    }

    /// Renders the scene and returns the texture to paint; it stays valid until the next call.
    pub fn show(&mut self, scene: &Scene) -> egui::TextureId {
        self.compositor.render(scene);
        let generation = self.compositor.generation;
        if let Some((id, shown)) = self.texture
            && shown == generation
        {
            return id;
        }
        let view = self.compositor.output_view().expect("the scene was just rendered");
        let mut renderer = self.render.renderer.write();
        let id = match self.texture {
            Some((id, _)) => {
                renderer.update_egui_texture_from_wgpu_texture(&self.render.device, &view, wgpu::FilterMode::Linear, id);
                id
            }
            None => renderer.register_native_texture(&self.render.device, &view, wgpu::FilterMode::Linear),
        };
        self.texture = Some((id, generation));
        id
    }
}
