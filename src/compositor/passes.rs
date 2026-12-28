//! What picture effects of several passes share. A pass is a fragment shader drawn over the whole
//! of a texture, reading some numbers and the textures drawn before it.
//!
//! An effect has a WGSL file with its fragment functions. `Passes::shader` compiles it, with
//! `passes.wgsl` in front of it (light and picture values, smooth reading, grain), and
//! `Passes::fragment` makes each function a `Fragment`, once, as the compositor starts. Then, for
//! every frame, `Passes::run` draws one after another, each giving the `Frame` it drew for the next
//! to read. In the shader the numbers are at binding 0 of group 0 (a struct of `vec4`s) and the
//! frames from binding 1 up, in the order they are given.
//!
//! Frames come out of a pool: one that nobody holds any longer is drawn into again, by a later pass
//! or in the next frame of the video. So nothing has to be given back, and playing a video through
//! an effect allocates no textures.
//!
//! An effect that draws its picture smaller somewhere reads it from a frame of `run_shrinking`, by
//! `textureSampleGrad` and one of the samplers `shrunk_*`: from as small a copy of it as it is
//! drawn there, so nothing fine flickers as it moves.

use std::cell::RefCell;
use std::sync::Arc;

use eframe::egui_wgpu::wgpu;

use super::{Gpu, bytes};

/// A texture passes read and draw, shared by whoever still needs what is in it.
pub type Frame = Arc<Texture>;

pub struct Texture {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub size: [u32; 2],
}

/// How finely a frame keeps its values: as pictures are (8 bits, 0 to 1), or as light, which goes
/// past 1 and is blurred wide without steps (half floats).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    Picture,
    Light,
}

impl Depth {
    fn format(self) -> wgpu::TextureFormat {
        match self {
            Depth::Picture => super::FORMAT,
            Depth::Light => wgpu::TextureFormat::Rgba16Float,
        }
    }
}

/// A fragment shader as a pass: how many frames it reads, and how finely it draws.
pub struct Fragment {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    frames: usize,
    depth: Depth,
}

/// Many small shapes as a pass, each a quad its shader places by numbers of its own, their light added
/// up where they lie over each other.
pub struct Scatter {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

/// How many frames of video a texture no pass draws into is kept for: long enough for tracks taking
/// turns, short enough that an effect whose frames change size as it plays doesn't fill the memory.
const KEPT: u32 = 16;

struct Pooled {
    frame: Frame,
    depth: Depth,
    levels: u32,
    unused: u32,
}

/// How many times a frame that is read smaller is halved at most: to a 64th.
const HALVINGS: u32 = 6;

/// The passes' numbers, one after another in a buffer written over from frame to frame.
struct Numbers {
    buffer: wgpu::Buffer,
    used: u64,
}

/// One pass's numbers in that buffer.
pub struct Uniform {
    buffer: wgpu::Buffer,
    offset: u64,
    size: u64,
}

impl Uniform {
    pub fn binding(&self) -> wgpu::BindingResource<'_> {
        wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.buffer, offset: self.offset, size: std::num::NonZeroU64::new(self.size) })
    }
}

/// Runs passes and keeps what they need from frame to frame.
pub struct Passes {
    gpu: Gpu,
    whole: wgpu::ShaderModule,
    sampler_layout: wgpu::BindGroupLayout,
    sampler: wgpu::BindGroup,
    pool: RefCell<Vec<Pooled>>,
    numbers: RefCell<Numbers>,
    /// The frames of values of what isn't submitted yet: they are written before any pass is drawn.
    values: RefCell<Vec<Frame>>,
    spread: Option<Spread>,
    shrink: Option<Fragment>,
}

/// The passes of `Passes::spread`.
struct Spread {
    halve: Fragment,
    gather: Fragment,
}

fn numbers_buffer(gpu: &Gpu, size: u64) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("numbers"), size, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
}

/// Reads between texels and between a frame's smaller copies, as finely as it is drawn each way: up
/// to eight times as far one way as the other.
fn shrunk_sampler(device: &wgpu::Device, past: wgpu::AddressMode) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("shrunk"),
        address_mode_u: past,
        address_mode_v: past,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::FilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    })
}

impl Passes {
    pub fn new(gpu: Gpu) -> Self {
        let device = &gpu.device;
        let whole = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("passes"), source: wgpu::ShaderSource::Wgsl(include_str!("passes.wgsl").into()) });
        // As passes.wgsl names them: past the edges as they are, and then those that read smaller,
        // with past the edges the same, the picture again, and the picture mirrored.
        let shrunk = [wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat, wgpu::AddressMode::MirrorRepeat].map(|past| shrunk_sampler(device, past));
        let samplers: Vec<wgpu::Sampler> = std::iter::once(super::linear_clamp(device)).chain(shrunk).collect();
        let entry = |binding| wgpu::BindGroupLayoutEntry { binding, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };
        let sampler_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("passes' samplers"), entries: &(0..samplers.len() as u32).map(entry).collect::<Vec<_>>() });
        let entries: Vec<wgpu::BindGroupEntry> = samplers.iter().zip(0..).map(|(sampler, binding)| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::Sampler(sampler) }).collect();
        let sampler = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("passes' samplers"), layout: &sampler_layout, entries: &entries });
        let numbers = RefCell::new(Numbers { buffer: numbers_buffer(&gpu, 16 * 1024), used: 0 });
        let mut passes = Self { whole, sampler_layout, sampler, pool: RefCell::new(Vec::new()), numbers, values: RefCell::default(), spread: None, shrink: None, gpu };
        let shader = passes.shader("spread", include_str!("spread.wgsl"));
        passes.spread = Some(Spread { halve: passes.fragment(&shader, "fs_halve", 1, Depth::Light), gather: passes.fragment(&shader, "fs_gather", 2, Depth::Light) });
        passes.shrink = Some(passes.fragment(&shader, "fs_shrink", 1, Depth::Picture));
        passes
    }

    /// Compiles an effect's WGSL, with what `passes.wgsl` has in front of it.
    pub fn shader(&self, label: &str, source: &str) -> wgpu::ShaderModule {
        let source = format!("{}\n{source}", include_str!("passes.wgsl"));
        self.gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) })
    }

    /// The fragment function `name` of `shader` as a pass that reads `frames` frames.
    pub fn fragment(&self, shader: &wgpu::ShaderModule, name: &str, frames: usize, depth: Depth) -> Fragment {
        let device = &self.gpu.device;
        let entries: Vec<wgpu::BindGroupLayoutEntry> = std::iter::once(super::uniform_entry(wgpu::ShaderStages::FRAGMENT)).chain((1..=frames as u32).map(super::texture_entry)).collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(name), entries: &entries });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(name), bind_group_layouts: &[&layout, &self.sampler_layout], push_constant_ranges: &[] });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(name),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: &self.whole, entry_point: Some("vs_full"), compilation_options: Default::default(), buffers: &[] },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState { module: shader, entry_point: Some(name), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: depth.format(), blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            multiview: None,
            cache: None,
        });
        Fragment { pipeline, layout, frames, depth }
    }

    /// The vertex function `vertex` of `shader`, which places the corners of a quad by the `attributes`
    /// of each shape, and the fragment function `fragment` that draws it, as a pass.
    pub fn scattering(&self, shader: &wgpu::ShaderModule, [vertex, fragment]: [&str; 2], attributes: &[wgpu::VertexAttribute]) -> Scatter {
        let device = &self.gpu.device;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(vertex), entries: &[super::uniform_entry(wgpu::ShaderStages::VERTEX)] });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(vertex), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let shape = wgpu::VertexBufferLayout { array_stride: attributes.iter().map(|a| a.format.size()).sum(), step_mode: wgpu::VertexStepMode::Instance, attributes };
        let sum = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(vertex),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState { module: shader, entry_point: Some(vertex), compilation_options: Default::default(), buffers: &[shape] },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleStrip, ..Default::default() },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState { module: shader, entry_point: Some(fragment), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: Depth::Light.format(), blend: Some(wgpu::BlendState { color: sum, alpha: sum }), write_mask: wgpu::ColorWrites::ALL })] }),
            multiview: None,
            cache: None,
        });
        Scatter { pipeline, layout }
    }

    /// Draws `count` shapes by the numbers `shapes` has for them, one after another, into a clear frame
    /// of light `size` big, with `numbers` for the uniform.
    pub fn scatter(&self, encoder: &mut wgpu::CommandEncoder, scatter: &Scatter, numbers: &[f32], shapes: &[f32], count: usize, size: [u32; 2]) -> Frame {
        let out = self.frame(size, Depth::Light);
        let mut pass = super::draw_into(encoder, None, &out.view, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
        if count > 0 {
            let data = bytes(shapes);
            let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("shapes"), size: data.len() as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            self.gpu.queue.write_buffer(&buffer, 0, &data);
            let numbers = self.numbers(numbers);
            let group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &scatter.layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: numbers.binding() }] });
            pass.set_pipeline(&scatter.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.set_vertex_buffer(0, buffer.slice(..));
            pass.draw(0..4, 0..count as u32);
        }
        drop(pass);
        out
    }

    /// A frame to draw into, holding whatever it last did.
    pub fn frame(&self, size: [u32; 2], depth: Depth) -> Frame {
        self.pooled_frame(size, depth, 1)
    }

    /// A frame to draw into that has room for `levels`, each half the size of the one before.
    fn pooled_frame(&self, size: [u32; 2], depth: Depth, levels: u32) -> Frame {
        let mut pool = self.pool.borrow_mut();
        if let Some(free) = pool.iter_mut().find(|p| p.depth == depth && p.levels == levels && p.frame.size == size && Arc::strong_count(&p.frame) == 1) {
            free.unused = 0;
            return free.frame.clone();
        }
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
        let frame = Arc::new(super::texture_with(&self.gpu.device, size, levels, depth.format(), usage));
        pool.push(Pooled { frame: frame.clone(), depth, levels, unused: 0 });
        frame
    }

    /// Puts numbers where a shader can read them, until the frame is submitted.
    pub fn numbers(&self, values: &[f32]) -> Uniform {
        let mut data = bytes(values);
        // As WGSL has a struct of vec4s, and never nothing.
        data.resize(data.len().next_multiple_of(16).max(16), 0);
        let size = data.len() as u64;
        let mut numbers = self.numbers.borrow_mut();
        if numbers.used + size > numbers.buffer.size() {
            // What is bound already keeps the old one.
            *numbers = Numbers { buffer: numbers_buffer(&self.gpu, (numbers.buffer.size() * 2).max(size)), used: 0 };
        }
        let offset = numbers.used;
        self.gpu.queue.write_buffer(&numbers.buffer, offset, &data);
        numbers.used = (offset + size).next_multiple_of(self.gpu.device.limits().min_uniform_buffer_offset_alignment as u64);
        Uniform { buffer: numbers.buffer.clone(), offset, size }
    }

    /// Puts more numbers than a uniform has room for where a pass can read them, each from -1 to 1:
    /// `values` as rows of `row`, each a row of a frame, for `value_at` in passes.wgsl.
    pub fn values(&self, values: &[f32], row: usize) -> Frame {
        let rows = values.len().div_ceil(row);
        let size = [row, rows].map(|n| n.max(1) as u32);
        // In steps, so that a few more or fewer rows find the same frame.
        let frame = self.pooled_frame([size[0], size[1].next_power_of_two()], Depth::Picture, 1);
        let texel = |v: &f32| {
            let [high, low] = (((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0).round() as u16).to_be_bytes();
            [high, low, 0, 0]
        };
        let texels: Vec<u8> = values.iter().flat_map(texel).collect();
        if !texels.is_empty() {
            let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
            self.gpu.queue.write_texture(frame.texture.as_image_copy(), &texels, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 4), rows_per_image: None }, extent);
        }
        self.values.borrow_mut().push(frame.clone());
        frame
    }

    /// Draws `fragment` over a frame `size` big, with `numbers` for its uniform and `frames` for its
    /// textures, and gives that frame.
    pub fn run(&self, encoder: &mut wgpu::CommandEncoder, fragment: &Fragment, numbers: &[f32], frames: &[&Frame], size: [u32; 2]) -> Frame {
        let out = self.frame(size, fragment.depth);
        self.draw(encoder, fragment, numbers, &frames.iter().map(|f| &f.view).collect::<Vec<_>>(), &out.view);
        out
    }

    /// As `run`, for a picture that is then drawn smaller somewhere: the frame has ever smaller
    /// copies of itself with it, for the samplers `shrunk_*` to read.
    pub fn run_shrinking(&self, encoder: &mut wgpu::CommandEncoder, fragment: &Fragment, numbers: &[f32], frames: &[&Frame], size: [u32; 2]) -> Frame {
        let shrink = self.shrink.as_ref().expect("made with the passes");
        debug_assert_eq!(fragment.depth, shrink.depth, "only pictures are made smaller");
        let levels = (32 - size[0].max(size[1]).leading_zeros()).clamp(1, HALVINGS + 1);
        let out = self.pooled_frame(size, fragment.depth, levels);
        let level = |base_mip_level| out.texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level, mip_level_count: Some(1), ..Default::default() });
        let mut last = level(0);
        self.draw(encoder, fragment, numbers, &frames.iter().map(|f| &f.view).collect::<Vec<_>>(), &last);
        for smaller in 1..levels {
            let next = level(smaller);
            self.draw(encoder, shrink, &[], &[&last], &next);
            last = next;
        }
        out
    }

    /// Draws `fragment` over the whole of `out`.
    fn draw(&self, encoder: &mut wgpu::CommandEncoder, fragment: &Fragment, numbers: &[f32], frames: &[&wgpu::TextureView], out: &wgpu::TextureView) {
        debug_assert_eq!(frames.len(), fragment.frames, "a pass reads as many frames as it was made for");
        let numbers = self.numbers(numbers);
        let entries: Vec<wgpu::BindGroupEntry> = std::iter::once(wgpu::BindGroupEntry { binding: 0, resource: numbers.binding() })
            .chain(frames.iter().zip(1..).map(|(frame, binding)| wgpu::BindGroupEntry { binding, resource: wgpu::BindingResource::TextureView(frame) }))
            .collect();
        let group = self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &fragment.layout, entries: &entries });
        let mut pass = super::draw_into(encoder, None, out, wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT));
        pass.set_pipeline(&fragment.pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.set_bind_group(1, &self.sampler, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Spreads `frame` out as far as `reach` of its texels: a wide, smooth blur, as cheap at any
    /// width. It is a pyramid, each level half the size of the one before, added up again from the
    /// smallest: what is spread keeps a bright middle and falls off more and more slowly, as light
    /// does in a lens. Nine tenths of a point's light fall within the reach. Around the frame there is
    /// nothing, so near its edges some of what is in it is lost; to have an even frame stay even,
    /// keep a 1 in a channel the whole frame has, and divide by it after.
    pub fn spread(&self, encoder: &mut wgpu::CommandEncoder, frame: &Frame, reach: f32) -> Frame {
        let spread = self.spread.as_ref().expect("made with the passes");
        let amounts = octaves(reach);
        let mut levels = vec![frame.clone()];
        for _ in 1..amounts.len() {
            let last = levels.last().expect("starts with one");
            let size = last.size.map(|s| s.div_ceil(2));
            levels.push(self.run(encoder, &spread.halve, &[], &[last], size));
        }
        let mut gathered = levels.pop().expect("starts with one");
        let mut amount = amounts[amounts.len() - 1];
        while let Some(level) = levels.pop() {
            gathered = self.run(encoder, &spread.gather, &[amounts[levels.len()], amount], &[&level, &gathered], level.size);
            amount = 1.0;
        }
        gathered
    }

    /// Hands a frame's passes to the GPU. What they used is free for the next one.
    pub fn submit(&self, encoder: wgpu::CommandEncoder) {
        self.gpu.queue.submit([encoder.finish()]);
        self.numbers.borrow_mut().used = 0;
        self.values.borrow_mut().clear();
        self.pool.borrow_mut().retain_mut(|p| {
            p.unused += 1;
            p.unused <= KEPT
        });
    }

    /// How many textures the pool has.
    #[cfg(test)]
    pub fn pooled(&self) -> usize {
        self.pool.borrow().len()
    }
}

/// How much each level of a pyramid spreading `reach` texels has of the whole, from the frame itself
/// down. They sum to 1.
fn octaves(reach: f32) -> Vec<f32> {
    /// How much more each level has than the one before it, half as wide.
    const WIDER: f32 = 1.4;
    /// The reach, in texels, with the frame itself the widest level that is whole.
    const FIRST: f32 = 2.19;
    // A level comes in over two octaves of the reach, so the blur widens evenly as it is turned up.
    let part = |k: i32| {
        let x = (((reach.max(1e-3) / FIRST).log2() - k as f32) / 2.0 + 1.0).clamp(0.0, 1.0);
        WIDER.powi(k) * x * x * (3.0 - 2.0 * x)
    };
    // What levels finer than the frame would have is its own: the same picture spreads the same
    // however many texels it has.
    let mut amounts = vec![(-24..=0).map(part).sum::<f32>()];
    amounts.extend((1..16).map(part).take_while(|a| *a > 0.0));
    let sum: f32 = amounts.iter().sum();
    amounts.iter().map(|a| a / sum).collect()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    fn passes() -> Option<Passes> {
        Gpu::headless().map(Passes::new).map_err(|e| eprintln!("skipping: {e}")).ok()
    }

    /// A frame of light, its texels as `at` says.
    fn light(passes: &Passes, size: [u32; 2], at: impl Fn(u32, u32) -> [f32; 4]) -> Frame {
        let texels: Vec<u8> = (0..size[0] * size[1]).flat_map(|i| at(i % size[0], i / size[0]).map(half)).flat_map(u16::to_ne_bytes).collect();
        let frame = super::super::texture(&passes.gpu.device, size, Depth::Light.format(), wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC);
        let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
        passes.gpu.queue.write_texture(frame.texture.as_image_copy(), &texels, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0] * 8), rows_per_image: None }, extent);
        Arc::new(frame)
    }

    /// A number as a half float, those too small for one as 0.
    fn half(v: f32) -> u16 {
        let bits = v.to_bits();
        let exponent = ((bits >> 23) & 255) as i32 - 127 + 15;
        if exponent <= 0 { 0 } else { ((bits >> 16) & 0x8000) as u16 | (exponent as u16) << 10 | ((bits >> 13) & 1023) as u16 }
    }

    fn unhalf(v: u16) -> f32 {
        let (exponent, rest) = ((v >> 10) & 31, (v & 1023) as f32 / 1024.0);
        let size = if exponent == 0 { rest * 2f32.powi(-14) } else { (1.0 + rest) * 2f32.powi(exponent as i32 - 15) };
        if v >> 15 == 1 { -size } else { size }
    }

    /// The first channel of a frame of light.
    fn read(passes: &Passes, frame: &Frame) -> Vec<f32> {
        texels(passes, frame).iter().map(|t| t[0]).collect()
    }

    /// The texels of a frame of light.
    pub fn texels(passes: &Passes, frame: &Frame) -> Vec<[f32; 4]> {
        let channel = |t: &[u8]| unhalf(u16::from_ne_bytes([t[0], t[1]]));
        super::super::read_back(&passes.gpu, &frame.texture).unwrap().chunks(8).map(|t| std::array::from_fn(|c| channel(&t[c * 2..]))).collect()
    }

    fn spread(passes: &Passes, frame: &Frame, reach: f32) -> Vec<f32> {
        let mut encoder = passes.gpu.device.create_command_encoder(&Default::default());
        let out = passes.spread(&mut encoder, frame, reach);
        passes.submit(encoder);
        read(passes, &out)
    }

    /// A frame `n` texels each way with one lit in it, spread: how much of its light comes to each.
    fn point(passes: &Passes, n: u32, at: u32, reach: f32) -> Vec<f32> {
        let frame = light(passes, [n, n], |x, y| if (x, y) == (at, at) { [1e4; 4] } else { [0.0; 4] });
        spread(passes, &frame, reach).iter().map(|v| v / 1e4).collect()
    }

    #[test]
    fn a_spread_reaches_as_far_as_it_is_told_and_loses_no_light() {
        let Some(p) = passes() else { return };
        let (n, at) = (900u32, 450u32);
        for reach in [6.0f32, 10.0, 25.0, 60.0, 100.0, 150.0] {
            let mut by: Vec<(f32, f32)> = point(&p, n, at, reach).iter().enumerate().map(|(i, v)| ((i as f32 % n as f32 - at as f32).hypot((i as u32 / n) as f32 - at as f32), *v)).collect();
            by.sort_by(|a, b| a.0.total_cmp(&b.0));
            let sum: f32 = by.iter().map(|v| v.1).sum();
            assert!((sum - 1.0).abs() < 0.01, "reach {reach}: {sum} of the light is there");
            let mut within = 0.0;
            let most = by.iter().find(|v| { within += v.1; within >= 0.9 * sum }).unwrap().0;
            assert!((most / reach - 1.0).abs() < 0.15, "nine tenths of it within {most} of {reach}");
        }
    }

    #[test]
    fn a_point_moving_over_the_texels_glows_the_same_all_the_way() {
        let Some(p) = passes() else { return };
        for reach in [8.0f32, 30.0, 90.0] {
            let there: Vec<f32> = (300..316).map(|at| point(&p, 600, at, reach)[(at * 600 + at + (reach / 4.0) as u32) as usize]).collect();
            let (low, high) = there.iter().fold((f32::MAX, 0f32), |m, v| (m.0.min(*v), m.1.max(*v)));
            assert!((high - low) / (high + low) < 0.03, "reach {reach}: {low} to {high} as it moves");
        }
    }

    #[test]
    fn a_pyramid_widens_evenly_and_splits_its_light_whole() {
        let mut last = octaves(1.0);
        for k in 1..200 {
            let now = octaves(1.05f32.powi(k));
            assert!((now.iter().sum::<f32>() - 1.0).abs() < 1e-5);
            let moved = (0..now.len()).map(|i| (now[i] - last.get(i).copied().unwrap_or(0.0)).abs()).fold(0.0, f32::max);
            assert!(moved < 0.06, "a twentieth wider moves no level by more than that: {moved} at {k}");
            last = now;
        }
        assert_eq!(octaves(0.0).len(), 1, "nothing to spread is the frame itself");
    }
}
