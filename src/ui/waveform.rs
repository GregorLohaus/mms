//! The look of a sound's wave, shared by clips, the Scope, the file preview and devices. The CPU
//! reduces the sound to how low and how high it gets in each column of the screen's pixels, and a
//! shader draws the trace through them (`trace`), so a wave is a single draw call and looks the same
//! from the whole song to single samples. Levels and meters fill each column on its own (`bars`). It
//! draws inside egui's own render pass through a paint callback, so it works with whichever backend
//! wgpu picked (Metal, Vulkan, DX12 or GL).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{Color32, Painter, Rect, Rgba, pos2};
use eframe::egui_wgpu::{self, wgpu};

/// Columns travel as an Rgba32Float texture this many columns wide, wrapping into rows.
const ROW: usize = 1024;
/// How many columns past either side of what is seen a trace is asked for, so that it goes on there.
const BESIDE: usize = 4;
/// How wide a trace's line is, and one laid over others, in points.
const LINE: f32 = 1.25;
const EDGE: f32 = 0.9;
/// How strong the halo around a line is.
const HALO: f32 = 0.05;
/// Between which heights, in points, a trace gets its halo: lower ones go without.
const HALO_FROM: [f32; 2] = [56.0, 96.0];
/// How opaque the fill of a wave is, from one that is a single line to one so dense that it is a band.
const FILL: [f32; 2] = [0.3, 0.9];
/// How many columns on either side say how dense a wave is.
const AROUND: usize = 16;

/// What a wave does in a column of pixels.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Column {
    /// How low and how high it gets, from -1 at the foot to 1 at the top.
    pub low: f32,
    pub high: f32,
    /// What its `Tint` reads: for Spectrum the shares of the bass and the highs, for Loudness the level.
    pub weights: [f32; 2],
    /// How many samples it holds; under one it shows a part of the way between two.
    pub held: f32,
}

impl Column {
    /// One with nothing in it.
    pub const GAP: Column = Column { low: 1.0, high: -1.0, weights: [0.0; 2], held: 0.0 };

    /// The furthest that many samples go.
    pub fn of([low, high]: [f32; 2]) -> Self {
        Self { low, high, weights: [0.0; 2], held: f32::INFINITY }
    }

    fn there(&self) -> bool {
        self.low <= self.high
    }
}

/// How the columns are coloured. Spectrum and Loudness read the weights in each column and use the
/// theme's wave colours, as opaque as they say (0 to 1).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tint {
    Flat(Color32),
    Spectrum(f32),
    Loudness(f32),
}

impl Tint {
    /// The colours its weights mix, or for Flat its own.
    fn colors(self) -> [Color32; 3] {
        let p = super::theme::current();
        match self {
            Tint::Flat(c) => [c; 3],
            Tint::Spectrum(_) => [p.wave_low, p.wave_mid, p.wave_high],
            Tint::Loudness(_) => [p.wave_quiet, p.wave_quiet, p.wave_loud],
        }
    }

    fn opacity(self) -> f32 {
        match self {
            Tint::Flat(_) => 1.0,
            Tint::Spectrum(o) | Tint::Loudness(o) => o,
        }
    }

    /// The colour a column of these weights is drawn in, mixed as the shader does.
    pub fn color(self, [a, b]: [f32; 2]) -> Color32 {
        let shares = match self {
            Tint::Flat(c) => return c,
            Tint::Spectrum(_) => [a, (1.0 - a - b).max(0.0), b],
            Tint::Loudness(_) => [1.0 - a, 0.0, a],
        };
        let colors = self.colors().map(|c| c.to_array());
        let [r, g, b, a] = [0, 1, 2, 3].map(|i| (0..3).map(|k| colors[k][i] as f32 * shares[k]).sum::<f32>() as u8);
        Color32::from_rgba_premultiplied(r, g, b, a).gamma_multiply(self.opacity())
    }
}

/// What a trace is among the others in its graph.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stands {
    /// A wave of its own: the denser it is, the more solid.
    Alone,
    /// One of several, which show through each other.
    Among,
    /// One of several with their sum over them.
    Under,
    /// The sum over them: its edges.
    Over,
}

/// The columns across a rectangle, one per pixel of the screen, that a wave is to fill.
#[derive(Clone, Copy, Debug)]
pub struct Across {
    /// Where the left edge of the first one is, and how wide each is, in points.
    pub left: f32,
    pub px: f32,
    pub count: usize,
}

impl Across {
    fn of(painter: &Painter, rect: Rect) -> Self {
        Self { left: rect.left(), px: 1.0 / painter.ctx().pixels_per_point(), count: columns_for(painter, rect) }
    }

    /// Where the left edge of the one numbered `k` is; that of the one after the last is their right edge.
    pub fn x(&self, k: usize) -> f32 {
        self.left + k as f32 * self.px
    }

    /// With so many more on either side.
    fn wider(self, by: usize) -> Self {
        Self { left: self.left - by as f32 * self.px, count: self.count + 2 * by, ..self }
    }

    /// A column for each, from where its middle is.
    pub fn map(&self, f: impl Fn(f32) -> Column) -> Vec<Column> {
        (0..self.count).map(|k| f(self.x(k) + 0.5 * self.px)).collect()
    }
}

/// How many columns there are across `rect`: one per physical pixel.
pub fn columns_for(painter: &Painter, rect: Rect) -> usize {
    ((rect.width() * painter.ctx().pixels_per_point()).round() as usize).max(1)
}

/// How strong the halo of a trace `height` points high is: chosen here, by how large it is, never by
/// who has it drawn. The halo is most of what a large trace covers, and can't be seen on a small one.
fn halo(height: f32) -> f32 {
    let [from, to] = HALO_FROM;
    let t = ((height - from) / (to - from)).clamp(0.0, 1.0);
    HALO * t * t * (3.0 - 2.0 * t)
}

/// How solid the fill of each column is, from 0 to 1. A wave seen as a line only just meets itself from
/// one column to the next; the more each column holds of the way the next one goes too, the denser it is.
fn solid(columns: &[Column]) -> Vec<f32> {
    let mut sums = Vec::with_capacity(columns.len() + 1);
    let (mut shared, mut all) = (0.0f32, 0.0f32);
    sums.push((shared, all));
    for pair in columns.windows(2) {
        let [a, b] = [pair[0], pair[1]];
        if a.there() && b.there() {
            shared += (a.high.min(b.high) - a.low.max(b.low)).max(0.0);
            all += a.high.max(b.high) - a.low.min(b.low);
        }
        sums.push((shared, all));
    }
    let ramp = |v: f32, from: f32, to: f32| ((v - from) / (to - from)).clamp(0.0, 1.0);
    let around = |k: usize, end: usize| (k.saturating_sub(AROUND), (k + AROUND).min(end));
    // Averaged once more, for it to change softly, over the columns there are.
    let mut rough = Vec::with_capacity(columns.len() + 1);
    let (mut total, mut count) = (0.0, 0.0f32);
    rough.push((total, count));
    for (k, c) in columns.iter().enumerate() {
        if c.there() {
            let (from, to) = around(k, sums.len() - 1);
            let ((s0, a0), (s1, a1)) = (sums[from], sums[to]);
            let dense = if a1 - a0 > 1e-6 { (s1 - s0) / (a1 - a0) } else { 0.0 };
            // Two sides apart from each other are no dense wave where single samples are seen.
            total += ramp(dense, 0.2, 0.8) * ramp(c.held.max(1e-6).log2(), 0.0, 3.0);
            count += 1.0;
        }
        rough.push((total, count));
    }
    (0..columns.len())
        .map(|k| {
            let (from, to) = around(k, columns.len());
            let ((t0, n0), (t1, n1)) = (rough[from], rough[to]);
            (t1 - t0) / (n1 - n0).max(1.0)
        })
        .collect()
}

/// Draws a wave through the columns that `columns` gives for those it is asked for, which go on past
/// the sides of `rect`; -1 is the bottom of `rect` and 1 the top.
pub fn trace(painter: &Painter, rect: Rect, tint: Tint, columns: impl FnOnce(Across) -> Vec<Column>) {
    trace_that(painter, rect, tint, Stands::Alone, columns);
}

/// A `trace` that shares its graph with others.
pub fn trace_that(painter: &Painter, rect: Rect, tint: Tint, stands: Stands, columns: impl FnOnce(Across) -> Vec<Column>) {
    let Some(rect) = seen(painter, rect) else { return };
    let columns = columns(Across::of(painter, rect).wider(BESIDE));
    let ppp = painter.ctx().pixels_per_point();
    let width = if stands == Stands::Over { EDGE } else { LINE };
    let (fill, opacity) = match stands {
        Stands::Alone => (FILL, 1.0),
        Stands::Among => ([0.3; 2], 1.0),
        Stands::Under => ([0.18; 2], 1.0),
        Stands::Over => ([0.0; 2], 0.8),
    };
    let solid = if fill[0] == fill[1] { vec![0.0; columns.len()] } else { solid(&columns) };
    add(painter, rect, tint, Drawn { bars: false, columns, solid, beside: BESIDE, line: [width * ppp * 0.5, halo(rect.height()), ppp, 0.0], fill: [fill[0], fill[1], opacity * tint.opacity(), 0.0] });
}

/// Draws the wave that `values` are from one side of `rect` to the other, as a cycle of an oscillator.
pub fn curve(painter: &Painter, rect: Rect, values: &[f32], color: Color32) {
    if values.len() < 2 {
        return;
    }
    let last = (values.len() - 1) as f32;
    let at = |v: f32| values[v as usize] + (values[(v as usize + 1).min(values.len() - 1)] - values[v as usize]) * v.fract();
    trace(painter, rect, Tint::Flat(color), |across| {
        let along = |k: usize| (across.x(k) - rect.left()) / rect.width() * last;
        (0..across.count)
            .map(|k| {
                let (a, b) = (along(k), along(k + 1));
                if b < 0.0 || a > last {
                    return Column::GAP;
                }
                let (a, b) = (a.max(0.0), b.min(last));
                let within = values[a.ceil() as usize..(b.floor() as usize + 1).max(a.ceil() as usize)].iter().copied();
                let [low, high] = within.chain([at(a), at(b)]).fold([f32::MAX, f32::MIN], |[l, h], v| [l.min(v), h.max(v)]);
                Column { held: b - a, ..Column::of([low, high]) }
            })
            .collect()
    });
}

/// Fills each column between its low and high value in one colour, for levels and meters: `columns`
/// are those across `rect`.
pub fn bars(painter: &Painter, rect: Rect, columns: Vec<[f32; 2]>, color: Color32) {
    let Some(rect) = seen(painter, rect) else { return };
    let columns: Vec<Column> = columns.into_iter().map(Column::of).collect();
    add(painter, rect, Tint::Flat(color), Drawn { bars: true, solid: vec![1.0; columns.len()], columns, beside: 0, line: [0.0; 4], fill: [1.0; 4] });
}

/// `rect` from pixel to pixel across, if any of it is in sight.
fn seen(painter: &Painter, rect: Rect) -> Option<Rect> {
    let ppp = painter.ctx().pixels_per_point();
    let snap = |x: f32| (x * ppp).round() / ppp;
    let rect = Rect::from_min_max(pos2(snap(rect.left()), rect.top()), pos2(snap(rect.right()), rect.bottom()));
    (rect.width() > 0.0 && rect.height() > 0.0 && painter.clip_rect().intersects(rect)).then_some(rect)
}

/// How a wave is drawn, as `waveform.wgsl` takes it.
struct Drawn {
    bars: bool,
    columns: Vec<Column>,
    solid: Vec<f32>,
    beside: usize,
    line: [f32; 4],
    fill: [f32; 4],
}

fn add(painter: &Painter, rect: Rect, tint: Tint, drawn: Drawn) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ppp = painter.ctx().pixels_per_point();
    let color = match tint {
        Tint::Flat(c) => c,
        _ => Color32::TRANSPARENT,
    };
    let count = drawn.columns.len();
    let wave = Wave {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        bars: drawn.bars,
        texels: texels(&drawn.columns, &drawn.solid),
        colors: [color, tint.colors()[0], tint.colors()[1], tint.colors()[2]],
        values: [
            [rect.width() * ppp, rect.height() * ppp, (count - 2 * drawn.beside) as f32, drawn.beside as f32],
            [count as f32, match tint {
                Tint::Flat(_) => 0.0,
                Tint::Spectrum(_) => 1.0,
                Tint::Loudness(_) => 2.0,
            }, 0.0, 0.0],
            drawn.line,
            drawn.fill,
        ],
    };
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, wave));
}

/// The columns as the shader reads them.
fn texels(columns: &[Column], solid: &[f32]) -> Vec<[f32; 4]> {
    let texel = |(c, solid): (&Column, &f32)| {
        let [a, b] = c.weights.map(|v| v.clamp(0.0, 1.0));
        [c.low, c.high, (a * 4095.0).floor() + b * 0.999, *solid]
    };
    columns.iter().zip(solid).map(texel).collect()
}

struct Wave {
    id: u64,
    bars: bool,
    texels: Vec<[f32; 4]>,
    colors: [Color32; 4],
    values: [[f32; 4]; 4],
}

/// What the waves of a frame are drawn with. All of them share one texture and one buffer, sent
/// together: hundreds of clips cost hardly more to get ready than one.
struct Pipeline {
    /// The trace's and the bars'.
    pipelines: [wgpu::RenderPipeline; 2],
    layout: wgpu::BindGroupLayout,
    srgb: bool,
    /// The columns of the frame's waves one after the other, and the values of each.
    texels: Vec<[f32; 4]>,
    values: Vec<[[f32; 4]; VALUES]>,
    /// Which of those a wave is.
    places: HashMap<u64, u32>,
    /// Whether they were sent: the next wave starts another frame, or another window's.
    sent: bool,
    shared: Option<Shared>,
}

/// How many times four numbers the shader takes for a wave, and how far apart those of two are.
const VALUES: usize = 8;
const STRIDE: usize = 256;

struct Shared {
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
}

impl Shared {
    /// Large enough for so many rows of columns and so many waves.
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, rows: u32, waves: u64) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("waveform"),
            size: wgpu::Extent3d { width: ROW as u32, height: rows, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("waveform"), size: waves * STRIDE as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let one = wgpu::BufferBinding { buffer: &buffer, offset: 0, size: wgpu::BufferSize::new((VALUES * 16) as u64) };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("waveform"),
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(one) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) }],
        });
        Self { texture, buffer, group }
    }
}

/// Builds the pipelines for the window's framebuffer; call once with egui's render state.
pub fn install(render: &egui_wgpu::RenderState) {
    render.renderer.write().callback_resources.insert(Pipeline::new(&render.device, render.target_format));
}

impl Pipeline {
    fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("waveform"), source: wgpu::ShaderSource::Wgsl(include_str!("waveform.wgsl").into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("waveform"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: None },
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("waveform"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        // egui blends premultiplied colour, so the waveform does too.
        let premultiplied = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let pipelines = [("vs_trace", "fs_trace"), ("vs_bars", "fs_bars")].map(|(vertex, fragment)| device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("waveform"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &shader, entry_point: Some(vertex), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: format, blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview: None,
            cache: None,
        }));
        Self { pipelines, layout, srgb: format.is_srgb(), texels: Vec::new(), values: Vec::new(), places: HashMap::new(), sent: true, shared: None }
    }
}

impl egui_wgpu::CallbackTrait for Wave {
    fn prepare(&self, _device: &wgpu::Device, _queue: &wgpu::Queue, _screen: &egui_wgpu::ScreenDescriptor, _encoder: &mut wgpu::CommandEncoder, resources: &mut egui_wgpu::CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(p) = resources.get_mut::<Pipeline>() else { return Vec::new() };
        if std::mem::take(&mut p.sent) {
            p.texels.clear();
            p.values.clear();
            p.places.clear();
        }
        // Color32 is premultiplied sRGB; an sRGB framebuffer wants it linear.
        let encode = |c: Color32| if p.srgb { Rgba::from(c).to_array() } else { c.to_array().map(|v| v as f32 / 255.0) };
        let [a, b, c, d] = self.colors.map(encode);
        let [size, mut count, line, fill] = self.values;
        count[2] = p.texels.len() as f32;
        p.places.insert(self.id, p.values.len() as u32);
        p.values.push([a, b, c, d, size, count, line, fill]);
        p.texels.extend(&self.texels);
        Vec::new()
    }

    /// Sends the frame's waves, all with the first of them.
    fn finish_prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, _encoder: &mut wgpu::CommandEncoder, resources: &mut egui_wgpu::CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(p) = resources.get_mut::<Pipeline>().filter(|p| !p.sent) else { return Vec::new() };
        p.sent = true;
        p.texels.resize(p.texels.len().next_multiple_of(ROW), [0.0; 4]);
        let rows = (p.texels.len() / ROW) as u32;
        let waves = p.values.len() as u64;
        let fits = p.shared.as_ref().is_some_and(|s| s.texture.height() >= rows && s.buffer.size() >= waves * STRIDE as u64);
        if !fits {
            let most = device.limits().max_texture_dimension_2d;
            p.shared = Some(Shared::new(device, &p.layout, rows.next_power_of_two().min(most).max(rows), waves.next_power_of_two()));
        }
        let Some(shared) = &p.shared else { return Vec::new() };
        queue.write_texture(
            shared.texture.as_image_copy(),
            &p.texels.iter().flatten().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(ROW as u32 * 16), rows_per_image: None },
            wgpu::Extent3d { width: ROW as u32, height: rows, depth_or_array_layers: 1 },
        );
        let mut values = vec![0u8; p.values.len() * STRIDE];
        for (to, wave) in values.chunks_exact_mut(STRIDE).zip(&p.values) {
            for (to, v) in to.chunks_exact_mut(4).zip(wave.iter().flatten()) {
                to.copy_from_slice(&v.to_ne_bytes());
            }
        }
        queue.write_buffer(&shared.buffer, 0, &values);
        Vec::new()
    }

    fn paint(&self, _info: eframe::egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(p) = resources.get::<Pipeline>() else { return };
        let (Some(place), Some(shared)) = (p.places.get(&self.id), &p.shared) else { return };
        pass.set_pipeline(&p.pipelines[self.bars as usize]);
        pass.set_bind_group(0, &shared.group, &[place * STRIDE as u32]);
        pass.draw(0..4, 0..self.values[0][2] as u32);
    }
}

/// Draws into a picture instead of a window, for tests.
#[cfg(test)]
pub mod testing {
    use super::*;
    use eframe::egui::{Context, LayerId, RawInput, vec2};

    /// The rows of pixels, from 0 to 1, that `paint` leaves of a clear picture `size` pixels large at
    /// `ppp` to a point.
    pub fn picture(size: [u32; 2], ppp: f32, paint: impl Fn(&Painter, Rect)) -> Vec<Vec<[f32; 4]>> {
        let crate::compositor::Gpu { device, queue } = crate::compositor::Gpu::headless().unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer = egui_wgpu::Renderer::new(&device, format, Default::default());
        renderer.callback_resources.insert(Pipeline::new(&device, format));
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(size[0] as f32, size[1] as f32) / ppp);
        let ctx = Context::default();
        ctx.set_pixels_per_point(ppp);
        let input = || RawInput { screen_rect: Some(rect), ..Default::default() };
        let fonts = ctx.run(input(), |_| {}).textures_delta;
        let output = ctx.run(input(), |ctx| paint(&ctx.layer_painter(LayerId::background()), rect));
        for (id, delta) in fonts.set.iter().chain(&output.textures_delta.set) {
            renderer.update_texture(&device, &queue, *id, delta);
        }
        let jobs = ctx.tessellate(output.shapes, ppp);
        let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
        let target = device.create_texture(&wgpu::TextureDescriptor { label: None, size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage, view_formats: &[] });
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: size, pixels_per_point: ppp };
        renderer.update_buffers(&device, &queue, &mut encoder, &jobs, &screen);
        let ops = wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store };
        let attachment = wgpu::RenderPassColorAttachment { view: &view, resolve_target: None, ops, depth_slice: None };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor { color_attachments: &[Some(attachment)], ..Default::default() }).forget_lifetime();
        renderer.render(&mut pass, &jobs, &screen);
        drop(pass);
        let stride = (size[0] * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (stride * size[1]) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None };
        encoder.copy_texture_to_buffer(target.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buffer, layout }, extent);
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = buffer.slice(..).get_mapped_range();
        data.chunks_exact(stride as usize).map(|row| row[..size[0] as usize * 4].chunks_exact(4).map(|p| [0, 1, 2, 3].map(|i| p[i] as f32 / 255.0)).collect()).collect()
    }

    /// How opaque each pixel of one column of a picture is, from the top.
    pub fn column(picture: &[Vec<[f32; 4]>], x: usize) -> Vec<f32> {
        picture.iter().map(|row| row[x][3]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{column, picture};
    use super::*;

    const WHITE: Tint = Tint::Flat(Color32::WHITE);

    fn level(v: f32) -> Column {
        Column { held: 0.5, ..Column::of([v, v]) }
    }

    #[test]
    fn a_curve_is_one_even_line() {
        let values: Vec<f32> = (0..400).map(|i| (i as f32 / 399.0 * std::f32::consts::TAU * 2.0).sin() * 0.9).collect();
        let drawn = picture([600, 200], 2.0, |painter, rect| curve(painter, rect, &values, Color32::WHITE));
        for x in 0..600 {
            let v = ((x as f32 + 0.5) / 600.0 * std::f32::consts::TAU * 2.0).sin() * 0.9;
            let y = (0.5 - v * 0.5) * 200.0;
            let line = column(&drawn, x);
            assert!(line[y as usize] > 0.95, "the line is there at {x}: {}", line[y as usize]);
            let far = line.iter().enumerate().filter(|(k, _)| (*k as f32 - y).abs() > 12.0).fold(0.0f32, |m, v| m.max(*v.1));
            assert!(far < 0.02, "and nothing far from it at {x}: {far}");
        }
    }

    #[test]
    fn a_trace_ends_at_a_gap_and_goes_on_past_the_edges() {
        // 40 points high, so without a halo.
        let drawn = picture([300, 80], 2.0, |painter, rect| {
            trace(painter, rect, WHITE, |across| across.map(|x| if (50.0..75.0).contains(&x) || x > 149.9 { Column::GAP } else { level(0.5) }));
        });
        let most = |x: usize| column(&drawn, x).into_iter().fold(0.0f32, f32::max);
        assert!(most(0) > 0.95 && most(98) > 0.95 && most(151) > 0.95, "{} {} {}", most(0), most(98), most(151));
        assert!((103..147).all(|x| most(x) == 0.0), "nothing in the gap");
        let bars = picture([300, 80], 1.0, |painter, rect| bars(painter, rect, (0..300).map(|k| if k % 2 == 0 { [-1.0, 0.0] } else { [1.0, -1.0] }).collect(), Color32::WHITE));
        assert!((0..300).all(|x| (column(&bars, x)[60] > 0.99) == (x % 2 == 0) && column(&bars, x)[20] == 0.0), "each bar on its own");
    }

    #[test]
    fn a_wave_wider_than_a_row_of_the_texture_is_whole() {
        let drawn = picture([2600, 40], 1.0, |painter, rect| trace(painter, rect, WHITE, |across| across.map(|x| level(x / 2600.0))));
        for x in 0..2600 {
            let y = (0.5 - x as f32 / 5200.0) * 40.0;
            assert!(column(&drawn, x)[y as usize] > 0.7, "at {x}");
        }
    }

    #[test]
    fn a_dense_wave_is_solid_and_a_line_is_not() {
        let mean = |columns: &[Column]| solid(columns).iter().sum::<f32>() / columns.len() as f32;
        let dense: Vec<Column> = (0..200).map(|k| Column::of([-0.5 - 0.1 * (k % 3) as f32, 0.6 - 0.1 * (k % 4) as f32])).collect();
        assert!(mean(&dense) > 0.9, "{}", mean(&dense));
        let wave = |k: usize| (k as f32 * 0.1).sin();
        let line: Vec<Column> = (0..200).map(|k| Column { held: 20.0, ..Column::of([wave(k).min(wave(k + 1)), wave(k).max(wave(k + 1))]) }).collect();
        assert!(mean(&line) < 0.05, "{}", mean(&line));
        // Two sides far apart, single samples in sight.
        let sides: Vec<Column> = (0..200).map(|_| Column { held: 0.5, ..Column::of([-0.5, 0.5]) }).collect();
        assert_eq!(mean(&sides), 0.0);
        // Nothing beside it makes it no less dense.
        let beside: Vec<Column> = std::iter::repeat_n(Column::GAP, 50).chain(dense.iter().copied()).collect();
        assert!((solid(&beside)[50] - solid(&dense)[0]).abs() < 0.01);
        assert!(solid(&dense).windows(2).all(|p| (p[0] - p[1]).abs() < 0.1), "it changes softly");
    }

    #[test]
    fn the_halo_comes_with_the_height_without_a_jump() {
        assert_eq!((halo(40.0), halo(200.0)), (0.0, HALO));
        let halos: Vec<f32> = (0..200).map(|h| halo(h as f32)).collect();
        assert!(halos.windows(2).all(|p| p[1] >= p[0] && p[1] - p[0] < 0.003));
    }

    /// What the shader finds once for each column is what looking from each pixel for the nearest of
    /// the lines gives.
    #[test]
    fn a_line_is_as_wide_as_it_is_far_from_each_pixel() {
        // One that leaps from pixel to pixel as noise does may be a little off, where nobody sees it.
        let sizes = [(1.0f32, [240u32, 80u32]), (2.0, [480, 160]), (3.0, [240, 160])];
        for ((ppp, size), (turn, most)) in sizes.into_iter().flat_map(|s| [(s, (0.1f32, 0.04)), (s, (0.9, 0.3))]) {
            let v = |k: f32| (k * turn).sin() * 0.8 * (k * 0.05).cos();
            let wave = move |across: Across| (0..across.count).map(|k| Column { held: 0.5, ..Column::of([v(k as f32) - 0.1, v(k as f32)]) }).collect();
            // 80 points high at the most, and drawn as the sum: no fill.
            let drawn = picture(size, ppp, |painter, rect| trace_that(painter, rect, WHITE, Stands::Over, wave));
            let halo = halo(size[1] as f32 / ppp);
            let point = |k: i32, lower: f32| [k as f32, (0.5 - (v((k + BESIDE as i32) as f32) - lower) * 0.5) * size[1] as f32];
            let segment = |[x, y]: [f32; 2], [ax, ay]: [f32; 2], [bx, by]: [f32; 2]| {
                let t = (((x - ax) * (bx - ax) + (y - ay) * (by - ay)) / ((bx - ax).powi(2) + (by - ay).powi(2))).clamp(0.0, 1.0);
                (x - ax - t * (bx - ax)).hypot(y - ay - t * (by - ay))
            };
            let (mut worst, mut total, mut count) = (0.0f32, 0.0, 0);
            for (y, row) in drawn.iter().enumerate() {
                for (x, pixel) in row.iter().enumerate() {
                    let line = |lower: f32| {
                        let d = (-4..4).map(|k| segment([x as f32, y as f32 + 0.5], point(x as i32 + k, lower), point(x as i32 + k + 1, lower))).fold(f32::MAX, f32::min);
                        (EDGE * ppp * 0.5 + 0.5 - d).clamp(0.0, 1.0) + halo * (-d / ppp).exp()
                    };
                    let off = (pixel[3] - (line(0.0) + line(0.1)).min(1.0) * 0.8).abs();
                    (worst, total, count) = (worst.max(off), total + off, count + 1);
                }
            }
            assert!(worst < most && total / (count as f32) < most * 0.04, "at {ppp}, {turn}: {worst} at worst, {} on average", total / count as f32);
        }
    }

    #[test]
    fn weights_mix_the_colours_as_the_shader_does() {
        let _ = super::super::theme::current();
        for (tint, weights) in [(Tint::Spectrum(1.0), [0.25, 0.5]), (Tint::Spectrum(0.5), [1.0, 0.0]), (Tint::Loudness(1.0), [0.7, 0.0])] {
            let drawn = picture([40, 40], 1.0, |painter, rect| trace(painter, rect, tint, |across| across.map(|_| Column { weights, ..level(0.0) })));
            let wanted = tint.color(weights).to_array().map(|v| v as f32 / 255.0);
            assert!((0..4).all(|i| (drawn[20][20][i] - wanted[i]).abs() < 0.03), "{tint:?}: {:?} {wanted:?}", drawn[20][20]);
        }
    }
}
