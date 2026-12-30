//! Live spectra of an effect's sound before and after it, drawn behind its editor's plot while the
//! song plays. The renderer copies out the input and output of effects whose editors show one
//! (`AudioEngine::watch`); this takes an FFT of the latest of it each frame, and `spectrum.wgsl`
//! draws the result inside egui's render pass through a paint callback, like the waveform view.
//! The Meters panel draws the spectrum of what it meters the same way (`draw`), its peaks held
//! where the effects draw their input.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use eframe::egui::{self, Align2, Color32, FontId, Rect, Rgba, Stroke, Ui, pos2};
use eframe::egui_wgpu::{self, wgpu};
use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use super::theme;
use crate::session::Session;

/// Samples per analysis, and so how many the app keeps of each tapped effect.
pub const SIZE: usize = 4096;
/// The level at the bottom of a plot, and the one at its top.
const FLOOR: f32 = -90.0;
const CEILING: f32 = -6.0;
/// Music has less energy up high; tilting the levels by this many dB per octave around 1 kHz
/// keeps a typical mix roughly level across the plot.
const TILT: f32 = 4.5;
/// Points between the frequencies the spectrum is measured at; the shader interpolates between.
const STEP: f32 = 2.0;
/// How wide a drawn spectrum's levels are averaged about each frequency, in octaves from half of the weight
/// to half of it on the other side.
const AVERAGED: f32 = 1.0 / 7.0;
/// In how many seconds a drawn level goes most of the way up to a louder one, and down to a quieter one.
const RISE: f32 = 0.03;
const FALL: f32 = 0.15;
/// How opaque the fill under a drawn spectrum is, and under the faint one behind it.
const FILL: f32 = 0.4;
const FILL_BEHIND: f32 = 0.14;

/// The effects whose editors show what they hear, as a spectrum or a stereo picture.
pub fn shown_for(device: &str) -> bool {
    matches!(device, "EQ" | "Dynamic EQ" | "Multiband" | "De-esser" | "Amp" | "Auto Filter" | "Phaser" | "Frequency Shifter" | "Freeze" | "Pitch Shifter" | "Harmonizer" | "Utility")
}

/// Where a frequency sits across `rect`, on a log scale from 20 Hz to 20 kHz.
pub fn log_x(rect: Rect, hz: f32) -> f32 {
    rect.left() + ((hz / 20.0).ln() / (1000f32).ln()) * rect.width()
}

/// Lines across a plot `rect` wide at round frequencies, each named at its foot.
pub fn frequency_grid(painter: &egui::Painter, rect: Rect) {
    const LINES: [f32; 8] = [50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0];
    for (k, hz) in LINES.into_iter().enumerate() {
        let x = log_x(rect, hz);
        painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0_f32, theme::grid_sub()));
        let label = if hz >= 1000.0 { format!("{}k", hz / 1000.0) } else { format!("{hz}") };
        let color = theme::text_dim().gamma_multiply(0.7);
        let label = painter.layout_no_wrap(label, FontId::proportional(9.0), color);
        // Where it fits before the next line, or the edge.
        let end = LINES.get(k + 1).map_or(rect.right(), |next| log_x(rect, *next));
        if x + 3.0 + label.size().x <= end {
            painter.galley(pos2(x + 3.0, rect.bottom() - 3.0 - label.size().y), label, color);
        }
    }
}

pub fn x_hz(rect: Rect, x: f32) -> f32 {
    20.0 * (1000f32).powf(((x - rect.left()) / rect.width()).clamp(0.0, 1.0))
}

fn fft() -> &'static Arc<dyn Fft<f32>> {
    static PLAN: OnceLock<Arc<dyn Fft<f32>>> = OnceLock::new();
    PLAN.get_or_init(|| FftPlanner::new().plan_fft_forward(SIZE))
}

/// The power of the last `SIZE` samples in each bin, a full-scale sine's being 1.
fn power(samples: &VecDeque<f32>) -> Option<Vec<f32>> {
    if samples.len() < SIZE {
        return None;
    }
    let window = |i: usize| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / SIZE as f32).cos();
    let mut buffer: Vec<Complex<f32>> = samples.iter().skip(samples.len() - SIZE).enumerate().map(|(i, s)| Complex::new(s * window(i), 0.0)).collect();
    fft().process(&mut buffer);
    // A full-scale sine's bin reads 0 dB: the Hann window keeps half the amplitude, the FFT splits it in two.
    let scale = 4.0 / SIZE as f32;
    Some(buffer[..=SIZE / 2].iter().map(|c| (c.norm() * scale).powi(2)).collect())
}

/// The tilted level in dB of `power` at `hz`.
fn tilted(power: f32, hz: f32) -> f32 {
    10.0 * power.max(1e-18).log10() + TILT * (hz / 1000.0).log2()
}

/// The tilted level in dB of the last `SIZE` samples at each of `freqs`, for a spectrum that is drawn: an
/// average of the bins about each, weighted by a bell. That is as wide everywhere on the log scale, but
/// where the bins are further apart than that, in the bass, as wide as they are. So the curve has no corners,
/// neither at a bin nor where one way to average ends and another begins.
pub fn curve(samples: &VecDeque<f32>, rate: f32, freqs: &[f32]) -> Option<Vec<f32>> {
    let power = power(samples)?;
    let per_hz = SIZE as f32 / rate;
    // A bell is 2.355 times as wide at half its height as its deviation.
    let spread = (2f32.powf(AVERAGED / 2.0) - 2f32.powf(-AVERAGED / 2.0)) / 2.355;
    Some(
        freqs
            .iter()
            .map(|hz| {
                let centre = hz * per_hz;
                let deviation = (centre * spread).max(0.7);
                // To where a bin 60 dB louder than those in the middle doesn't come in with a step.
                let reach = (5.3 * deviation) as usize + 1;
                let (mut sum, mut total) = (0.0, 0.0);
                let mut side = |bins: &mut dyn Iterator<Item = &f32>, first: f32| {
                    // Each weight from the one before it: a bell's falls by a factor that itself falls by the same one each time.
                    let mut weight = (-0.5 * (first / deviation).powi(2)).exp();
                    let mut falls = (-(first + 0.5) / (deviation * deviation)).exp();
                    let faster = (-1.0 / (deviation * deviation)).exp();
                    for power in bins.take(reach) {
                        sum += power * weight;
                        total += weight;
                        weight *= falls;
                        falls *= faster;
                    }
                };
                let above = (centre.max(0.0) as usize + 1).min(power.len());
                side(&mut power[above..].iter(), above as f32 - centre);
                side(&mut power[..above].iter().rev(), centre - (above as f32 - 1.0));
                tilted(if total > 0.0 { sum / total } else { 0.0 }, *hz)
            })
            .collect(),
    )
}

/// The tilted level in dB of the last `SIZE` samples at each of `freqs`, smoothed across a twelfth
/// of an octave: an average of the bins around each frequency where they lie that close together,
/// and between the two nearest bins where they lie further apart (in the bass). For what follows a sound.
pub fn levels(samples: &VecDeque<f32>, rate: f32, freqs: &[f32]) -> Option<Vec<f32>> {
    let power = power(samples)?;
    let at = |bin: f32| {
        let i = (bin.max(0.0) as usize).min(power.len() - 2);
        let t = (bin - i as f32).clamp(0.0, 1.0);
        power[i] + (power[i + 1] - power[i]) * t
    };
    let per_hz = SIZE as f32 / rate;
    let half = 2f32.powf(1.0 / 24.0);
    Some(
        freqs
            .iter()
            .map(|hz| {
                let (lo, hi) = (hz / half * per_hz, hz * half * per_hz);
                let mean = if hi - lo < 2.0 {
                    at(hz * per_hz)
                } else {
                    // Weighted toward the middle, so neighbouring points overlap smoothly.
                    let (from, to) = (lo.ceil() as usize, (hi.floor() as usize).min(power.len() - 1));
                    let centre = hz * per_hz;
                    let weight = |k: usize| 1.0 - (k as f32 - centre).abs() / (hi - centre).max(1.0);
                    let (sum, total) = (from..=to).fold((0.0, 0.0), |(s, w), k| (s + power[k] * weight(k).max(0.0), w + weight(k).max(0.0)));
                    if total > 0.0 { sum / total } else { at(centre) }
                };
                tilted(mean, *hz)
            })
            .collect(),
    )
}

/// The frequencies a plot `rect` wide measures at, a couple of points apart.
pub fn frequencies(rect: Rect) -> Vec<f32> {
    (0..=(rect.width() / STEP) as usize).map(|i| x_hz(rect, rect.left() + i as f32 * STEP)).collect()
}

/// How high a level in dB (as `levels` gives it) stands in a plot, from 0 at its bottom to 1 at its top.
pub fn height(db: f32) -> f32 {
    ((db - FLOOR) / (CEILING - FLOOR)).clamp(0.0, 1.0)
}

/// The level in dB (as `levels` gives it) at `height`.
pub fn db_at(height: f32) -> f32 {
    FLOOR + height * (CEILING - FLOOR)
}

/// Smooths `fresh` into the levels kept under `id`: they rise over a frame or two and fall slower.
pub fn smoothed(ui: &Ui, id: egui::Id, fresh: Vec<f32>) -> Vec<f32> {
    let dt = ui.input(|i| i.stable_dt).min(0.1);
    let [rise, fall] = [RISE, FALL].map(|time| 1.0 - (-dt / time).exp());
    let mut kept: Vec<f32> = ui.data(|d| d.get_temp(id)).filter(|k: &Vec<f32>| k.len() == fresh.len()).unwrap_or_else(|| fresh.clone());
    for (k, f) in kept.iter_mut().zip(&fresh) {
        // Nothing below the plot takes time to come up from.
        let from = k.max(FLOOR);
        *k = from + (f.max(FLOOR) - from) * if *f > from { rise } else { fall };
    }
    ui.data_mut(|d| d.insert_temp(id, kept.clone()));
    kept
}

/// Paints the spectrum of `device`'s input (faint) and output into `rect` while it hears anything. The
/// output takes `colors` by band: the low one left of the first crossover (an x in `rect`), the
/// mid one up to the second, the high one past it.
pub fn paint(ui: &Ui, painter: &egui::Painter, rect: Rect, device: crate::model::Uid, session: &Session, colors: [Color32; 3], crossovers: [f32; 2]) {
    let Some(tap) = session.taps.get(&device).filter(|_| session.hearing(device)) else { return };
    let mono = |side: &VecDeque<[f32; 2]>| side.iter().map(|[l, r]| (l + r) * 0.5).collect();
    paint_two(ui, painter, rect, device, [mono(&tap.input), mono(&tap.output)], session.tap_rate, colors, crossovers);
}

/// Paints the spectra of two of `device`'s sounds at `rate` as `paint` does, the first faint.
#[allow(clippy::too_many_arguments)]
pub fn paint_two(ui: &Ui, painter: &egui::Painter, rect: Rect, device: crate::model::Uid, sounds: [VecDeque<f32>; 2], rate: f32, colors: [Color32; 3], crossovers: [f32; 2]) {
    let freqs = frequencies(rect);
    let id = ui.id().with(("spectrum", device));
    let mut rows = sounds.iter().enumerate().map(|(k, samples)| {
        let fresh = curve(samples, rate, &freqs)?;
        Some(smoothed(ui, id.with(k), fresh).into_iter().map(height).collect::<Vec<f32>>())
    });
    let (Some(Some(before)), Some(Some(after))) = (rows.next(), rows.next()) else { return };
    let across = |x: f32| (x - rect.left()) / rect.width();
    draw(painter, rect, [before, after], theme::text_dim(), colors, crossovers.map(across));
}

/// Draws two curves of heights (0 to 1, evenly spaced across `rect`) through the GPU: the first a
/// faint fill in `before`, the second an even fill in `colors` by band with a line along its top,
/// the low colour left of the first crossover, the mid one up to the second, the high one past it
/// (each from 0 to 1 across `rect`).
pub fn draw(painter: &egui::Painter, rect: Rect, levels: [Vec<f32>; 2], before: Color32, colors: [Color32; 3], crossovers: [f32; 2]) {
    if levels[0].len() < 2 || levels[0].len() != levels[1].len() {
        return;
    }
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let ctx = painter.ctx();
    let ppp = ctx.pixels_per_point();
    let view = View {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        pass: ctx.cumulative_pass_nr(),
        levels,
        before,
        colors,
        crossovers,
        size: [rect.width() * ppp, rect.height() * ppp],
        width: 1.5 * ppp,
    };
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, view));
}

struct View {
    id: u64,
    pass: u64,
    levels: [Vec<f32>; 2],
    before: Color32,
    colors: [Color32; 3],
    crossovers: [f32; 2],
    size: [f32; 2],
    width: f32,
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
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("spectrum"), source: wgpu::ShaderSource::Wgsl(include_str!("spectrum.wgsl").into()) });
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("spectrum"),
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("spectrum"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
    let premultiplied = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("spectrum"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState { module: &shader, entry_point: Some("vs_spectrum"), compilation_options: Default::default(), buffers: &[] },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_spectrum"),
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
        let columns = self.levels[0].len() as u32;
        let size = wgpu::Extent3d { width: columns, height: 2, depth_or_array_layers: 1 };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("spectrum"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let data: Vec<u8> = self.levels.iter().flatten().flat_map(|v| v.to_ne_bytes()).collect();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(columns * 4), rows_per_image: Some(2) },
            size,
        );
        let encode = |c: Color32| if p.srgb { Rgba::from(c).to_array() } else { c.to_array().map(|v| v as f32 / 255.0) };
        let values: Vec<f32> = [self.before, self.colors[0], self.colors[1], self.colors[2]]
            .into_iter()
            .flat_map(encode)
            .chain([self.crossovers[0], self.crossovers[1], columns as f32, FILL_BEHIND, self.size[0], self.size[1], self.width, FILL])
            .collect();
        let uniform: Vec<u8> = values.into_iter().flat_map(f32::to_ne_bytes).collect();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor { label: Some("spectrum"), size: uniform.len() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        queue.write_buffer(&buffer, 0, &uniform);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("spectrum"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sine_peaks_at_its_frequency_at_full_scale() {
        let rate = 48000.0;
        let samples: VecDeque<f32> = (0..SIZE).map(|i| (std::f32::consts::TAU * 1000.0 * i as f32 / rate).sin()).collect();
        let freqs = [250.0, 1000.0, 4000.0];
        let db = levels(&samples, rate, &freqs).unwrap();
        assert!(db[1] > -8.0 && db[1] < 0.5, "a full-scale 1 kHz sine reads near 0 dB there, a little less for the smoothing: {db:?}");
        assert!(db[0] < -40.0 && db[2] < -40.0, "and little elsewhere: {db:?}");
        let drawn = curve(&samples, rate, &freqs).unwrap();
        assert!(drawn[1] > -10.0 && drawn[1] < 0.5 && drawn[0] < -40.0 && drawn[2] < -40.0, "drawn, it is a little wider and lower: {drawn:?}");
    }

    #[test]
    fn a_drawn_spectrum_has_no_corners() {
        // A chord and noise beside it, as music has.
        let rate = 48000.0;
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / u32::MAX as f32 - 0.5
        };
        let samples: VecDeque<f32> = (0..SIZE).map(|i| [55.0, 82.4, 110.0, 164.8, 440.0, 1318.5].iter().map(|hz| (std::f32::consts::TAU * hz * i as f32 / rate).sin() * 0.1).sum::<f32>() + noise() * 0.1).collect();
        let freqs = frequencies(Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(800.0, 200.0)));
        // How far a level is from half way between the two beside it, at the most: how sharp the sharpest corner is.
        let corner = |db: Vec<f32>| db.windows(3).map(|w| (w[1] - (w[0] + w[2]) * 0.5).abs()).fold(0.0, f32::max);
        let (drawn, followed) = (corner(curve(&samples, rate, &freqs).unwrap()), corner(levels(&samples, rate, &freqs).unwrap()));
        assert!(drawn < 3.0 && drawn < followed / 4.0, "{drawn} dB, where averages that end at a bin have {followed}");
    }
}
