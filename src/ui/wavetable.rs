//! A GPU view of a wavetable: every frame drawn as a line in a receding stack, brightest around the
//! current position, with the waveform at that position on top. Drawn inside egui's render pass
//! through a paint callback, like the waveform view.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{Color32, Painter, Rect, Rgba};
use eframe::egui_wgpu::{self, wgpu};

/// Draws `frames` (rows of equally many points, -1..1) with the current `position` (0..1) highlighted.
pub fn paint(painter: &Painter, rect: Rect, frames: Vec<Vec<f32>>, position: f32, color: Color32) {
    let points = frames.first().map_or(0, Vec::len);
    if frames.is_empty() || points < 2 || rect.width() <= 0.0 || rect.height() <= 0.0 || frames.iter().any(|f| f.len() != points) {
        return;
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ctx = painter.ctx();
    let ppp = ctx.pixels_per_point();
    let view = View { id: NEXT.fetch_add(1, Ordering::Relaxed), pass: ctx.cumulative_pass_nr(), frames, position: position.clamp(0.0, 1.0), color, size: [rect.width() * ppp, rect.height() * ppp], width: 1.2 * ppp };
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, view));
}

struct View {
    id: u64,
    pass: u64,
    frames: Vec<Vec<f32>>,
    position: f32,
    color: Color32,
    size: [f32; 2],
    width: f32,
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    srgb: bool,
    pass: u64,
    groups: HashMap<u64, (wgpu::BindGroup, u32, u32)>,
}

/// Builds the pipeline for the window's framebuffer; call once with egui's render state.
pub fn install(render: &egui_wgpu::RenderState) {
    let device = &render.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("wavetable"), source: wgpu::ShaderSource::Wgsl(include_str!("wavetable.wgsl").into()) });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("wavetable"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("wavetable"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
    let premultiplied = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("wavetable"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_table"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_table"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: render.target_format, blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }), write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview: None,
        cache: None,
    });
    let srgb = render.target_format.is_srgb();
    render.renderer.write().callback_resources.insert(Pipeline { pipeline, layout, srgb, pass: u64::MAX, groups: HashMap::new() });
}

impl egui_wgpu::CallbackTrait for View {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, _screen: &egui_wgpu::ScreenDescriptor, _encoder: &mut wgpu::CommandEncoder, resources: &mut egui_wgpu::CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(p) = resources.get_mut::<Pipeline>() else { return Vec::new() };
        if p.pass != self.pass {
            p.groups.clear();
            p.pass = self.pass;
        }
        let (rows, points) = (self.frames.len() as u32, self.frames[0].len() as u32);
        let size = wgpu::Extent3d { width: points, height: rows, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("wavetable"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let data: Vec<u8> = self.frames.iter().flatten().flat_map(|v| v.clamp(-1.5, 1.5).to_ne_bytes()).collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(points * 4), rows_per_image: Some(rows) },
            size,
        );
        let color = if p.srgb { Rgba::from(self.color).to_array() } else { self.color.to_array().map(|v| v as f32 / 255.0) };
        let values: Vec<f32> = color.into_iter().chain([rows as f32, points as f32, self.position, self.width, self.size[0], self.size[1], 0.0, 0.0]).collect();
        let uniform: Vec<u8> = values.into_iter().flat_map(f32::to_ne_bytes).collect();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("wavetable"), size: uniform.len() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&buffer, 0, &uniform);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("wavetable"),
            layout: &p.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        p.groups.insert(self.id, (group, rows, points));
        Vec::new()
    }

    fn paint(&self, _info: eframe::egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(p) = resources.get::<Pipeline>() else { return };
        let Some((group, rows, points)) = p.groups.get(&self.id) else { return };
        pass.set_pipeline(&p.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..points * 2, 0..rows + 1);
    }
}
