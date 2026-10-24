use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};

use super::{Compositor, Gpu, Scene};

/// Compositors on egui's own GPU device, each showing its output as an egui texture: the preview's,
/// and the paint canvas's.
pub struct Screen {
    render: egui_wgpu::RenderState,
    preview: Surface,
    paint: Surface,
}

struct Surface {
    compositor: Compositor,
    texture: Option<(egui::TextureId, u64)>,
}

impl Screen {
    pub fn new(render: egui_wgpu::RenderState) -> Self {
        let surface = || Surface { compositor: Compositor::new(Gpu { device: render.device.clone(), queue: render.queue.clone() }), texture: None };
        Self { preview: surface(), paint: surface(), render }
    }

    /// Renders the preview's scene and returns the texture to paint; it stays valid until the next call.
    pub fn show(&mut self, scene: &Scene) -> egui::TextureId {
        present(&self.render, &mut self.preview, scene)
    }

    /// Renders the paint canvas's scene, as `show` does the preview's.
    pub fn paint(&mut self, scene: &Scene) -> egui::TextureId {
        present(&self.render, &mut self.paint, scene)
    }
}

fn present(render: &egui_wgpu::RenderState, surface: &mut Surface, scene: &Scene) -> egui::TextureId {
    surface.compositor.render(scene);
    let generation = surface.compositor.generation;
    if let Some((id, shown)) = surface.texture
        && shown == generation
    {
        return id;
    }
    let view = surface.compositor.output_view().expect("the scene was just rendered");
    let mut renderer = render.renderer.write();
    let id = match surface.texture {
        Some((id, _)) => {
            renderer.update_egui_texture_from_wgpu_texture(&render.device, &view, wgpu::FilterMode::Linear, id);
            id
        }
        None => renderer.register_native_texture(&render.device, &view, wgpu::FilterMode::Linear),
    };
    surface.texture = Some((id, generation));
    id
}
