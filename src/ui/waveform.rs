//! A GPU waveform shared by clips, the file preview and devices. The CPU reduces audio to one min/max
//! band per physical pixel column and a shader fills them in, so a waveform is a single draw call
//! instead of a shape per column. It draws inside egui's own render pass through a paint callback,
//! so it works with whichever backend wgpu picked (Metal, Vulkan, DX12 or GL).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{Color32, Painter, Rect, Rgba};
use eframe::egui_wgpu::{self, wgpu};

/// Columns travel as an Rg32Float texture this many columns wide, wrapping into rows.
const ROW: usize = 1024;

/// A column with nothing in it.
pub const GAP: [f32; 2] = [1.0, -1.0];

/// How many columns `paint` expects across `rect`: one per physical pixel.
pub fn columns_for(painter: &Painter, rect: Rect) -> usize {
    ((rect.width() * painter.ctx().pixels_per_point()).round() as usize).max(1)
}

/// Fills each column between its low and high value; -1 is the bottom of `rect` and +1 the top.
pub fn paint(painter: &Painter, rect: Rect, columns: Vec<[f32; 2]>, color: Color32) {
    if columns.is_empty() || rect.width() <= 0.0 || rect.height() <= 0.0 || !painter.clip_rect().intersects(rect) {
        return;
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ctx = painter.ctx();
    let wave = Wave { id: NEXT.fetch_add(1, Ordering::Relaxed), pass: ctx.cumulative_pass_nr(), columns, color, height: rect.height() * ctx.pixels_per_point() };
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, wave));
}

struct Wave {
    id: u64,
    pass: u64,
    columns: Vec<[f32; 2]>,
    color: Color32,
    height: f32,
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    srgb: bool,
    pass: u64,
    groups: HashMap<u64, wgpu::BindGroup>,
}

/// Builds the pipeline for the window's framebuffer; call once with egui's render state.
pub fn install(render: &egui_wgpu::RenderState) {
    let device = &render.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("waveform"), source: wgpu::ShaderSource::Wgsl(include_str!("waveform.wgsl").into()) });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("waveform"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("waveform"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
    // egui blends premultiplied colour, so the waveform does too.
    let premultiplied = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("waveform"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_wave"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_wave"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: render.target_format, blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }), write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview: None,
        cache: None,
    });
    let srgb = render.target_format.is_srgb();
    render.renderer.write().callback_resources.insert(Pipeline { pipeline, layout, srgb, pass: u64::MAX, groups: HashMap::new() });
}

impl egui_wgpu::CallbackTrait for Wave {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, _screen: &egui_wgpu::ScreenDescriptor, _encoder: &mut wgpu::CommandEncoder, resources: &mut egui_wgpu::CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(p) = resources.get_mut::<Pipeline>() else { return Vec::new() };
        if p.pass != self.pass {
            p.groups.clear();
            p.pass = self.pass;
        }
        let n = self.columns.len();
        let (w, h) = (n.min(ROW), n.div_ceil(ROW));
        let mut data: Vec<u8> = Vec::with_capacity(w * h * 8);
        for c in self.columns.iter().chain(std::iter::repeat_n(&GAP, w * h - n)) {
            data.extend(c[0].to_ne_bytes());
            data.extend(c[1].to_ne_bytes());
        }
        let size = wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("waveform"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w as u32 * 8), rows_per_image: Some(h as u32) },
            size,
        );
        // Color32 is premultiplied sRGB; an sRGB framebuffer wants it linear.
        let color = if p.srgb { Rgba::from(self.color).to_array() } else { self.color.to_array().map(|c| c as f32 / 255.0) };
        let uniform: Vec<u8> = color.into_iter().chain([n as f32, self.height, 0.0, 0.0]).flat_map(f32::to_ne_bytes).collect();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("waveform"), size: uniform.len() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&buffer, 0, &uniform);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("waveform"),
            layout: &p.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        p.groups.insert(self.id, group);
        Vec::new()
    }

    fn paint(&self, _info: eframe::egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(p) = resources.get::<Pipeline>() else { return };
        let Some(group) = p.groups.get(&self.id) else { return };
        pass.set_pipeline(&p.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}
