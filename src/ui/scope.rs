//! The Scope panel: what the project's Scope devices hear, over a window of the song's time that
//! repeats with it: each device's sound in its track's colour, all of them added up, or both.

use std::collections::HashSet;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{self, Align2, Color32, FontId, Rgba, Sense, Ui, vec2};
use eframe::{egui_wgpu, wgpu};

use super::theme;
use super::widgets;
use crate::audio::scope::{MOST, SUM, Traces};
use crate::model::{Project, Uid};
use crate::session::Session;

/// The windows offered: a length in beats, or in bars.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Length {
    Beats(f64),
    Bars(u32),
}

pub const LENGTHS: [(&str, Length); 7] = [
    ("1/16", Length::Beats(0.25)),
    ("1/8", Length::Beats(0.5)),
    ("1/4", Length::Beats(1.0)),
    ("1/2", Length::Beats(2.0)),
    ("1 bar", Length::Bars(1)),
    ("2 bars", Length::Bars(2)),
    ("4 bars", Length::Bars(4)),
];

/// What it draws: the devices' sound added up, each on its own, or both.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Show {
    Sum,
    Layers,
    #[default]
    Both,
}

impl Show {
    pub const ALL: [Show; 3] = [Show::Sum, Show::Layers, Show::Both];

    pub fn label(self) -> &'static str {
        match self {
            Show::Sum => "Sum",
            Show::Layers => "Layers",
            Show::Both => "Both",
        }
    }
}

pub const ZOOMS: [f32; 4] = [1.0, 2.0, 4.0, 8.0];

pub struct ScopePanel {
    /// Which of `LENGTHS` the window is.
    pub length: usize,
    pub show: Show,
    /// Which of `ZOOMS` the level is drawn at.
    pub zoom: usize,
    /// The Scope devices left out of the layers.
    pub hidden: HashSet<Uid>,
    pub traces: Traces,
    /// How many stretches the window is drawn in: a pixel's worth each, or a sample's when that is
    /// more.
    pub buckets: usize,
    /// Whether the panel showed in the last frame: only then does the renderer send it anything.
    pub shown: bool,
}

impl Default for ScopePanel {
    fn default() -> Self {
        Self { length: 4, show: Show::Both, zoom: 0, hidden: HashSet::new(), traces: Traces::default(), buckets: 512, shown: false }
    }
}

impl ScopePanel {
    /// The window in beats, with bars of `beats_per_bar`.
    pub fn beats(&self, beats_per_bar: u32) -> f64 {
        match LENGTHS[self.length.min(LENGTHS.len() - 1)].1 {
            Length::Beats(b) => b,
            Length::Bars(n) => (n * beats_per_bar) as f64,
        }
    }
}

/// The project's Scope devices, in track order: their id, track and the track's colour.
pub fn devices(project: &Project) -> Vec<(Uid, String, Color32)> {
    project
        .tracks
        .iter()
        .chain(std::iter::once(&project.master))
        .flat_map(|t| t.devices.iter().filter(|d| d.name == "Scope" && d.plugin.is_none()).map(move |d| (d.id, t.name.clone(), t.color)))
        .collect()
}

pub fn show(ui: &mut Ui, project: &Project, session: &mut Session) {
    let rate = session.tap_rate as f64;
    let panel = &mut session.scope_panel;
    panel.shown = true;
    let window = panel.beats(project.beats_per_bar);
    panel.traces.set_window(window, panel.buckets);
    ui.spacing_mut().item_spacing.y = -1.0;
    widgets::heading_row(ui, "Scope", |ui| {
        for (i, (name, _)) in LENGTHS.iter().enumerate() {
            if widgets::segment(ui, panel.length == i, *name).on_hover_text("How much of the song the window spans").clicked() {
                panel.length = i;
            }
        }
    });
    widgets::form(ui, |form| {
        form.line(|ui| {
            for show in Show::ALL {
                let tip = match show {
                    Show::Sum => "Every Scope device's sound added up",
                    Show::Layers => "Each Scope device's sound on its own, in its track's colour",
                    Show::Both => "Each on its own, and their sum's edges over them",
                };
                if widgets::segment(ui, panel.show == show, show.label()).on_hover_text(tip).clicked() {
                    panel.show = show;
                }
            }
            ui.add_space(12.0);
            for (i, zoom) in ZOOMS.iter().enumerate() {
                if widgets::segment(ui, panel.zoom == i, format!("{zoom}×")).on_hover_text("How large the level is drawn").clicked() {
                    panel.zoom = i;
                }
            }
        });
    });
    let devices = devices(project);
    if devices.is_empty() {
        let rest = ui.available_rect_before_wrap();
        ui.painter().text(rest.center(), Align2::CENTER_CENTER, "Add a Scope device to a chain to see its sound here", FontId::proportional(12.0), theme::text_dim());
        return;
    }
    // A chip for each device, in its track's colour: a click shows or hides it, Alt-click shows it alone.
    widgets::form(ui, |form| {
        form.line(|ui| {
            for (id, track, color) in &devices {
                let on = !panel.hidden.contains(id);
                let response = widgets::segment_in(ui, on, egui::RichText::new(track).color(if on { *color } else { theme::text_dim() }), *color)
                    .on_hover_text("Click to show or hide it, Alt-click to show it alone");
                if response.clicked() {
                    if ui.input(|i| i.modifiers.alt) {
                        panel.hidden = devices.iter().map(|d| d.0).filter(|d| d != id).collect();
                    } else if !panel.hidden.remove(id) {
                        panel.hidden.insert(*id);
                    }
                }
            }
        });
    });
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let ppp = ui.ctx().pixels_per_point();
    let samples = window * 60.0 / project.tempo * rate;
    panel.buckets = ((rect.width() * ppp).round() as usize).min(samples as usize).clamp(64, MOST);
    // Drawn on the GPU (`scope.wgsl`): the layers' colours, then each layer's stretches and the sum's.
    let layers: Vec<(&Vec<[f32; 2]>, Color32)> = match panel.show {
        Show::Sum => Vec::new(),
        show => {
            let alpha = if show == Show::Both { 0.45 } else { 0.7 };
            devices.iter().filter(|d| !panel.hidden.contains(&d.0)).filter_map(|(id, _, color)| panel.traces.lines.get(id).map(|line| (line, color.gamma_multiply(alpha)))).collect()
        }
    };
    let sum = panel.traces.lines.get(&SUM);
    // A line on every beat (or every 1/16 in a window shorter than one), stronger on the bars.
    let step = if window >= 1.0 { 1.0 } else { 0.25 };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let view = View {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        pass: ui.ctx().cumulative_pass_nr(),
        colors: layers.iter().map(|l| l.1).collect(),
        lines: layers.iter().map(|l| l.0.clone()).chain(sum.cloned()).collect(),
        sum: sum.is_some(),
        show: match panel.show {
            Show::Sum => 0.0,
            Show::Layers => 1.0,
            Show::Both => 2.0,
        },
        zoom: ZOOMS[panel.zoom.min(ZOOMS.len() - 1)],
        head: panel.traces.head.map_or(-1.0, |h| (h as f32 + 0.5) / panel.traces.buckets.max(1) as f32),
        buckets: panel.traces.buckets.max(1),
        grid: [(window / step).round() as f32, (project.beats_per_bar as f64 / step) as f32],
        size: [rect.width() * ppp, rect.height() * ppp],
        palette: [theme::bg(), theme::grid_bar(), theme::grid_beat(), if panel.show == Show::Sum { theme::text().gamma_multiply(0.8) } else { theme::text() }, theme::playhead().gamma_multiply(0.5)],
    };
    ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, view));
    ui.painter().text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, LENGTHS[panel.length.min(LENGTHS.len() - 1)].0, FontId::monospace(10.0), theme::text_dim());
    ui.ctx().request_repaint();
}

struct View {
    id: u64,
    pass: u64,
    /// How many stretches each line has.
    buckets: usize,
    /// The layers' colours, premultiplied.
    colors: Vec<Color32>,
    /// Each layer's stretches, then the sum's if there is one.
    lines: Vec<Vec<[f32; 2]>>,
    sum: bool,
    show: f32,
    zoom: f32,
    head: f32,
    /// Lines across, lines to a bar.
    grid: [f32; 2],
    size: [f32; 2],
    /// Background, bar lines, beat lines, the sum, the head.
    palette: [Color32; 5],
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
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("scope"), source: wgpu::ShaderSource::Wgsl(include_str!("scope.wgsl").into()) });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("scope"),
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("scope"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
    let premultiplied = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("scope"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_scope"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_scope"),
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
        let encode = |c: Color32| if p.srgb { Rgba::from(c).to_array() } else { c.to_array().map(|v| v as f32 / 255.0) };
        // Row 0 the layers' colours, then a row of (lowest, highest) for each line.
        let rows = 1 + self.lines.len() as u32;
        let size = wgpu::Extent3d { width: self.buckets as u32, height: rows, depth_or_array_layers: 1 };
        let mut texels: Vec<f32> = Vec::with_capacity(self.buckets * rows as usize * 4);
        for k in 0..self.buckets {
            texels.extend(self.colors.get(k).map_or([0.0; 4], |c| encode(*c)));
        }
        for line in &self.lines {
            texels.extend(line.iter().flat_map(|[lo, hi]| [*lo, *hi, 0.0, 0.0]));
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scope"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bytes: Vec<u8> = texels.iter().flat_map(|v| v.to_ne_bytes()).collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(self.buckets as u32 * 16), rows_per_image: Some(rows) },
            size,
        );
        let values: Vec<f32> = [self.size[0], self.size[1], self.buckets as f32, self.zoom, self.colors.len() as f32, self.show, if self.sum { 1.0 } else { 0.0 }, self.head, self.grid[0], self.grid[1], 0.0, 0.0]
            .into_iter()
            .chain(self.palette.into_iter().flat_map(encode))
            .collect();
        let uniform: Vec<u8> = values.into_iter().flat_map(f32::to_ne_bytes).collect();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("scope"), size: uniform.len() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&buffer, 0, &uniform);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scope"),
            layout: &p.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        p.groups.insert(self.id, group);
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(p) = resources.get::<Pipeline>() else { return };
        let Some(group) = p.groups.get(&self.id) else { return };
        pass.set_pipeline(&p.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..4, 0..1);
    }
}
