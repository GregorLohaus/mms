//! GPU video compositor shared by the preview and the export, so both always show the same picture.
//!
//! The scene is plain data: layers, each a picture with the built-in effects of its track's
//! device chain in their order and an opacity, seen through a perspective camera. wgpu picks the platform API (Metal, Vulkan, DX12, GL) at runtime, so nothing
//! here is platform specific. The preview renders on egui's device into a texture egui draws; the
//! export renders on its own headless device and reads the frames back for the encoder.

pub mod look;
pub mod mask;
mod plane;
pub mod screen;

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui_wgpu::wgpu;

use crate::model::Stroke;

pub use look::{Look, look};
pub use plane::Plane;
pub use screen::Screen;

/// The camera sits this many canvas heights in front of the canvas plane (a ~37° vertical field of view).
const DISTANCE: f32 = 1.5;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Where a layer sits. x and y are in half-canvas units (+y up), z in half-canvas widths toward the
/// camera. Rotations are radians: tilt about x, turn about y, and roll, which is clockwise on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self { position: [0.0; 3], rotation: [0.0; 3], scale: 1.0 }
    }
}

/// The Color device.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Self { brightness: 0.0, contrast: 0.0, saturation: 1.0, hue: 0.0 }
    }
}

impl Grade {
    pub fn graded(&self) -> bool {
        self.brightness.abs() > 1e-3 || self.contrast.abs() > 1e-3 || (self.saturation - 1.0).abs() > 1e-3 || self.hue.abs() > 0.05
    }
}

/// One built-in video effect, as a track's device chain has it at a moment. Blur is a radius in
/// pixels of a 1080-line picture.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Transform(Transform),
    Grade(Grade),
    Blur(f32),
    Key(Key),
    Mask(mask::Mask),
    /// The picture in one colour (straight RGBA), its shape kept: an onion skin.
    Tint([f32; 4]),
}

/// A blur radius in pixels of a picture `height` lines high.
fn blur_radius(blur: f32, height: u32) -> u32 {
    if blur <= 0.05 { 0 } else { (blur * height as f32 / 1080.0).round() as u32 }
}

/// The Chroma Key device: a screen colour taken out of a layer's picture. Colours are 0..1 in
/// the picture's own (gamma-encoded) values; Shrink (negative grows) and Soften are pixels of a
/// 1080-line image; crops are fractions of each side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub color: [f32; 3],
    pub strength: f32,
    pub balance: f32,
    pub clip_black: f32,
    pub clip_white: f32,
    pub shrink: f32,
    pub soften: f32,
    pub despill: f32,
    /// Left, right, top, bottom.
    pub crop: [f32; 4],
    /// Shows the matte, white where the picture stays, instead of the keyed picture.
    pub matte: bool,
}

/// As the Chroma Key device starts.
impl Default for Key {
    fn default() -> Self {
        let [r, g, b] = crate::model::key::GREEN_SCREEN;
        Self { color: [r / 255.0, g / 255.0, b / 255.0], strength: 1.0, balance: 0.5, clip_black: 0.1, clip_white: 0.9, shrink: 0.0, soften: 0.0, despill: 1.0, crop: [0.0; 4], matte: false }
    }
}

/// The scene's single camera, relative to its resting place: position in the same units as a layer,
/// rotation in radians (tilt, pan, roll), and zoom as a multiple of the resting focal length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self { position: [0.0; 3], rotation: [0.0; 3], zoom: 1.0 }
    }
}

/// What a picture is made of: RGBA8 pixels (unpremultiplied), or an animation frame's brush
/// strokes, drawn on the GPU.
#[derive(Clone)]
pub enum Pixels {
    Raw(Arc<Vec<u8>>),
    Drawn(Arc<Vec<Stroke>>),
}

/// The same pixels or strokes as last time: shared, not equal.
impl PartialEq for Pixels {
    fn eq(&self, other: &Pixels) -> bool {
        match (self, other) {
            (Pixels::Raw(a), Pixels::Raw(b)) => Arc::ptr_eq(a, b),
            (Pixels::Drawn(a), Pixels::Drawn(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// Which ones they are, not what is in them.
impl std::fmt::Debug for Pixels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Pixels::Raw(pixels) => write!(f, "Raw({:p})", Arc::as_ptr(pixels)),
            Pixels::Drawn(strokes) => write!(f, "Drawn({:p})", Arc::as_ptr(strokes)),
        }
    }
}

/// A picture `size` pixels big. `slot` names the layer it belongs to, so its GPU texture is reused
/// while the same pixels keep arriving.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub slot: u64,
    pub pixels: Pixels,
    pub size: [u32; 2],
}

impl Image {
    pub fn raw(slot: u64, pixels: Arc<Vec<u8>>, size: [u32; 2]) -> Self {
        Self { slot, pixels: Pixels::Raw(pixels), size }
    }

    fn valid(&self) -> bool {
        self.size[0] > 0
            && self.size[1] > 0
            && match &self.pixels {
                Pixels::Raw(pixels) => pixels.len() >= self.size[0] as usize * self.size[1] as usize * 4,
                Pixels::Drawn(_) => true,
            }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub image: Image,
    /// A second frame to cross-fade toward, with the mix (Blend and Flow picture modes).
    pub blend: Option<(Image, f32)>,
    /// Width over height of the picture; the layer is fitted inside the canvas with this aspect.
    pub aspect: f32,
    /// In the order the track's devices have them. Transforms in a row nest, each moving the
    /// last; an effect after a Transform works on the moved picture, drawn into a frame of its own.
    pub effects: Vec<Effect>,
    pub opacity: f32,
}

impl Layer {
    /// Where its Transforms put it, for drawing over it.
    pub fn transforms(&self) -> Vec<Transform> {
        self.effects.iter().filter_map(|e| if let Effect::Transform(t) = e { Some(*t) } else { None }).collect()
    }

    /// Whether anything of it can be seen.
    fn shows(&self) -> bool {
        self.opacity > 0.001 && self.image.valid() && self.blend.as_ref().is_none_or(|b| b.0.valid() && b.0.size == self.image.size)
    }

    /// Its pictures, and those of the other tracks its masks are made of.
    fn images(&self) -> Vec<&Image> {
        let mattes = self.effects.iter().filter_map(|e| if let Effect::Mask(mask) = e { mask.matte() } else { None });
        let own = std::iter::once(&self.image).chain(self.blend.as_ref().map(|b| &b.0));
        own.chain(mattes.flat_map(|m| &m.layers).filter(|l| l.shows()).flat_map(Layer::images)).collect()
    }
}

/// Layers are drawn back to front in the order given.
#[derive(Clone)]
pub struct Scene {
    pub size: [u32; 2],
    pub camera: Camera,
    pub layers: Vec<Layer>,
}

type Mat4 = [[f32; 4]; 4];

fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [[0.0; 4]; 4];
    for (c, column) in out.iter_mut().enumerate() {
        for (r, value) in column.iter_mut().enumerate() {
            *value = (0..4).map(|k| a[k][r] * b[c][k]).sum();
        }
    }
    out
}

fn translate(x: f32, y: f32, z: f32) -> Mat4 {
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [x, y, z, 1.0]]
}

fn scale(x: f32, y: f32) -> Mat4 {
    [[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

fn rotate_x(a: f32) -> Mat4 {
    let (s, c) = a.sin_cos();
    [[1.0, 0.0, 0.0, 0.0], [0.0, c, s, 0.0], [0.0, -s, c, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

fn rotate_y(a: f32) -> Mat4 {
    let (s, c) = a.sin_cos();
    [[c, 0.0, -s, 0.0], [0.0, 1.0, 0.0, 0.0], [s, 0.0, c, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

fn rotate_z(a: f32) -> Mat4 {
    let (s, c) = a.sin_cos();
    [[c, s, 0.0, 0.0], [-s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]
}

/// Right-handed perspective into wgpu's 0..1 depth range.
fn perspective(fx: f32, fy: f32, near: f32, far: f32) -> Mat4 {
    [[fx, 0.0, 0.0, 0.0], [0.0, fy, 0.0, 0.0], [0.0, 0.0, far / (near - far), -1.0], [0.0, 0.0, near * far / (near - far), 0.0]]
}

/// Maps the unit quad (-1..1) of a layer to clip space, fitted to the canvas and then moved by
/// each transform in turn. With the camera at rest and one layer at z = 0 without tilt, this is
/// the flat fit-scale-offset-roll placement the 2D compositor always used.
fn layer_matrix(size: [u32; 2], camera: &Camera, aspect: f32, transforms: &[Transform]) -> Mat4 {
    let (w, h) = (size[0] as f32, size[1] as f32);
    let (half_w, half_h) = if aspect >= w / h { (w / 2.0, w / 2.0 / aspect) } else { (h / 2.0 * aspect, h / 2.0) };
    let unit = [w / 2.0, h / 2.0, w / 2.0];
    let model = transforms.iter().rev().fold(translate(0.0, 0.0, 0.0), |m, t| {
        [
            translate(t.position[0] * unit[0], t.position[1] * unit[1], t.position[2] * unit[2]),
            rotate_x(t.rotation[0]),
            rotate_y(t.rotation[1]),
            rotate_z(-t.rotation[2]),
            scale(t.scale, t.scale),
        ]
        .iter()
        .fold(m, |m, x| mul(&m, x))
    });
    let model = mul(&model, &scale(half_w, half_h));
    let distance = DISTANCE * h;
    let view = [
        rotate_z(camera.rotation[2]),
        rotate_y(-camera.rotation[1]),
        rotate_x(-camera.rotation[0]),
        translate(-camera.position[0] * unit[0], -camera.position[1] * unit[1], -(camera.position[2] * unit[2] + distance)),
    ]
    .iter()
    .fold(translate(0.0, 0.0, 0.0), |m, x| mul(&m, x));
    let focal = distance * camera.zoom.max(0.01);
    let projection = perspective(focal / (w / 2.0), focal / (h / 2.0), 1.0, distance * 100.0);
    mul(&projection, &mul(&view, &model))
}

/// Where a layer's corners (top-left, top-right, bottom-right, bottom-left) land on the canvas in
/// pixels, for drawing overlays; None when part of it is behind the camera.
pub fn corners(size: [u32; 2], camera: &Camera, aspect: f32, transforms: &[Transform]) -> Option<[[f32; 2]; 4]> {
    let m = layer_matrix(size, camera, aspect, transforms);
    let mut out = [[0.0; 2]; 4];
    for (i, (x, y)) in [(-1.0, 1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)].into_iter().enumerate() {
        let clip: Vec<f32> = (0..4).map(|r| m[0][r] * x + m[1][r] * y + m[3][r]).collect();
        if clip[3] <= 1e-6 {
            return None;
        }
        out[i] = [(clip[0] / clip[3] + 1.0) * 0.5 * size[0] as f32, (1.0 - clip[1] / clip[3]) * 0.5 * size[1] as f32];
    }
    Some(out)
}

fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

/// Placing a picture: `mix` toward its second image, `premultiplied` when an effect made it.
fn layer_uniform(size: [u32; 2], camera: &Camera, picture: &Picture, transforms: &[Transform], opacity: f32) -> Vec<u8> {
    let m = layer_matrix(size, camera, picture.aspect, transforms);
    let mut values: Vec<f32> = m.iter().flatten().copied().collect();
    values.extend([picture.mix, if picture.premultiplied { 1.0 } else { 0.0 }, opacity.clamp(0.0, 1.0), 0.0]);
    bytes(&values)
}

fn grade_uniform(g: &Grade, picture: &Picture) -> Vec<f32> {
    let (s, c) = g.hue.to_radians().sin_cos();
    let hue = [
        [0.213 + 0.787 * c - 0.213 * s, 0.715 - 0.715 * c - 0.715 * s, 0.072 - 0.072 * c + 0.928 * s, 0.0],
        [0.213 - 0.213 * c + 0.143 * s, 0.715 + 0.285 * c + 0.140 * s, 0.072 - 0.072 * c - 0.283 * s, 0.0],
        [0.213 - 0.213 * c - 0.787 * s, 0.715 - 0.715 * c + 0.715 * s, 0.072 + 0.928 * c + 0.072 * s, 0.0],
    ];
    let mut values: Vec<f32> = hue.iter().flatten().copied().collect();
    values.extend([g.saturation.max(0.0), 1.0 + g.contrast.clamp(-1.0, 1.0), g.brightness.clamp(-1.0, 1.0), if picture.premultiplied { 1.0 } else { 0.0 }]);
    values.extend([picture.mix, if g.hue.abs() > 0.05 { 1.0 } else { 0.0 }, 0.0, 0.0]);
    values
}

/// A layer's picture on its way through its effects: its image (cross-fading to a second one at
/// first), its size and aspect, and whether an effect has premultiplied it.
#[derive(Clone)]
struct Picture {
    a: wgpu::TextureView,
    b: wgpu::TextureView,
    mix: f32,
    size: [u32; 2],
    aspect: f32,
    premultiplied: bool,
}

impl Picture {
    /// What an effect made: one premultiplied image.
    fn made(&self, view: wgpu::TextureView) -> Self {
        Self { a: view.clone(), b: view, mix: 0.0, premultiplied: true, ..self.clone() }
    }
}

/// Divides read-back pixels' colours by their alpha, as pictures are kept.
fn unpremultiply(pixels: &mut [u8]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        if p[3] > 0 && p[3] < 255 {
            let a = p[3] as f32 / 255.0;
            for c in &mut p[..3] {
                *c = ((*c as f32 / a).round()).min(255.0) as u8;
            }
        }
    }
}

/// Runs `f` on a compositor of its own, on a headless GPU shared by whoever needs pictures made away
/// from the screen: built-in effects between plugins, and drawn frames as pixels.
pub fn offscreen<R>(f: impl FnOnce(&mut Compositor) -> Result<R, String>) -> Result<R, String> {
    static COMPOSITOR: std::sync::OnceLock<Result<std::sync::Mutex<Compositor>, String>> = std::sync::OnceLock::new();
    let compositor = COMPOSITOR.get_or_init(|| Gpu::headless().map(|gpu| std::sync::Mutex::new(Compositor::new(gpu))));
    let compositor = compositor.as_ref().map_err(|e| e.clone())?;
    f(&mut compositor.lock().unwrap_or_else(|e| e.into_inner()))
}

/// An animation frame as RGBA8 pixels (unpremultiplied, clear where nothing is drawn), for what
/// needs pixels rather than a texture: plugins, and the export. The last few are kept, as a frame
/// is held for many video frames.
pub fn rasterize(strokes: &Arc<Vec<Stroke>>, size: [u32; 2]) -> Result<Arc<Vec<u8>>, String> {
    type Made = (Arc<Vec<Stroke>>, [u32; 2], Arc<Vec<u8>>);
    static MADE: std::sync::Mutex<Vec<Made>> = std::sync::Mutex::new(Vec::new());
    if let Some((_, _, pixels)) = MADE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(s, at, _)| Arc::ptr_eq(s, strokes) && *at == size) {
        return Ok(pixels.clone());
    }
    let pixels = Arc::new(offscreen(|c| c.process(&Image { slot: u64::MAX, pixels: Pixels::Drawn(strokes.clone()), size }, &[]))?);
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    if made.len() >= 8 {
        made.remove(0);
    }
    made.push((strokes.clone(), size, pixels.clone()));
    Ok(pixels)
}

/// A wgpu device and queue: egui's own in the app, or a headless one for exports and tests.
#[derive(Clone)]
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    pub fn headless() -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
        }))
        .map_err(|e| format!("no GPU available for video: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("mms compositor"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| format!("GPU device: {e}"))?;
        Ok(Self { device, queue })
    }
}

struct Cached {
    pixels: Pixels,
    size: [u32; 2],
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

struct Target {
    size: [u32; 2],
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

pub struct Compositor {
    gpu: Gpu,
    layer_pipeline: wgpu::RenderPipeline,
    /// Draws a moved layer into a clear frame of its own, keeping its alpha.
    raster_pipeline: wgpu::RenderPipeline,
    grade_pipeline: wgpu::RenderPipeline,
    tint_pipeline: wgpu::RenderPipeline,
    segment_pipeline: wgpu::RenderPipeline,
    zero_pipeline: wgpu::RenderPipeline,
    fill_pipeline: wgpu::RenderPipeline,
    erase_pipeline: wgpu::RenderPipeline,
    stroke_layout: wgpu::BindGroupLayout,
    fill_layout: wgpu::BindGroupLayout,
    layer_layout: wgpu::BindGroupLayout,
    blur_pipeline: wgpu::RenderPipeline,
    blur_layout: wgpu::BindGroupLayout,
    key_pipeline: wgpu::RenderPipeline,
    mask_pipelines: mask::Pipelines,
    sampler: wgpu::Sampler,
    textures: HashMap<u64, Cached>,
    target: Option<Target>,
    /// Bumped whenever the output texture is recreated, so whoever displays it can re-bind.
    pub generation: u64,
}

fn texture_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    }
}

fn uniform_entry(visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry { binding: 0, visibility, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None }
}

impl Compositor {
    pub fn new(gpu: Gpu) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("compositor"), source: wgpu::ShaderSource::Wgsl(concat!(include_str!("compositor.wgsl"), include_str!("mask.wgsl")).into()) });
        let layer_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("layer"),
            entries: &[
                uniform_entry(wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT),
                texture_entry(1),
                texture_entry(2),
                wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
            ],
        });
        let blur_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blur"),
            entries: &[uniform_entry(wgpu::ShaderStages::FRAGMENT), texture_entry(1), texture_entry(2)],
        });
        let pipeline_with = |label: &str, layout: &wgpu::BindGroupLayout, vs: &str, fs: &str, topology: wgpu::PrimitiveTopology, blend: Option<wgpu::BlendState>, buffers: &[wgpu::VertexBufferLayout]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[layout], push_constant_ranges: &[] });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some(vs), compilation_options: Default::default(), buffers },
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                multiview: None,
                cache: None,
            })
        };
        let pipeline = |label: &str, layout: &wgpu::BindGroupLayout, vs: &str, fs: &str, topology: wgpu::PrimitiveTopology, blend: Option<wgpu::BlendState>| pipeline_with(label, layout, vs, fs, topology, blend, &[]);
        // Layers come premultiplied and blend over the canvas by their alpha, leaving it opaque.
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
        };
        let layer_pipeline = pipeline("layer", &layer_layout, "vs_layer", "fs_layer", wgpu::PrimitiveTopology::TriangleStrip, Some(over));
        let premultiplied = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let raster_pipeline = pipeline("raster", &layer_layout, "vs_layer", "fs_layer", wgpu::PrimitiveTopology::TriangleStrip, Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }));
        let blur_pipeline = pipeline("blur", &blur_layout, "vs_full", "fs_blur", wgpu::PrimitiveTopology::TriangleList, None);
        let key_pipeline = pipeline("key", &blur_layout, "vs_full", "fs_key", wgpu::PrimitiveTopology::TriangleList, None);
        let grade_pipeline = pipeline("grade", &blur_layout, "vs_full", "fs_grade", wgpu::PrimitiveTopology::TriangleList, None);
        let tint_pipeline = pipeline("tint", &blur_layout, "vs_full", "fs_tint", wgpu::PrimitiveTopology::TriangleList, None);
        let mask_pipelines = mask::Pipelines::new(|fragment, blend| pipeline("mask", &layer_layout, "vs_full", fragment, wgpu::PrimitiveTopology::TriangleList, blend));
        // Strokes: each a mask of the most any of its segments covers, then filled with its colour.
        let stroke_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("stroke"), entries: &[uniform_entry(wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT)] });
        let fill_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("fill"), entries: &[uniform_entry(wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT), texture_entry(1)] });
        let ends = [wgpu::VertexBufferLayout { array_stride: 24, step_mode: wgpu::VertexStepMode::Instance, attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2] }];
        let most = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Max };
        let segment_pipeline = pipeline_with("segment", &stroke_layout, "vs_segment", "fs_segment", wgpu::PrimitiveTopology::TriangleStrip, Some(wgpu::BlendState { color: most, alpha: most }), &ends);
        let zero_pipeline = pipeline("zero", &stroke_layout, "vs_rect", "fs_zero", wgpu::PrimitiveTopology::TriangleStrip, None);
        let fill_pipeline = pipeline("fill", &fill_layout, "vs_rect", "fs_fill", wgpu::PrimitiveTopology::TriangleStrip, Some(wgpu::BlendState { color: premultiplied, alpha: premultiplied }));
        // An eraser takes away as much of what is drawn as it covers.
        let away = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let erase_pipeline = pipeline("erase", &fill_layout, "vs_rect", "fs_fill", wgpu::PrimitiveTopology::TriangleStrip, Some(wgpu::BlendState { color: away, alpha: away }));
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("layer"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { gpu, layer_pipeline, raster_pipeline, grade_pipeline, tint_pipeline, segment_pipeline, zero_pipeline, fill_pipeline, erase_pipeline, stroke_layout, fill_layout, layer_layout, blur_pipeline, blur_layout, key_pipeline, mask_pipelines, sampler, textures: HashMap::new(), target: None, generation: 0 }
    }

    fn texture(&self, size: [u32; 2], usage: wgpu::TextureUsages, view_formats: &[wgpu::TextureFormat]) -> (wgpu::Texture, wgpu::TextureView) {
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage,
            view_formats,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        (texture, view)
    }

    /// Uploads an image, or draws it, unless the same is already on the GPU for its slot.
    fn upload(&mut self, image: &Image) {
        if self.textures.get(&image.slot).is_some_and(|c| c.pixels == image.pixels && c.size == image.size) {
            return;
        }
        let pixels = match &image.pixels {
            Pixels::Raw(pixels) => pixels,
            Pixels::Drawn(strokes) => {
                let (texture, view) = self.draw_strokes(strokes, image.size);
                self.textures.insert(image.slot, Cached { pixels: image.pixels.clone(), size: image.size, texture, view });
                return;
            }
        };
        let reuse = self.textures.remove(&image.slot).filter(|c| c.size == image.size && matches!(c.pixels, Pixels::Raw(_)));
        let (texture, view) = match reuse {
            Some(c) => (c.texture, c.view),
            None => self.texture(image.size, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, &[]),
        };
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &pixels[..image.size[0] as usize * image.size[1] as usize * 4],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(image.size[0] * 4), rows_per_image: Some(image.size[1]) },
            wgpu::Extent3d { width: image.size[0], height: image.size[1], depth_or_array_layers: 1 },
        );
        self.textures.insert(image.slot, Cached { pixels: image.pixels.clone(), size: image.size, texture, view });
    }

    /// Draws brush strokes into a clear, premultiplied picture `size` big. Each stroke takes two
    /// passes over the box around it: a mask of the most any of its segments covers each pixel
    /// (so the line never doubles up where it crosses itself or its segments meet), then its colour
    /// through that mask over what is drawn.
    fn draw_strokes(&self, strokes: &[Stroke], size: [u32; 2]) -> (wgpu::Texture, wgpu::TextureView) {
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
        let (texture, view) = self.texture(size, usage, &[]);
        let (_, mask) = self.texture(size, usage, &[]);
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("strokes") });
        fn pass<'a>(encoder: &'a mut wgpu::CommandEncoder, out: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'a> {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("strokes"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: out, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            })
        }
        drop(pass(&mut encoder, &view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)));
        drop(pass(&mut encoder, &mask, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)));
        let (w, h) = (size[0] as f32, size[1] as f32);
        // Brush sizes are of a 1080-line frame, points fractions of the frame.
        let scale = h / 1080.0;
        let mut ends: Vec<f32> = Vec::new();
        let mut drawn = Vec::new();
        for stroke in strokes.iter().filter(|s| !s.points.is_empty() && s.color[3] > 0) {
            let points: Vec<[f32; 2]> = stroke.points.iter().map(|p| [p[0] * w, p[1] * h]).collect();
            let radii: Vec<f32> = stroke.widths(&points, scale).into_iter().map(|width| (width * 0.5).max(0.5)).collect();
            let first = ends.len() as u32 / 6;
            if points.len() == 1 {
                ends.extend([points[0][0], points[0][1], points[0][0], points[0][1], radii[0], radii[0]]);
            }
            for (pair, r) in points.windows(2).zip(radii.windows(2)) {
                ends.extend([pair[0][0], pair[0][1], pair[1][0], pair[1][1], r[0], r[1]]);
            }
            let radius = radii.iter().copied().fold(0.5, f32::max);
            let pad = radius + 2.0;
            let (x0, y0) = points.iter().fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p[0]), m.1.min(p[1])));
            let (x1, y1) = points.iter().fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p[0]), m.1.max(p[1])));
            let rect = [(x0 - pad).max(0.0).floor(), (y0 - pad).max(0.0).floor(), (x1 + pad).min(w).ceil(), (y1 + pad).min(h).ceil()];
            if rect[0] >= rect[2] || rect[1] >= rect[3] {
                continue;
            }
            let color = stroke.color.map(|c| c as f32 / 255.0);
            drawn.push((first..ends.len() as u32 / 6, stroke.erase, [w, h, radius, 0.0, rect[0], rect[1], rect[2], rect[3], color[0], color[1], color[2], color[3]]));
        }
        if !drawn.is_empty() {
            let segments = bytes(&ends);
            let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("segments"), size: segments.len() as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            self.gpu.queue.write_buffer(&buffer, 0, &segments);
            for (segments, erase, values) in &drawn {
                let uniform = self.uniform(&bytes(values));
                let stroke_group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.stroke_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }] });
                let fill_group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &self.fill_layout,
                    entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&mask) }],
                });
                {
                    let mut p = pass(&mut encoder, &mask, wgpu::LoadOp::Load);
                    p.set_bind_group(0, &stroke_group, &[]);
                    p.set_pipeline(&self.zero_pipeline);
                    p.draw(0..4, 0..1);
                    p.set_pipeline(&self.segment_pipeline);
                    p.set_vertex_buffer(0, buffer.slice(..));
                    p.draw(0..4, segments.clone());
                }
                let mut p = pass(&mut encoder, &view, wgpu::LoadOp::Load);
                p.set_pipeline(if *erase { &self.erase_pipeline } else { &self.fill_pipeline });
                p.set_bind_group(0, &fill_group, &[]);
                p.draw(0..4, 0..1);
            }
        }
        self.gpu.queue.submit([encoder.finish()]);
        (texture, view)
    }

    fn uniform(&self, data: &[u8]) -> wgpu::Buffer {
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: data.len() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        self.gpu.queue.write_buffer(&buffer, 0, data);
        buffer
    }

    /// One full-screen pass of `pipeline` from `a` and `b` (images, or one image twice) into `out`.
    fn pass(&self, encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::RenderPipeline, params: &[f32], a: &wgpu::TextureView, b: &wgpu::TextureView, out: &wgpu::TextureView) {
        let params = self.uniform(&bytes(params));
        let group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.blur_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(a) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(b) },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: out, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }

    fn scratch(&self, size: [u32; 2]) -> [wgpu::TextureView; 2] {
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT;
        [self.texture(size, usage, &[]).1, self.texture(size, usage, &[]).1]
    }

    /// Box-blurs a picture twice in each direction. It stays premultiplied or not as it was.
    fn blur(&self, encoder: &mut wgpu::CommandEncoder, picture: &Picture, radius: u32) -> Picture {
        let scratch = self.scratch(picture.size);
        let passes = [((1.0, 0.0), 0usize), ((0.0, 1.0), 1), ((1.0, 0.0), 0), ((0.0, 1.0), 1)];
        for (k, ((dx, dy), out)) in passes.into_iter().enumerate() {
            let (source_a, source_b, m) = if k == 0 { (&picture.a, &picture.b, picture.mix) } else { (&scratch[1 - out], &scratch[1 - out], 0.0) };
            self.pass(encoder, &self.blur_pipeline, &[dx, dy, radius as f32, m], source_a, source_b, &scratch[out]);
        }
        Picture { premultiplied: picture.premultiplied, ..picture.made(scratch[1].clone()) }
    }

    fn grade(&self, encoder: &mut wgpu::CommandEncoder, picture: &Picture, grade: &Grade) -> Picture {
        let out = self.scratch(picture.size)[0].clone();
        self.pass(encoder, &self.grade_pipeline, &grade_uniform(grade, picture), &picture.a, &picture.b, &out);
        picture.made(out)
    }

    /// Draws a picture moved by `transforms` into a clear frame the size of `size`, which it
    /// then fills, unmoved.
    fn raster(&self, encoder: &mut wgpu::CommandEncoder, picture: &Picture, transforms: &[Transform], size: [u32; 2], camera: &Camera) -> Picture {
        let out = self.scratch(size)[0].clone();
        self.draw(encoder, &self.raster_pipeline, &[(picture, transforms, 1.0)], size, camera, &out, wgpu::Color::TRANSPARENT);
        Picture { size, aspect: size[0] as f32 / size[1].max(1) as f32, ..picture.made(out) }
    }

    /// What a pass reading two pictures through the sampler is given.
    fn layer_group(&self, uniform: &wgpu::Buffer, a: &wgpu::TextureView, b: &wgpu::TextureView) -> wgpu::BindGroup {
        self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layer_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(a) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(b) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        })
    }

    /// Draws pictures, each moved and faded, into `out` over `clear` in a `size` frame.
    #[allow(clippy::too_many_arguments)]
    fn draw(&self, encoder: &mut wgpu::CommandEncoder, pipeline: &wgpu::RenderPipeline, layers: &[(&Picture, &[Transform], f32)], size: [u32; 2], camera: &Camera, out: &wgpu::TextureView, clear: wgpu::Color) {
        let groups: Vec<wgpu::BindGroup> = layers
            .iter()
            .map(|(picture, transforms, opacity)| {
                let uniform = self.uniform(&layer_uniform(size, camera, picture, transforms, *opacity));
                self.layer_group(&uniform, &picture.a, &picture.b)
            })
            .collect();
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("layers"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: out, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(clear), store: wgpu::StoreOp::Store } })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_pipeline(pipeline);
        for group in &groups {
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..4, 0..1);
        }
    }

    /// Runs a picture through its effects in order, drawing it into a frame of its own where an
    /// effect follows a move. Gives the picture and the moves still to make when it is placed.
    fn apply(&self, encoder: &mut wgpu::CommandEncoder, mut picture: Picture, effects: &[Effect], size: [u32; 2], camera: &Camera) -> (Picture, Vec<Transform>) {
        let mut moves = Vec::new();
        let mut effects = effects.iter().peekable();
        while let Some(effect) = effects.next() {
            if let Effect::Transform(t) = effect {
                moves.push(*t);
                continue;
            }
            if !moves.is_empty() {
                picture = self.raster(encoder, &picture, &moves, size, camera);
                moves.clear();
            }
            picture = match effect {
                Effect::Grade(grade) if grade.graded() => self.grade(encoder, &picture, grade),
                Effect::Blur(blur) => match blur_radius(*blur, picture.size[1]) {
                    0 => picture,
                    radius => self.blur(encoder, &picture, radius),
                },
                Effect::Key(key) => self.key(encoder, &picture, key),
                Effect::Mask(mask) => {
                    // Those right after it make one mask with it.
                    let mut masks = vec![mask];
                    while let Some(Effect::Mask(next)) = effects.next_if(|e| matches!(e, Effect::Mask(_))) {
                        masks.push(next);
                    }
                    self.mask(encoder, &picture, &masks, camera)
                }
                Effect::Tint(tint) => {
                    let out = self.scratch(picture.size)[0].clone();
                    self.pass(encoder, &self.tint_pipeline, &[tint[0], tint[1], tint[2], tint[3], picture.mix, 0.0, 0.0, 0.0], &picture.a, &picture.b, &out);
                    picture.made(out)
                }
                _ => picture,
            };
        }
        (picture, moves)
    }

    /// Keys a layer's (cross-faded) image: pulls the matte, chokes or spreads it and softens it,
    /// each a pass of its own, then takes the screen out of the colours. The result is premultiplied.
    fn key(&self, encoder: &mut wgpu::CommandEncoder, picture: &Picture, key: &Key) -> Picture {
        let scratch = self.scratch(picture.size);
        let scale = picture.size[1] as f32 / 1080.0;
        let (a, b, mix) = (&picture.a, &picture.b, picture.mix);
        let premultiplied = if picture.premultiplied { 1.0 } else { 0.0 };
        let shrink = (key.shrink * scale).round();
        let soften = (key.soften * scale).round();
        let [r, g, bl] = key.color;
        let [left, right, top, bottom] = key.crop;
        let params = |stage: f32, dx: f32, dy: f32, radius: f32| {
            [stage, dx, dy, radius, r, g, bl, key.strength, key.balance, key.clip_black, key.clip_white, key.despill, left, right, top, bottom, if key.matte { 1.0 } else { 0.0 }, mix, premultiplied, 0.0]
        };
        // Each pass reads the last one's output: the matte in alpha, the picture as it was in colour.
        self.pass(encoder, &self.key_pipeline, &params(0.0, 0.0, 0.0, 0.0), a, b, &scratch[0]);
        let at = self.refine(encoder, &scratch, 0, shrink, soften);
        self.pass(encoder, &self.key_pipeline, &params(3.0, 0.0, 0.0, 0.0), &scratch[at], &scratch[at], &scratch[1 - at]);
        picture.made(scratch[1 - at].clone())
    }

    /// Chokes the matte in the alpha of `scratch[at]` by `shrink` pixels (or spreads it, below 0)
    /// and softens it by two boxes `soften` pixels either way, going back and forth between the two.
    /// Says which of them has it in the end.
    fn refine(&self, encoder: &mut wgpu::CommandEncoder, scratch: &[wgpu::TextureView; 2], mut at: usize, shrink: f32, soften: f32) -> usize {
        let mut step = |stage: f32, dx: f32, dy: f32, radius: f32| {
            let mut params = [0.0; 20];
            params[..4].copy_from_slice(&[stage, dx, dy, radius]);
            self.pass(encoder, &self.key_pipeline, &params, &scratch[at], &scratch[at], &scratch[1 - at]);
            at = 1 - at;
        };
        if shrink != 0.0 {
            step(1.0, 1.0, 0.0, shrink);
            step(1.0, 0.0, 1.0, shrink);
        }
        if soften > 0.0 {
            for _ in 0..2 {
                step(2.0, 1.0, 0.0, soften);
                step(2.0, 0.0, 1.0, soften);
            }
        }
        at
    }

    /// Renders the scene into the output texture and returns it.
    pub fn render(&mut self, scene: &Scene) -> &wgpu::Texture {
        self.render_over(scene, false)
    }

    /// Renders the scene over black, or over nothing when `clear`, keeping where it is see-through.
    fn render_over(&mut self, scene: &Scene, clear: bool) -> &wgpu::Texture {
        let size = [scene.size[0].max(1), scene.size[1].max(1)];
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
            let (texture, view) = self.texture(size, usage, &[]);
            self.target = Some(Target { size, texture, view });
            self.generation += 1;
        }
        let layers: Vec<&Layer> = scene.layers.iter().filter(|l| l.shows()).collect();
        let images: Vec<&Image> = layers.iter().flat_map(|l| l.images()).collect();
        images.iter().for_each(|image| self.upload(image));
        let used: Vec<u64> = images.iter().map(|i| i.slot).collect();
        self.textures.retain(|slot, _| used.contains(slot));

        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("compose") });
        let placed: Vec<(Picture, Vec<Transform>, f32)> = layers
            .iter()
            .map(|layer| {
                let (picture, moves) = self.apply(&mut encoder, self.picture(layer), &layer.effects, size, &scene.camera);
                (picture, moves, layer.opacity)
            })
            .collect();
        let target = self.target.as_ref().expect("target was just created");
        let list: Vec<(&Picture, &[Transform], f32)> = placed.iter().map(|(p, m, o)| (p, m.as_slice(), *o)).collect();
        let (pipeline, background) = if clear { (&self.raster_pipeline, wgpu::Color::TRANSPARENT) } else { (&self.layer_pipeline, wgpu::Color::BLACK) };
        self.draw(&mut encoder, pipeline, &list, size, &scene.camera, &target.view, background);
        self.gpu.queue.submit([encoder.finish()]);
        &target.texture
    }

    /// A layer's picture as uploaded, before its effects.
    fn picture(&self, layer: &Layer) -> Picture {
        let a = self.textures[&layer.image.slot].view.clone();
        let (b, mix) = match &layer.blend {
            Some((image, mix)) => (self.textures[&image.slot].view.clone(), mix.clamp(0.0, 1.0)),
            None => (a.clone(), 0.0),
        };
        // A drawn frame comes premultiplied, as the GPU drew it.
        let premultiplied = matches!(layer.image.pixels, Pixels::Drawn(_));
        Picture { a, b, mix, size: layer.image.size, aspect: layer.aspect, premultiplied }
    }

    /// Runs a picture through built-in effects on its own, as a stage between plugins: the result
    /// is a picture of the same size (unpremultiplied RGBA8), moves drawn into it.
    pub fn process(&mut self, image: &Image, effects: &[Effect]) -> Result<Vec<u8>, String> {
        if !image.valid() {
            return Err("no picture".into());
        }
        let size = image.size;
        let layer = Layer { image: image.clone(), blend: None, aspect: size[0] as f32 / size[1] as f32, effects: effects.to_vec(), opacity: 1.0 };
        let images = layer.images();
        images.iter().for_each(|image| self.upload(image));
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("effects") });
        let camera = Camera::default();
        let (picture, moves) = self.apply(&mut encoder, self.picture(&layer), effects, size, &camera);
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
        let (texture, view) = self.texture(size, usage, &[]);
        self.draw(&mut encoder, &self.raster_pipeline, &[(&picture, &moves, 1.0)], size, &camera, &view, wgpu::Color::TRANSPARENT);
        self.gpu.queue.submit([encoder.finish()]);
        images.iter().for_each(|image| {
            self.textures.remove(&image.slot);
        });
        let mut pixels = self.read_texture(&texture)?;
        unpremultiply(&mut pixels);
        Ok(pixels)
    }

    /// Renders the scene and reads it back as tightly packed RGBA8 rows.
    pub fn read(&mut self, scene: &Scene) -> Result<Vec<u8>, String> {
        let texture = self.render(scene).clone();
        self.read_texture(&texture)
    }

    /// Renders the scene over nothing and reads it back unpremultiplied, see-through where no
    /// layer covers it.
    pub fn read_clear(&mut self, scene: &Scene) -> Result<Vec<u8>, String> {
        let texture = self.render_over(scene, true).clone();
        let mut pixels = self.read_texture(&texture)?;
        unpremultiply(&mut pixels);
        Ok(pixels)
    }

    fn read_texture(&self, texture: &wgpu::Texture) -> Result<Vec<u8>, String> {
        let [w, h] = [texture.width(), texture.height()];
        let row = w * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("readback"), size: (padded * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.gpu.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        let mapped = slice.get_mapped_range();
        let mut out = Vec::with_capacity((row * h) as usize);
        for y in 0..h as usize {
            out.extend_from_slice(&mapped[y * padded as usize..y * padded as usize + row as usize]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(out)
    }

    /// The output for egui, which takes its textures as they are: gamma-encoded RGBA8, as the
    /// compositor draws.
    pub fn output_view(&self) -> Option<wgpu::TextureView> {
        Some(self.target.as_ref()?.view.clone())
    }
}

#[cfg(test)]
mod tests;
