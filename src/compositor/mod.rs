//! GPU video compositor shared by the preview and the export, so both always show the same picture.
//!
//! The scene is plain data: layers with a full 3D transform, a grade and an opacity, seen through a
//! perspective camera. wgpu picks the platform API (Metal, Vulkan, DX12, GL) at runtime, so nothing
//! here is platform specific. The preview renders on egui's device into a texture egui draws; the
//! export renders on its own headless device and reads the frames back for the encoder.

pub mod look;
pub mod screen;

use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui_wgpu::wgpu;

pub use look::{Look, look};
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

/// The Color and Blur devices. Blur is a radius in pixels of a 1080-line image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue: f32,
    pub blur: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Self { brightness: 0.0, contrast: 0.0, saturation: 1.0, hue: 0.0, blur: 0.0 }
    }
}

impl Grade {
    pub fn graded(&self) -> bool {
        self.brightness.abs() > 1e-3 || self.contrast.abs() > 1e-3 || (self.saturation - 1.0).abs() > 1e-3 || self.hue.abs() > 0.05
    }

    fn blur_radius(&self, height: u32) -> u32 {
        if self.blur <= 0.05 { 0 } else { (self.blur * height as f32 / 1080.0).round() as u32 }
    }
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

/// RGBA8 pixels, unpremultiplied. `slot` names the layer the image belongs to, so its GPU texture is
/// reused while the same pixels keep arriving.
#[derive(Clone)]
pub struct Image {
    pub slot: u64,
    pub pixels: Arc<Vec<u8>>,
    pub size: [u32; 2],
}

impl Image {
    fn valid(&self) -> bool {
        self.size[0] > 0 && self.size[1] > 0 && self.pixels.len() >= self.size[0] as usize * self.size[1] as usize * 4
    }
}

#[derive(Clone)]
pub struct Layer {
    pub image: Image,
    /// A second frame to cross-fade toward, with the mix (Blend and Flow picture modes).
    pub blend: Option<(Image, f32)>,
    /// Width over height of the picture; the layer is fitted inside the canvas with this aspect.
    pub aspect: f32,
    pub transform: Transform,
    pub grade: Grade,
    pub key: Option<Key>,
    pub opacity: f32,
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

/// Maps the unit quad (-1..1) of a layer to clip space. With the camera at rest and a layer at z = 0
/// without tilt, this is the flat fit-scale-offset-roll placement the 2D compositor always used.
fn layer_matrix(size: [u32; 2], camera: &Camera, aspect: f32, t: &Transform) -> Mat4 {
    let (w, h) = (size[0] as f32, size[1] as f32);
    let (half_w, half_h) = if aspect >= w / h { (w / 2.0, w / 2.0 / aspect) } else { (h / 2.0 * aspect, h / 2.0) };
    let unit = [w / 2.0, h / 2.0, w / 2.0];
    let model = [
        translate(t.position[0] * unit[0], t.position[1] * unit[1], t.position[2] * unit[2]),
        rotate_x(t.rotation[0]),
        rotate_y(t.rotation[1]),
        rotate_z(-t.rotation[2]),
        scale(half_w * t.scale, half_h * t.scale),
    ]
    .iter()
    .fold(translate(0.0, 0.0, 0.0), |m, x| mul(&m, x));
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
pub fn corners(size: [u32; 2], camera: &Camera, aspect: f32, transform: &Transform) -> Option<[[f32; 2]; 4]> {
    let m = layer_matrix(size, camera, aspect, transform);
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

/// `premultiplied`: the layer's image is a keyed one, its colours multiplied by its alpha.
fn layer_uniform(scene: &Scene, layer: &Layer, premultiplied: bool) -> Vec<u8> {
    let m = layer_matrix(scene.size, &scene.camera, layer.aspect, &layer.transform);
    let g = &layer.grade;
    let (s, c) = g.hue.to_radians().sin_cos();
    let hue = [
        [0.213 + 0.787 * c - 0.213 * s, 0.715 - 0.715 * c - 0.715 * s, 0.072 - 0.072 * c + 0.928 * s, 0.0],
        [0.213 - 0.213 * c + 0.143 * s, 0.715 + 0.285 * c + 0.140 * s, 0.072 - 0.072 * c - 0.283 * s, 0.0],
        [0.213 - 0.213 * c - 0.787 * s, 0.715 - 0.715 * c + 0.715 * s, 0.072 + 0.928 * c + 0.072 * s, 0.0],
    ];
    let mix = layer.blend.as_ref().map_or(0.0, |b| b.1.clamp(0.0, 1.0));
    let mut values: Vec<f32> = m.iter().flatten().copied().collect();
    values.extend(hue.iter().flatten());
    values.extend([g.saturation.max(0.0), 1.0 + g.contrast.clamp(-1.0, 1.0), g.brightness.clamp(-1.0, 1.0), layer.opacity.clamp(0.0, 1.0)]);
    values.extend([mix, if g.hue.abs() > 0.05 { 1.0 } else { 0.0 }, if g.graded() { 1.0 } else { 0.0 }, if premultiplied { 1.0 } else { 0.0 }]);
    bytes(&values)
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
    pixels: Arc<Vec<u8>>,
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
    layer_layout: wgpu::BindGroupLayout,
    blur_pipeline: wgpu::RenderPipeline,
    blur_layout: wgpu::BindGroupLayout,
    key_pipeline: wgpu::RenderPipeline,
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
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("compositor"), source: wgpu::ShaderSource::Wgsl(include_str!("compositor.wgsl").into()) });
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
        let pipeline = |label: &str, layout: &wgpu::BindGroupLayout, vs: &str, fs: &str, topology: wgpu::PrimitiveTopology, blend: Option<wgpu::BlendState>| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(label), bind_group_layouts: &[layout], push_constant_ranges: &[] });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &shader, entry_point: Some(vs), compilation_options: Default::default(), buffers: &[] },
                primitive: wgpu::PrimitiveState { topology, ..Default::default() },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState { module: &shader, entry_point: Some(fs), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: FORMAT, blend, write_mask: wgpu::ColorWrites::ALL })] }),
                multiview: None,
                cache: None,
            })
        };
        // Layers come premultiplied and blend over the canvas by their alpha, leaving it opaque.
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add },
            alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
        };
        let layer_pipeline = pipeline("layer", &layer_layout, "vs_layer", "fs_layer", wgpu::PrimitiveTopology::TriangleStrip, Some(over));
        let blur_pipeline = pipeline("blur", &blur_layout, "vs_full", "fs_blur", wgpu::PrimitiveTopology::TriangleList, None);
        let key_pipeline = pipeline("key", &blur_layout, "vs_full", "fs_key", wgpu::PrimitiveTopology::TriangleList, None);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("layer"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self { gpu, layer_pipeline, layer_layout, blur_pipeline, blur_layout, key_pipeline, sampler, textures: HashMap::new(), target: None, generation: 0 }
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

    /// Uploads an image unless the same pixels are already on the GPU for its slot.
    fn upload(&mut self, image: &Image) {
        if self.textures.get(&image.slot).is_some_and(|c| Arc::ptr_eq(&c.pixels, &image.pixels)) {
            return;
        }
        let reuse = self.textures.remove(&image.slot).filter(|c| c.size == image.size);
        let (texture, view) = match reuse {
            Some(c) => (c.texture, c.view),
            None => self.texture(image.size, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, &[]),
        };
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            &image.pixels[..image.size[0] as usize * image.size[1] as usize * 4],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(image.size[0] * 4), rows_per_image: Some(image.size[1]) },
            wgpu::Extent3d { width: image.size[0], height: image.size[1], depth_or_array_layers: 1 },
        );
        self.textures.insert(image.slot, Cached { pixels: image.pixels.clone(), size: image.size, texture, view });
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

    /// Box-blurs a layer's (cross-faded) image twice in each direction, returning the result.
    fn blur(&self, encoder: &mut wgpu::CommandEncoder, a: &wgpu::TextureView, b: &wgpu::TextureView, mix: f32, size: [u32; 2], radius: u32) -> wgpu::TextureView {
        let scratch = self.scratch(size);
        let passes = [((1.0, 0.0), 0usize), ((0.0, 1.0), 1), ((1.0, 0.0), 0), ((0.0, 1.0), 1)];
        for (k, ((dx, dy), out)) in passes.into_iter().enumerate() {
            let (source_a, source_b, m) = if k == 0 { (a, b, mix) } else { (&scratch[1 - out], &scratch[1 - out], 0.0) };
            self.pass(encoder, &self.blur_pipeline, &[dx, dy, radius as f32, m], source_a, source_b, &scratch[out]);
        }
        scratch[1].clone()
    }

    /// Keys a layer's (cross-faded) image: pulls the matte, chokes or spreads it and softens it,
    /// each a pass of its own, then takes the screen out of the colours. The result is premultiplied.
    fn key(&self, encoder: &mut wgpu::CommandEncoder, a: &wgpu::TextureView, b: &wgpu::TextureView, mix: f32, size: [u32; 2], key: &Key) -> wgpu::TextureView {
        let scratch = self.scratch(size);
        let scale = size[1] as f32 / 1080.0;
        let shrink = (key.shrink * scale).round();
        let soften = (key.soften * scale).round();
        let [r, g, bl] = key.color;
        let [left, right, top, bottom] = key.crop;
        let params = |stage: f32, dx: f32, dy: f32, radius: f32| {
            [stage, dx, dy, radius, r, g, bl, key.strength, key.balance, key.clip_black, key.clip_white, key.despill, left, right, top, bottom, if key.matte { 1.0 } else { 0.0 }, mix, 0.0, 0.0]
        };
        // Each pass reads the last one's output: the matte in alpha, the picture as it was in colour.
        let mut at = 0usize;
        self.pass(encoder, &self.key_pipeline, &params(0.0, 0.0, 0.0, 0.0), a, b, &scratch[at]);
        let mut step = |stage: f32, dx: f32, dy: f32, radius: f32, at: &mut usize| {
            self.pass(encoder, &self.key_pipeline, &params(stage, dx, dy, radius), &scratch[*at], &scratch[*at], &scratch[1 - *at]);
            *at = 1 - *at;
        };
        if shrink != 0.0 {
            step(1.0, 1.0, 0.0, shrink, &mut at);
            step(1.0, 0.0, 1.0, shrink, &mut at);
        }
        if soften > 0.0 {
            for _ in 0..2 {
                step(2.0, 1.0, 0.0, soften, &mut at);
                step(2.0, 0.0, 1.0, soften, &mut at);
            }
        }
        step(3.0, 0.0, 0.0, 0.0, &mut at);
        scratch[at].clone()
    }

    /// Renders the scene into the output texture and returns it.
    pub fn render(&mut self, scene: &Scene) -> &wgpu::Texture {
        let size = [scene.size[0].max(1), scene.size[1].max(1)];
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC;
            let (texture, view) = self.texture(size, usage, &[wgpu::TextureFormat::Rgba8UnormSrgb]);
            self.target = Some(Target { size, texture, view });
            self.generation += 1;
        }
        let layers: Vec<&Layer> = scene.layers.iter().filter(|l| l.opacity > 0.001 && l.image.valid() && l.blend.as_ref().is_none_or(|b| b.0.valid() && b.0.size == l.image.size)).collect();
        for layer in &layers {
            self.upload(&layer.image);
            if let Some((b, _)) = &layer.blend {
                self.upload(b);
            }
        }
        let used: Vec<u64> = layers.iter().flat_map(|l| [Some(l.image.slot), l.blend.as_ref().map(|b| b.0.slot)]).flatten().collect();
        self.textures.retain(|slot, _| used.contains(slot));

        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("compose") });
        let mut groups = Vec::new();
        for layer in &layers {
            let a = &self.textures[&layer.image.slot].view;
            let (b, mix) = match &layer.blend {
                Some((image, mix)) => (&self.textures[&image.slot].view, *mix),
                None => (a, 0.0),
            };
            let keyed = layer.key.as_ref().map(|key| self.key(&mut encoder, a, b, mix, layer.image.size, key));
            let (a, b, mix) = match &keyed {
                Some(view) => (view, view, 0.0),
                None => (a, b, mix),
            };
            let radius = layer.grade.blur_radius(layer.image.size[1]);
            let blurred = (radius > 0).then(|| self.blur(&mut encoder, a, b, mix, layer.image.size, radius));
            let (a, b) = match &blurred {
                Some(view) => (view, view),
                None => (a, b),
            };
            let mut flat = (*layer).clone();
            if keyed.is_some() || blurred.is_some() {
                flat.blend = None;
            }
            let uniform = self.uniform(&layer_uniform(scene, &flat, keyed.is_some()));
            groups.push(self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.layer_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(a) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(b) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                ],
            }));
        }
        let target = self.target.as_ref().expect("target was just created");
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("layers"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &target.view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.layer_pipeline);
            for group in &groups {
                pass.set_bind_group(0, group, &[]);
                pass.draw(0..4, 0..1);
            }
        }
        self.gpu.queue.submit([encoder.finish()]);
        &target.texture
    }

    /// Renders the scene and reads it back as tightly packed RGBA8 rows.
    pub fn read(&mut self, scene: &Scene) -> Result<Vec<u8>, String> {
        let texture = self.render(scene).clone();
        let [w, h] = [texture.width(), texture.height()];
        let row = w * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("readback"), size: (padded * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        let mut encoder = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("readback") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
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

    /// The output as an sRGB view, which is how egui expects colour textures.
    pub fn output_view(&self) -> Option<wgpu::TextureView> {
        let target = self.target.as_ref()?;
        Some(target.texture.create_view(&wgpu::TextureViewDescriptor { format: Some(wgpu::TextureFormat::Rgba8UnormSrgb), ..Default::default() }))
    }
}

#[cfg(test)]
mod tests;
