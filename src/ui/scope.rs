//! The Scope panel: what the project's Scope devices hear, over a window of the song's time that
//! repeats with it: each device's sound in its track's colour, all of them added up, or both. It looks
//! as close at a part of the window as a few milliseconds, and at the lows, the mids or the highs
//! alone, for whether two sounds move together or against each other.

use std::collections::HashSet;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{self, Align2, Color32, FontId, Painter, Rect, Rgba, Sense, Stroke, Ui, pos2, vec2};
use eframe::{egui_wgpu, wgpu};

use super::axis::{self, Sight, TimeAxis};
use super::theme;
use super::widgets;
use crate::audio::scope::{MOST, SUM, Trace, Traces};
use crate::audio_data::Band;
use crate::keymap::{self, Action};
use crate::model::{Bars, Project, Uid};
use crate::session::{Session, Snap};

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

/// How many times larger the level can be drawn.
pub const LEVELS: [f32; 4] = [1.0, 2.0, 4.0, 8.0];

/// The closest look there is, in seconds across the panel.
const CLOSEST: f64 = 0.005;
/// The widest a texture is.
const WIDEST: usize = 8192;

fn band_tip(band: Band) -> String {
    let hz = |hz: f32| if hz < 1000.0 { format!("{hz} Hz") } else { format!("{} kHz", hz / 1000.0) };
    let (from, to) = band.range();
    let what = match band {
        Band::Full => return "The whole sound".into(),
        Band::Low => format!("What is under {}", hz(to)),
        Band::Mid => format!("What is between {} and {}", hz(from), hz(to)),
        Band::High => format!("What is over {}", hz(from)),
    };
    format!("{what}, each moment of it where it is in the whole sound. Only the picture changes")
}

pub struct ScopePanel {
    /// Which of `LENGTHS` the window is.
    pub length: usize,
    pub show: Show,
    /// What of the sounds is drawn.
    pub band: Band,
    /// Which of `LEVELS` each band is drawn at.
    levels: [usize; Band::ALL.len()],
    /// How much of the window is in sight.
    sight: Sight,
    /// Whether a drag moves it.
    panning: bool,
    /// The Scope devices left out of the layers.
    pub hidden: HashSet<Uid>,
    pub traces: Traces,
    /// How many stretches the window is kept in: a sample's worth each.
    pub buckets: usize,
    /// Whether the panel showed in the last frame: only then does the renderer send it anything.
    pub shown: bool,
}

impl Default for ScopePanel {
    fn default() -> Self {
        Self { length: 4, show: Show::Both, band: Band::Full, levels: [0; Band::ALL.len()], sight: Sight::default(), panning: false, hidden: HashSet::new(), traces: Traces::default(), buckets: 1, shown: false }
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

    /// Goes to another of `LENGTHS`, all of it in sight.
    pub fn set_length(&mut self, length: usize) {
        self.length = length;
        self.sight = Sight::default();
    }

    /// Which of `LEVELS` the band drawn is drawn at.
    pub fn level_mut(&mut self) -> &mut usize {
        &mut self.levels[self.band as usize]
    }

    pub fn level(&self) -> f32 {
        LEVELS[self.levels[self.band as usize]]
    }

    /// From which beat of the window to which is in sight.
    pub fn seen(&self, project: &Project) -> [f64; 2] {
        [self.sight.from, self.sight.to].map(|share| share * self.beats(project.beats_per_bar))
    }

    /// Has the window in sight from one of its beats to another.
    pub fn see(&mut self, project: &Project, [from, to]: [f64; 2]) -> Result<(), String> {
        let window = self.beats(project.beats_per_bar);
        let least = project.seconds_to_beats(CLOSEST).min(window);
        if from < 0.0 || to > window + 1e-9 || to - from < least - 1e-9 {
            return Err(format!("`from` and `to` are at least {least:.4} beats apart and within the {window} it shows"));
        }
        self.sight = Sight { from: from / window, to: (to / window).min(1.0) };
        Ok(())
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
    let devices = devices(project);
    let (painter, graph) = widgets::table(ui, |table| {
        table.heading_with("Scope", |ui| {
            for (i, (name, _)) in LENGTHS.iter().enumerate() {
                if widgets::segment(ui, panel.length == i, *name).on_hover_text("How much of the song the window spans").clicked() {
                    panel.set_length(i);
                }
            }
        });
        table.line(|ui| {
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
            if !devices.is_empty() {
                widgets::caption_cell(ui, "Tracks");
            }
            // A chip for each device, in its track's colour: a click shows or hides it, Alt-click shows it alone.
            for (id, track, color) in &devices {
                let on = !panel.hidden.contains(id);
                let response = widgets::segment_in(ui, on, track, *color)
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
        table.line(|ui| {
            widgets::caption_cell(ui, "Band");
            for band in Band::ALL {
                if widgets::segment(ui, panel.band == band, band.name()).on_hover_text(band_tip(band)).clicked() {
                    panel.band = band;
                }
            }
            widgets::caption_cell(ui, "Level");
            for (i, level) in LEVELS.iter().enumerate() {
                if widgets::segment(ui, *panel.level_mut() == i, format!("{level}×")).on_hover_text("How large the level is drawn, for each band on its own").clicked() {
                    *panel.level_mut() = i;
                }
            }
        });
        table.graph("Waves", table.room(), Sense::click())
    });
    let rect = graph.rect;
    if devices.is_empty() {
        widgets::placeholder(&painter, rect, "Add a Scope device to a chain to see its sound here");
        return;
    }
    let window = panel.beats(project.beats_per_bar);
    let seconds = project.beats_to_seconds(window);
    panel.buckets = ((seconds * rate).round() as usize).clamp(1, MOST);
    panel.traces.set_window(window, panel.buckets);
    panel.traces.settle(panel.band, seconds);
    if graph.double_clicked() && keymap::active(ui, Action::ShowAll) {
        panel.sight = Sight::default();
    }
    let panning = &mut panel.panning;
    let axis = panel.sight.go(rect, window, project.seconds_to_beats(CLOSEST), |axis| {
        // Nothing goes up or down here: that takes it along too, for a mouse's wheel.
        let mut down = 0.0;
        axis::wheel(ui, rect, axis, &mut down);
        axis::middle_pan(ui, rect, axis, &mut 0.0, panning);
        if down != 0.0 {
            axis.pan(-down);
        }
    });
    let sight = panel.sight;
    let bars = Bars::new(&project.meters()[..1]);
    axis::draw_grid(&painter, rect, &axis, &bars, Snap::Grid(axis.grid_step(project.beats_per_bar as f64, GRID_PX)));
    painter.hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, theme::grid_beat()));
    time_scale(&painter, rect, &axis, window / seconds);
    // Drawn on the GPU (`scope.wgsl`): the layers' colours, then each layer's columns and the sum's.
    let ppp = ui.ctx().pixels_per_point();
    let columns = ((rect.width() * ppp).round() as usize).clamp(64, WIDEST);
    let line = |trace: &Trace| trace.columns([sight.from, sight.to], columns);
    let layers: Vec<(Vec<[f32; 2]>, Color32)> = match panel.show {
        Show::Sum => Vec::new(),
        _ => devices.iter().filter(|d| !panel.hidden.contains(&d.0)).filter_map(|(id, _, color)| panel.traces.lines.get(id).map(|trace| (line(trace), *color))).collect(),
    };
    let sum = panel.traces.lines.get(&SUM).filter(|_| panel.show != Show::Layers).map(line);
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let view = View {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        pass: ui.ctx().cumulative_pass_nr(),
        colors: layers.iter().map(|l| l.1).collect(),
        sum: sum.is_some(),
        lines: layers.into_iter().map(|l| l.0).chain(sum).collect(),
        show: match panel.show {
            Show::Sum => 0.0,
            Show::Layers => 1.0,
            Show::Both => 2.0,
        },
        level: panel.level(),
        head: panel.traces.head.map_or(-1.0, |h| (((h as f64 + 0.5) / panel.traces.buckets.max(1) as f64 - sight.from) * sight.closer()) as f32),
        buckets: columns,
        size: [rect.width() * ppp, rect.height() * ppp],
        ppp,
        palette: [theme::text(), theme::playhead().gamma_multiply(0.5)],
    };
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, view));
    let length = LENGTHS[panel.length.min(LENGTHS.len() - 1)].0;
    let said = if sight.whole() { length.into() } else { format!("{} of {length}", milliseconds(seconds * 1000.0 * (sight.to - sight.from))) };
    painter.text(rect.left_top() + vec2(6.0, 4.0), Align2::LEFT_TOP, said, FontId::monospace(10.0), theme::text_dim());
    ui.ctx().request_repaint();
}

/// How near each other the grid's lines and the times under them come.
const GRID_PX: f32 = 24.0;
const TIME_PX: f64 = 72.0;

fn milliseconds(ms: f64) -> String {
    if ms >= 100.0 { format!("{ms:.0} ms") } else { format!("{} ms", (ms * 10.0).round() / 10.0) }
}

/// The milliseconds from one time under the waves to the next: 1, 2 or 5 of some power of ten, `least`
/// or more.
fn time_step(least: f64) -> f64 {
    let ten = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * ten).find(|step| *step >= least * (1.0 - 1e-9)).unwrap_or(ten * 10.0)
}

/// The time since the window's start along the foot of `rect`, `rate` beats of `axis` to a second.
fn time_scale(painter: &Painter, rect: Rect, axis: &TimeAxis, rate: f64) {
    let beats = rate / 1000.0;
    let step = time_step(TIME_PX / (axis.px_per_beat as f64 * beats));
    // Closer than the finest of the grid's lines, these take their place.
    let (top, color) = if axis.width(axis.grid_step(1.0, 0.0)) > TIME_PX as f32 { (rect.top(), theme::grid_sub()) } else { (rect.bottom() - 5.0, theme::text_dim()) };
    let (from, to) = axis.visible(rect);
    for k in (from / beats / step).ceil() as i64..=(to / beats / step).floor() as i64 {
        let ms = k as f64 * step;
        let x = axis.line(ms * beats) + 0.5;
        painter.line_segment([pos2(x, top), pos2(x, rect.bottom())], Stroke::new(1.0_f32, color));
        painter.text(pos2(x + 3.0, rect.bottom() - 2.0), Align2::LEFT_BOTTOM, milliseconds(ms), FontId::monospace(10.0), theme::text_dim());
    }
}

struct View {
    id: u64,
    pass: u64,
    /// How many stretches each line has.
    buckets: usize,
    /// The layers' colours.
    colors: Vec<Color32>,
    /// Each layer's stretches, then the sum's if there is one.
    lines: Vec<Vec<[f32; 2]>>,
    sum: bool,
    show: f32,
    level: f32,
    head: f32,
    size: [f32; 2],
    /// Pixels to a point, so lines are a point wide.
    ppp: f32,
    /// The sum, the head.
    palette: [Color32; 2],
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
        let values: Vec<f32> = [self.size[0], self.size[1], self.buckets as f32, self.level, self.colors.len() as f32, self.show, if self.sum { 1.0 } else { 0.0 }, self.head, self.ppp, 0.0, 0.0, 0.0]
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

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2};

    #[test]
    fn times_are_a_round_step_apart() {
        for (least, step) in [(0.7, 1.0), (1.0, 1.0), (1.3, 2.0), (21.0, 50.0), (60.0, 100.0), (0.03, 0.05), (1000.0, 1000.0)] {
            assert!((time_step(least) - step).abs() < 1e-9, "{least}: {}", time_step(least));
        }
    }

    /// Two layers a few milliseconds apart are looked at up close, where the pointer is, and all of
    /// the window again.
    #[test]
    fn the_wheel_goes_closer_and_along_and_a_double_click_shows_all() {
        let mut project = Project::empty();
        project.tempo = 120.0;
        let track = project.add_track("Kick");
        let id = project.new_id();
        project.track_mut(track).unwrap().devices.push(crate::model::Device::create("Scope", id).unwrap());
        let mut session = Session::default();
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |session: &mut Session, events: Vec<Event>, modifiers: Modifiers| {
            time += 0.02;
            let input = egui::RawInput { events, modifiers, time: Some(time), screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 400.0))), ..Default::default() };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| show(ui, &project, session));
            });
        };
        let at = pos2(200.0, 250.0);
        let wheel = |x: f32, y: f32, modifiers| Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(x, y), modifiers };
        frame(&mut session, vec![], Modifiers::NONE);
        frame(&mut session, vec![Event::PointerMoved(at)], Modifiers::NONE);
        assert_eq!((session.scope_panel.seen(&project), session.scope_panel.traces.buckets), ([0.0, 4.0], 96000));
        frame(&mut session, vec![Event::Zoom(20.0)], Modifiers::NONE);
        let [from, to] = session.scope_panel.seen(&project);
        assert!(((to - from) - 0.2).abs() < 1e-3 && (from - 0.95).abs() < 0.01, "the beat under the pointer stays there: {from} to {to}");
        for sideways in [(-40.0, 0.0), (0.0, -40.0)] {
            let [before, _] = session.scope_panel.seen(&project);
            frame(&mut session, vec![wheel(sideways.0, sideways.1, Modifiers::NONE)], Modifiers::NONE);
            (0..30).for_each(|_| frame(&mut session, vec![], Modifiers::NONE));
            let [after, end] = session.scope_panel.seen(&project);
            assert!((after - before - 0.01).abs() < 1e-3 && ((end - after) - 0.2).abs() < 1e-3, "{sideways:?}: {before} to {after}");
        }
        for pressed in [true, false, true, false] {
            frame(&mut session, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }], Modifiers::NONE);
        }
        assert_eq!(session.scope_panel.seen(&project), [0.0, 4.0]);
    }
}
