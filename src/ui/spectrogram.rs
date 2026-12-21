//! A scrolling spectrogram of any sound, drawn by `spectrogram.wgsl` inside egui's render pass
//! through a paint callback, as the EQ's spectrum is. Its caller hands it each frame the samples
//! that came since the last (mono, at their rate); it takes an FFT every so many of them, writes
//! each spectrum as a row of a ring texture on the GPU, only the new rows each frame, and the
//! shader scrolls through the ring, maps the height to a log frequency and colours the level from
//! the theme. It does nothing while it isn't drawn. How long it spans and the levels its colours
//! go between are its own settings, the same for every spectrogram, kept in `config.toml`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui::{self, Color32, Rgba, Sense, Ui};
use eframe::egui_wgpu::{self, wgpu};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::{theme, widgets};

/// Samples an FFT takes, and so the bins a row has (half of them).
const SIZE: usize = 2048;
const BINS: usize = SIZE / 2;
/// Rows in the ring: spectra across the span.
const ROWS: usize = 512;
/// The level a row starts at, under any floor.
const SILENT: f32 = -200.0;
/// Music has less energy up high: the levels are tilted by this many dB an octave around 1 kHz.
const TILT: f32 = 3.0;
/// The lowest frequency shown, in Hz; the highest is 20 kHz or the Nyquist frequency.
const LOWEST: f32 = 30.0;

/// The spans offered, in seconds, and the floors and ceilings, in dB.
pub const SPANS: [f32; 5] = [2.0, 4.0, 8.0, 16.0, 32.0];
pub const FLOORS: [f32; 5] = [-120.0, -100.0, -90.0, -80.0, -60.0];
pub const CEILINGS: [f32; 4] = [0.0, -12.0, -24.0, -36.0];

fn fft() -> &'static Arc<dyn Fft<f32>> {
    static PLAN: OnceLock<Arc<dyn Fft<f32>>> = OnceLock::new();
    PLAN.get_or_init(|| FftPlanner::new().plan_fft_forward(SIZE))
}

/// What a spectrogram keeps between frames: the latest samples, the ring of spectra, and which
/// rows of it the GPU is yet to get.
struct Ring {
    rate: f32,
    span: f32,
    /// Samples between two spectra, and how many came since the last.
    hop: usize,
    since: usize,
    /// The last `SIZE` samples.
    samples: std::collections::VecDeque<f32>,
    /// `ROWS` rows of `BINS` levels in dB.
    levels: Vec<f32>,
    /// The row the next spectrum goes in: the oldest.
    next: usize,
    /// The rows written since the GPU last took them, oldest first (all of them when it has to
    /// start over).
    dirty: Vec<usize>,
}

impl Ring {
    fn new(rate: f32, span: f32) -> Self {
        Self {
            rate,
            span,
            hop: ((span * rate / ROWS as f32).round() as usize).max(1),
            since: 0,
            samples: std::iter::repeat_n(0.0, SIZE).collect(),
            levels: vec![SILENT; ROWS * BINS],
            next: 0,
            dirty: (0..ROWS).collect(),
        }
    }

    fn feed(&mut self, fresh: &[f32]) {
        for &x in fresh {
            self.samples.pop_front();
            self.samples.push_back(x);
            self.since += 1;
            if self.since >= self.hop {
                self.since = 0;
                self.analyse();
            }
        }
    }

    /// A spectrum of the latest samples into the next row.
    fn analyse(&mut self) {
        let window = |i: usize| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / SIZE as f32).cos();
        let mut buffer: Vec<Complex<f32>> = self.samples.iter().enumerate().map(|(i, s)| Complex::new(s * window(i), 0.0)).collect();
        fft().process(&mut buffer);
        // A full-scale sine's bin reads 0 dB.
        let scale = 4.0 / SIZE as f32;
        let row = &mut self.levels[self.next * BINS..(self.next + 1) * BINS];
        for (level, c) in row.iter_mut().zip(&buffer) {
            *level = 20.0 * (c.norm() * scale).max(1e-10).log10();
        }
        if !self.dirty.contains(&self.next) {
            self.dirty.push(self.next);
        }
        self.next = (self.next + 1) % ROWS;
    }
}

/// A spectrogram filling the rest of `ui`, `id` telling it from others: time across (the newest at
/// the right), frequency up on a log scale, the level coloured from the theme's background through
/// its waveform colours to its brightest. `fresh` is the sound that came since the last frame, at
/// `rate`. Right-click it for how long it spans and the levels its colours span.
pub fn show(ui: &mut Ui, id: egui::Id, rate: f32, fresh: &[f32]) -> egui::Response {
    let rect = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(rect, Sense::click());
    widgets::name_area(&response, "Spectrogram");
    let settings = crate::config::settings();
    let (span, floor, ceiling) = (settings.spectrogram_seconds, settings.spectrogram_floor, settings.spectrogram_ceiling);
    let ring: Arc<Mutex<Ring>> = ui.data_mut(|d| d.get_temp_mut_or_insert_with(id, || Arc::new(Mutex::new(Ring::new(rate, span)))).clone());
    if let Ok(mut r) = ring.lock() {
        if r.rate != rate || r.span != span {
            *r = Ring::new(rate, span);
        }
        r.feed(fresh);
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::bg());
    if rect.width() >= 2.0 && rect.height() >= 2.0 {
        let ppp = ui.ctx().pixels_per_point();
        let ramp = [theme::bg(), theme::wave_quiet(), theme::wave_high(), theme::violet(), theme::wave_low(), theme::wave_mid(), theme::wave_loud()];
        let highest = (rate * 0.5).min(20000.0);
        let view = View { id: id.value(), pass: ui.ctx().cumulative_pass_nr(), ring, ramp: ramp.to_vec(), freqs: [LOWEST, highest], range: [floor, ceiling], height: rect.height() * ppp };
        painter.add(egui_wgpu::Callback::new_paint_callback(rect, view));
        for hz in [100.0, 1000.0, 10000.0] {
            let y = rect.bottom() - (hz / LOWEST).ln() / (highest / LOWEST).ln() * rect.height();
            let label = if hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") };
            painter.text(egui::pos2(rect.right() - 3.0, y), egui::Align2::RIGHT_CENTER, label, egui::FontId::proportional(8.5), theme::text_dim().gamma_multiply(0.8));
        }
    }
    let response = response.on_hover_text(format!("The last {span:.0} s, {floor:.0} to {ceiling:.0} dB · right-click to change"));
    widgets::panel(&response, id.with("settings"), widgets::Opener::AtPointer(egui::PointerButton::Secondary), |ui| {
        widgets::table(ui, |table| {
            table.heading("Spectrogram");
            let pick = |table: &mut widgets::Table<'_>, label: &str, values: &[f32], current: f32, unit: &str| {
                table.row(label, |ui| {
                    let mut picked = None;
                    widgets::columns(ui, values.len(), |ui, k| {
                        if widgets::fill_segment(ui, values[k] == current, format!("{:.0}{unit}", values[k])).clicked() {
                            picked = Some(values[k]);
                        }
                    });
                    picked
                })
            };
            if let Some(v) = pick(table, "Span", &SPANS, span, " s") {
                crate::config::edit_settings(|s| s.spectrogram_seconds = v);
            }
            if let Some(v) = pick(table, "Floor", &FLOORS, floor, " dB") {
                crate::config::edit_settings(|s| s.spectrogram_floor = v);
            }
            if let Some(v) = pick(table, "Ceiling", &CEILINGS, ceiling, " dB") {
                crate::config::edit_settings(|s| s.spectrogram_ceiling = v);
            }
            table.note("For every spectrogram; kept in config.toml.");
        });
    });
    response
}

struct View {
    id: u64,
    pass: u64,
    ring: Arc<Mutex<Ring>>,
    ramp: Vec<Color32>,
    freqs: [f32; 2],
    range: [f32; 2],
    height: f32,
}

/// A spectrogram's ring on the GPU, and the pass it was last drawn in.
struct Texture {
    texture: wgpu::Texture,
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
    used: u64,
}

struct Pipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    srgb: bool,
    textures: HashMap<u64, Texture>,
}

/// How many passes a spectrogram's texture outlives its last drawing.
const KEEP: u64 = 600;

/// Builds the pipeline for the window's framebuffer; call once with egui's render state.
pub fn install(render: &egui_wgpu::RenderState) {
    let device = &render.device;
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("spectrogram"), source: wgpu::ShaderSource::Wgsl(include_str!("spectrogram.wgsl").into()) });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("spectrogram"),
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("spectrogram"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
    let premultiplied = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("spectrogram"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_spectrogram"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_spectrogram"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState { format: render.target_format, blend: Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }), write_mask: wgpu::ColorWrites::ALL })],
        }),
        multiview: None,
        cache: None,
    });
    let srgb = render.target_format.is_srgb();
    render.renderer.write().callback_resources.insert(Pipeline { pipeline, layout, srgb, textures: HashMap::new() });
}

/// The uniform's size: three vec4s and eight colours.
const UNIFORM: u64 = (3 + 8) * 16;

impl egui_wgpu::CallbackTrait for View {
    fn prepare(&self, device: &wgpu::Device, queue: &wgpu::Queue, _screen: &egui_wgpu::ScreenDescriptor, _encoder: &mut wgpu::CommandEncoder, resources: &mut egui_wgpu::CallbackResources) -> Vec<wgpu::CommandBuffer> {
        let Some(p) = resources.get_mut::<Pipeline>() else { return Vec::new() };
        // Those not drawn for a while let their textures go.
        p.textures.retain(|_, t| t.used + KEEP >= self.pass);
        let Ok(mut ring) = self.ring.lock() else { return Vec::new() };
        let fresh = !p.textures.contains_key(&self.id);
        let texture = p.textures.entry(self.id).or_insert_with(|| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("spectrogram"),
                size: wgpu::Extent3d { width: BINS as u32, height: ROWS as u32, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let uniform = device.create_buffer(&wgpu::BufferDescriptor { label: Some("spectrogram"), size: UNIFORM, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("spectrogram"),
                layout: &p.layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) }],
            });
            Texture { texture, uniform, group, used: self.pass }
        });
        texture.used = self.pass;
        // Only the rows written since the last frame, unless the texture is new.
        let rows: Vec<usize> = if fresh { (0..ROWS).collect() } else { std::mem::take(&mut ring.dirty) };
        ring.dirty.clear();
        for row in rows {
            let data: Vec<u8> = ring.levels[row * BINS..(row + 1) * BINS].iter().flat_map(|v| v.to_ne_bytes()).collect();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &texture.texture, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: row as u32, z: 0 }, aspect: wgpu::TextureAspect::All },
                &data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(BINS as u32 * 4), rows_per_image: Some(1) },
                wgpu::Extent3d { width: BINS as u32, height: 1, depth_or_array_layers: 1 },
            );
        }
        let encode = |c: Color32| if p.srgb { Rgba::from(c).to_array() } else { c.to_array().map(|v| v as f32 / 255.0) };
        let stops = self.ramp.len().min(8);
        let mut values = vec![ring.next as f32, ROWS as f32, BINS as f32, ring.rate / SIZE as f32, self.freqs[0], self.freqs[1], TILT, stops as f32, self.range[0], self.range[1], self.height, 0.0];
        for k in 0..8 {
            values.extend(encode(self.ramp[k.min(stops - 1)]));
        }
        let uniform: Vec<u8> = values.into_iter().flat_map(f32::to_ne_bytes).collect();
        queue.write_buffer(&texture.uniform, 0, &uniform);
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &egui_wgpu::CallbackResources) {
        let Some(p) = resources.get::<Pipeline>() else { return };
        let Some(texture) = p.textures.get(&self.id) else { return };
        pass.set_pipeline(&p.pipeline);
        pass.set_bind_group(0, &texture.group, &[]);
        pass.draw(0..4, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_lights_its_bin_and_rows_go_round() {
        let rate = 48000.0;
        let mut ring = Ring::new(rate, 4.0);
        ring.dirty.clear();
        let hop = ring.hop;
        assert_eq!(hop, 375, "512 rows over 4 s");
        let sine: Vec<f32> = (0..SIZE + 3 * hop).map(|i| (std::f32::consts::TAU * 3000.0 * i as f32 / rate).sin() * 0.5).collect();
        ring.feed(&sine);
        let written = (SIZE + 3 * hop) / hop;
        assert_eq!(ring.dirty.len(), written, "a row each hop, only those for the GPU");
        assert_eq!(ring.next, written);
        let last = &ring.levels[(ring.next - 1) * BINS..ring.next * BINS];
        let bin = (3000.0 / (rate / SIZE as f32)).round() as usize;
        assert!((last[bin] - (-6.0)).abs() < 1.5, "a half-scale sine reads about -6 dB in its bin: {}", last[bin]);
        assert!(last[bin / 3] < -60.0, "and little elsewhere: {}", last[bin / 3]);
        ring.feed(&vec![0.0; hop * ROWS]);
        assert_eq!(ring.next, written % ROWS, "the ring goes round");
        assert!(ring.dirty.len() <= ROWS);
    }
}
