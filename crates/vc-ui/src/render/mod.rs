//! Draws a [`Scene`] with wgpu: Metal on macOS, Direct3D 12 on Windows, the same shaders on both.
//!
//! Everything is painted into one picture in gamma-encoded Display P3. Glass and blurred layers
//! interrupt the painting to filter what is there; a last pass converts to the window's colours.
use crate::{
    geom::{Rect, rect},
    scene::{ImageId, Op, Params, Pipe, Scene, ShaderId},
    text::{Atlas, TextSystem},
};
use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};
use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, channel},
    },
};
use wgpu::{BindingResource as Res, ShaderStages as Stage, TextureFormat as Format, TextureUsages as Usage};

const COMMON: &str = include_str!("common.wgsl");
const UI: &str = include_str!("ui.wgsl");
const CUSTOM: &str = include_str!("custom.wgsl");
const POST: &str = include_str!("post.wgsl");
/// The format of the picture, its layers and all blurs.
const PICTURE: Format = Format::Rgba8Unorm;
/// Pictures of cached shaders: stretched ones would show the steps of eight bits.
const FINE: Format = Format::Rgba16Float;
const SLOT: u64 = 256;
/// The same for the numbers of a custom shader, which are a multiple of that.
const PARAM_SLOT: u64 = size_of::<Params>() as u64;

/// How a shader will be drawn, so that its pipeline is ready in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draws {
    /// With [`crate::scene::Painter::shader`] or [`Renderer::bake`].
    Direct,
    /// With [`crate::scene::Painter::shader_cached`].
    Cached,
}

#[derive(Debug)]
pub struct GpuError(String);
impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "graphics: {}", self.0)
    }
}
impl std::error::Error for GpuError {}
fn oops(e: impl fmt::Display) -> GpuError {
    GpuError(e.to_string())
}

/// What the window's pixels mean.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Output {
    DisplayP3,
    Srgb,
    /// Linear, wide, with white at this value.
    ScRgb(f32),
}

struct Image {
    texture: wgpu::Texture,
    bind: wgpu::BindGroup,
}

/// The device, the pipelines and the pictures. Knows nothing about windows.
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    base_layout: wgpu::BindGroupLayout,
    image_layout: wgpu::BindGroupLayout,
    params_layout: wgpu::BindGroupLayout,
    post_layout: wgpu::BindGroupLayout,
    shader_layout: wgpu::PipelineLayout,
    /// In the order of [`Pipe::ALL`].
    ui: Vec<wgpu::RenderPipeline>,
    down: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    present: HashMap<Format, wgpu::RenderPipeline>,
    shaders: Vec<(wgpu::RenderPipeline, Draws)>,
    images: Vec<Option<Image>>,
    free_images: Vec<u32>,
    sampler: wgpu::Sampler,
    can_time: bool,
    lost: Arc<AtomicBool>,
}

pub fn instance() -> wgpu::Instance {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = if cfg!(target_os = "macos") { wgpu::Backends::METAL } else { wgpu::Backends::DX12 };
    if !cfg!(debug_assertions) {
        desc.flags = wgpu::InstanceFlags::empty();
    }
    // Direct3D: wait on the swap chain's own signal before starting a frame, which keeps at most
    // one frame queued and so ties the animation clock to the display.
    desc.backend_options.dx12.latency_waitable_object = wgpu::Dx12UseFrameLatencyWaitableObject::Wait;
    wgpu::Instance::new(desc)
}

/// Minimal executor: wgpu's native futures resolve without outside help.
pub(crate) fn block_on<F: Future>(f: F) -> F::Output {
    struct Unpark(std::thread::Thread);
    impl std::task::Wake for Unpark {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark()
        }
    }
    let waker = std::sync::Arc::new(Unpark(std::thread::current())).into();
    let mut f = std::pin::pin!(f);
    loop {
        if let std::task::Poll::Ready(out) = f.as_mut().poll(&mut std::task::Context::from_waker(&waker)) {
            return out;
        }
        std::thread::park()
    }
}

impl Gpu {
    /// For drawing without a window.
    pub fn headless() -> Result<Gpu, GpuError> {
        Self::new(instance(), None)
    }

    pub fn new(instance: wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<Gpu, GpuError> {
        let options = wgpu::RequestAdapterOptions {
            // The integrated GPU is enough and does not wake the big one in a laptop.
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: surface,
            ..Default::default()
        };
        let adapter = block_on(instance.request_adapter(&options)).map_err(oops)?;
        let timing = wgpu::Features::TIMESTAMP_QUERY;
        let can_time = adapter.features().contains(timing);
        let limits = wgpu::Limits {
            max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d.min(16384),
            ..Default::default()
        };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("vc-ui"),
            required_features: if can_time { timing } else { wgpu::Features::empty() },
            required_limits: limits,
            ..Default::default()
        }))
        .map_err(oops)?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |_, message| {
            log::error!("the graphics device was lost: {message}");
            flag.store(true, Relaxed);
        });

        // Errors after a loss are only echoes of it. Any other is a mistake in this module: loud
        // while developing, survivable in the hands of a user.
        let flag = lost.clone();
        device.on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
            if !flag.load(Relaxed) {
                log::error!("{e}");
                debug_assert!(false, "{e}");
            }
        }));

        let buffer = |binding, visibility, ty, dynamic, size| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: dynamic,
                min_binding_size: std::num::NonZeroU64::new(size),
            },
            count: None,
        };
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: Stage::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: Stage::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some(label), entries })
        };
        let uniform = wgpu::BufferBindingType::Uniform;
        let storage = wgpu::BufferBindingType::Storage { read_only: true };
        let both = Stage::VERTEX_FRAGMENT;
        let base_layout = layout(
            "base",
            &[
                buffer(0, both, uniform, true, size_of::<Globals>() as u64),
                buffer(1, both, storage, false, size_of::<crate::scene::Inst>() as u64),
                buffer(2, Stage::FRAGMENT, storage, false, size_of::<crate::scene::Clip>() as u64),
                sampler(3),
                texture(4),
                texture(5),
            ],
        );
        let image_layout = layout("image", &[texture(0)]);
        let params_layout = layout("params", &[buffer(0, Stage::FRAGMENT, uniform, true, PARAM_SLOT)]);
        let post_layout =
            layout("post", &[buffer(0, both, uniform, true, size_of::<Post>() as u64), texture(1), sampler(2)]);
        let pipes = |label, groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let ui_layout = pipes("ui", &[Some(&base_layout), Some(&image_layout)]);
        let shader_layout = pipes("custom", &[Some(&base_layout), Some(&params_layout)]);
        let post_pipes = pipes("post", &[Some(&post_layout)]);

        let (d, source) = (&device, format!("{COMMON}{UI}"));
        let (ui, down, blur) = std::thread::scope(|s| {
            let (source, layout, post) = (&source, &ui_layout, &post_pipes);
            let ui =
                Pipe::ALL.map(|(_, entry)| s.spawn(move || pipeline(d, entry, layout, source, entry, PICTURE, true)));
            let filters = ["down", "blur"].map(|e| s.spawn(move || pipeline(d, e, post, POST, e, PICTURE, false)));
            let [down, blur] = filters.map(|t| t.join().map_err(|_| oops("a shader did not compile")));
            (ui.map(|t| t.join().map_err(|_| oops("a shader did not compile"))), down, blur)
        });
        let (ui, down, blur) = (ui.into_iter().collect::<Result<Vec<_>, _>>()?, down?, blur?);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let mut gpu = Gpu {
            instance,
            adapter,
            device,
            queue,
            base_layout,
            image_layout,
            params_layout,
            post_layout,
            shader_layout,
            ui,
            down,
            blur,
            present: HashMap::new(),
            shaders: Vec::new(),
            images: Vec::new(),
            free_images: Vec::new(),
            sampler,
            can_time,
            lost,
        };
        // Image 0 is what shapes and text have bound when no picture is involved.
        gpu.add_image(1, 1, &[255; 4]);
        Ok(gpu)
    }

    /// True after a driver update or a crash of the GPU: everything on it is gone.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Relaxed)
    }

    /// Registers a fragment shader. `source` is WGSL with `fn shade(s: Shade) -> vec4f` that
    /// returns premultiplied, gamma-encoded Display P3 and reads its numbers from `u`.
    pub fn add_shader(&mut self, label: &str, source: &str, draws: Draws) -> ShaderId {
        let source = format!("{COMMON}{CUSTOM}{source}");
        let format = if draws == Draws::Cached { FINE } else { PICTURE };
        self.shaders.push((pipeline(&self.device, label, &self.shader_layout, &source, "fs", format, true), draws));
        ShaderId(self.shaders.len() as u32 - 1)
    }

    fn store(&mut self, texture: wgpu::Texture) -> ImageId {
        let bind = self.image_bind(&texture.create_view(&Default::default()));
        let image = Some(Image { texture, bind });
        match self.free_images.pop() {
            Some(i) => {
                self.images[i as usize] = image;
                ImageId(i)
            }
            None => {
                self.images.push(image);
                ImageId(self.images.len() as u32 - 1)
            }
        }
    }

    /// Premultiplied, gamma-encoded Display P3, eight bits per channel.
    pub fn add_image(&mut self, w: u32, h: u32, rgba: &[u8]) -> ImageId {
        let texture = self.texture("image", w, h, PICTURE, Usage::TEXTURE_BINDING | Usage::COPY_DST);
        upload(&self.queue, &texture, w, 0..h, 4, rgba);
        self.store(texture)
    }

    pub fn remove_image(&mut self, id: ImageId) {
        self.images[id.0 as usize] = None;
        self.free_images.push(id.0);
    }

    pub fn image_size(&self, id: ImageId) -> [u32; 2] {
        self.images[id.0 as usize].as_ref().map_or([0, 0], |i| [i.texture.width(), i.texture.height()])
    }

    fn texture(&self, label: &str, w: u32, h: u32, format: Format, usage: Usage) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    fn image_bind(&self, view: &wgpu::TextureView) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image"),
            layout: &self.image_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: Res::TextureView(view) }],
        })
    }

    fn present_pipeline(&mut self, format: Format) {
        self.present.entry(format).or_insert_with(|| {
            let layout = self.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("present"),
                bind_group_layouts: &[Some(&self.post_layout)],
                immediate_size: 0,
            });
            pipeline(&self.device, "present", &layout, POST, "present", format, false)
        });
    }
}

fn pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    source: &str,
    entry: &str,
    format: Format,
    blend: bool,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let topology = if blend { wgpu::PrimitiveTopology::TriangleStrip } else { wgpu::PrimitiveTopology::TriangleList };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState { topology, ..Default::default() },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: blend.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn upload(queue: &wgpu::Queue, t: &wgpu::Texture, w: u32, rows: std::ops::Range<u32>, channels: u32, px: &[u8]) {
    let stride = w * channels;
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: t,
            mip_level: 0,
            origin: wgpu::Origin3d { x: 0, y: rows.start, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &px[(rows.start * stride) as usize..(rows.end * stride) as usize],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
        wgpu::Extent3d { width: w, height: rows.end - rows.start, depth_or_array_layers: 1 },
    );
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    size: [f32; 2],
    scale: f32,
    time: f32,
    seed: f32,
    text_boost: f32,
    origin: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Post {
    src: [f32; 4],
    step: [f32; 2],
    sigma: f32,
    mode: u32,
    lo: [f32; 2],
    hi: [f32; 2],
}

/// Fixed-size records for dynamic uniform offsets.
#[derive(Default)]
struct Slots(Vec<u8>);
impl Slots {
    fn push<T: Pod>(&mut self, v: T) -> u32 {
        let at = self.0.len();
        self.0.extend_from_slice(bytes_of(&v));
        self.0.resize(at + SLOT as usize, 0);
        at as u32
    }
}

/// A texture that can be painted, sampled as an image, and read by the filters.
struct Target {
    view: wgpu::TextureView,
    image: wgpu::BindGroup,
    post: Option<wgpu::BindGroup>,
    texture: wgpu::Texture,
    busy: bool,
    idle_frames: u32,
}

/// What a cached shader drew, for as long as its numbers stay the same.
struct Kept {
    key: u64,
    size: [u32; 2],
    target: Target,
}

/// A planned blur: which pooled targets and slots each pass uses.
struct Filter {
    /// (from, to, slot, width, height, is it a halving); `from` None is the base picture.
    passes: Vec<(Option<usize>, usize, u32, u32, u32, bool)>,
    result: usize,
}

/// Two timestamps per frame. Frames overlap on the GPU, so each has a pair of its own, in one set
/// because Metal hands out only about thirty sets per process. They are
/// only resolved once the frame has finished: Metal may otherwise resolve before the last one is
/// written.
struct Timer {
    set: wgpu::QuerySet,
    free: Vec<Stamp>,
    drawing: Vec<(Stamp, Receiver<bool>)>,
    waiting: Vec<(Stamp, Receiver<bool>)>,
}

struct Stamp {
    first: u32,
    resolve: wgpu::Buffer,
    read: wgpu::Buffer,
}

/// Trades the sharpness of large soft pictures for time. A slow GPU, or one that is busy running a
/// voice model, gets fewer pixels to shade until a frame takes well under half a refresh.
#[derive(Debug, Default)]
struct Governor {
    level: usize,
    seen: usize,
    calm: u32,
}

impl Governor {
    const DETAIL: [f32; 4] = [1.0, 0.8, 0.62, 0.48];
    fn step(&mut self, times: &[f32], period: f32) -> f32 {
        const WINDOW: usize = 24;
        self.seen = self.seen.min(times.len());
        if times.len() - self.seen >= WINDOW {
            let mut last: Vec<f32> = times[times.len() - WINDOW..].to_vec();
            last.sort_by(f32::total_cmp);
            let typical = last[WINDOW / 2] / period;
            self.seen = times.len();
            if typical > 0.55 {
                self.calm = 0;
                self.level = (self.level + 1).min(Self::DETAIL.len() - 1)
            } else if typical < 0.22 {
                self.calm += 1;
                // Slower to come back than to give way, so that it does not flutter.
                if self.calm >= 6 {
                    (self.calm, self.level) = (0, self.level.saturating_sub(1))
                }
            } else {
                self.calm = 0
            }
        }
        Self::DETAIL[self.level]
    }
}

/// Everything a window needs to draw scenes, and the memory that follows its size.
pub struct Renderer {
    pub gpu: Gpu,
    globals: wgpu::Buffer,
    insts: wgpu::Buffer,
    clips: wgpu::Buffer,
    params: wgpu::Buffer,
    params_bind: wgpu::BindGroup,
    post: wgpu::Buffer,
    base: Option<wgpu::BindGroup>,
    masks: Option<wgpu::TextureView>,
    colors: Option<wgpu::TextureView>,
    mask_tex: Option<wgpu::Texture>,
    color_tex: Option<wgpu::Texture>,
    picture: Option<Target>,
    pool: Vec<Target>,
    kept: Vec<Kept>,
    /// Lowers the resolution of cached shaders while the GPU is short of time.
    governor: Governor,
    timer: Option<Timer>,
    /// GPU milliseconds of recent frames, newest last. Empty where the driver cannot tell.
    pub gpu_times: Vec<f32>,
    frame: u32,
}

const TARGET: Usage = Usage::RENDER_ATTACHMENT.union(Usage::TEXTURE_BINDING).union(Usage::COPY_SRC);

fn make_buffer(device: &wgpu::Device, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let usage = usage | wgpu::BufferUsages::COPY_DST;
    device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
}

impl Renderer {
    pub fn new(mut gpu: Gpu) -> Self {
        use wgpu::BufferUsages as B;
        let d = gpu.device.clone();
        let params = make_buffer(&d, "params", PARAM_SLOT * 16, B::UNIFORM);
        let params_bind = params_bind(&gpu, &params);
        const FRAMES: u32 = 5;
        let stamp = |i| Stamp {
            first: i * 2,
            resolve: make_buffer(&d, "times", 16, B::QUERY_RESOLVE | B::COPY_SRC),
            read: make_buffer(&d, "times", 16, B::MAP_READ),
        };
        let timer = gpu.can_time.then(|| Timer {
            set: d.create_query_set(&wgpu::QuerySetDescriptor {
                label: None,
                ty: wgpu::QueryType::Timestamp,
                count: 2 * FRAMES,
            }),
            free: (0..FRAMES).map(stamp).collect(),
            drawing: Vec::new(),
            waiting: Vec::new(),
        });
        gpu.present_pipeline(PICTURE);
        Self {
            globals: make_buffer(&d, "globals", SLOT * 16, B::UNIFORM),
            insts: make_buffer(&d, "insts", 192 * 1024, B::STORAGE),
            clips: make_buffer(&d, "clips", 80 * 64, B::STORAGE),
            params,
            params_bind,
            post: make_buffer(&d, "post", SLOT * 64, B::UNIFORM),
            base: None,
            masks: None,
            colors: None,
            mask_tex: None,
            color_tex: None,
            picture: None,
            pool: Vec::new(),
            kept: Vec::new(),
            governor: Governor::default(),
            timer,
            gpu_times: Vec::new(),
            frame: 0,
            gpu,
        }
    }

    fn target(&self, w: u32, h: u32, format: Format) -> Target {
        let texture = self.gpu.texture("target", w, h, format, TARGET);
        let view = texture.create_view(&Default::default());
        let image = self.gpu.image_bind(&view);
        Target { post: None, view, image, texture, busy: true, idle_frames: 0 }
    }

    /// Finds or makes a spare target at least this big.
    fn borrow(&mut self, w: u32, h: u32) -> usize {
        let fits = |t: &Target| {
            let (tw, th) = (t.texture.width(), t.texture.height());
            !t.busy && tw >= w && th >= h && tw <= w.max(64) * 2 && th <= h.max(64) * 2
        };
        if let Some(i) = self.pool.iter().position(fits) {
            (self.pool[i].busy, self.pool[i].idle_frames) = (true, 0);
            return i;
        }
        // Sizes in steps, so that a panel that grows by a pixel per frame does not make new ones.
        let t = self.target(w.next_multiple_of(128), h.next_multiple_of(128), PICTURE);
        self.pool.push(t);
        self.pool.len() - 1
    }

    fn sync_atlas(&mut self, which: bool, atlas: &mut Atlas) {
        let (tex, view) =
            if which { (&mut self.mask_tex, &mut self.masks) } else { (&mut self.color_tex, &mut self.colors) };
        if atlas.resized || tex.is_none() {
            let format = if atlas.channels == 1 { Format::R8Unorm } else { Format::Rgba8Unorm };
            let t =
                self.gpu.texture("atlas", atlas.size, atlas.height, format, Usage::TEXTURE_BINDING | Usage::COPY_DST);
            *view = Some(t.create_view(&Default::default()));
            *tex = Some(t);
            self.base = None;
            (atlas.resized, atlas.dirty) = (false, Some(0..atlas.height));
        }
        if let (Some(rows), Some(t)) = (atlas.dirty.take(), tex) {
            upload(&self.gpu.queue, t, atlas.size, rows, atlas.channels, &atlas.pixels);
        }
    }

    /// Plans a Gaussian blur of `area` of `from` (whose top left is at `origin`). Returns the
    /// plan and what the shader needs to find a window position in the result.
    fn plan(
        &mut self,
        from: Option<usize>,
        src: Rect,
        area: Rect,
        sigma: f32,
        slots: &mut Slots,
    ) -> (Filter, [f32; 4]) {
        let levels = (sigma / 2.0).log2().floor().clamp(0.0, 5.0) as u32;
        let cell = (1u32 << levels) as f32;
        // Reach past the area by as far as the blur sees, on a grid so that it does not shimmer.
        let reach = (sigma * 2.6).ceil() + 2.0 * cell;
        let wide = area.inset(-reach).intersect(src.inset(-4.0 * cell));
        let snap = |v: f32| (v / cell).floor() * cell;
        let (x0, y0) = (snap(wide.x), snap(wide.y));
        let (w0, h0) = (((wide.right() - x0) / cell).ceil() as u32, ((wide.bottom() - y0) / cell).ceil() as u32);
        let mut passes = Vec::new();
        let (size, mut at) = match from {
            None => ([src.w, src.h], None),
            Some(i) => ([self.pool[i].texture.width() as f32, self.pool[i].texture.height() as f32], Some(i)),
        };
        let mut tex = size;
        // Where the output's top left and one output pixel are in the source, in source pixels.
        let (mut ox, mut oy) = (x0 - src.x, y0 - src.y);
        let mut valid = [src.w, src.h];
        let mut level = |this: &mut Self,
                         slots: &mut Slots,
                         at: &mut Option<usize>,
                         w,
                         h,
                         zoom: f32,
                         step: [f32; 2],
                         sigma,
                         half| {
            let to = this.borrow(w, h);
            let post = Post {
                src: [ox / tex[0], oy / tex[1], w as f32 * zoom / tex[0], h as f32 * zoom / tex[1]],
                step: [step[0] / tex[0], step[1] / tex[1]],
                sigma,
                mode: 0,
                lo: [0.5 / tex[0], 0.5 / tex[1]],
                hi: [(valid[0] - 0.5) / tex[0], (valid[1] - 0.5) / tex[1]],
            };
            passes.push((*at, to, slots.push(post), w, h, half));
            if let Some(old) = *at
                && Some(old) != from
            {
                this.pool[old].busy = false
            }
            *at = Some(to);
            tex = [this.pool[to].texture.width() as f32, this.pool[to].texture.height() as f32];
            (ox, oy, valid) = (0.0, 0.0, [w as f32, h as f32]);
        };
        for j in 1..=levels {
            let k = levels - j;
            level(self, slots, &mut at, w0 << k, h0 << k, 2.0, [1.0, 1.0], 0.0, true);
        }
        // The halvings already blurred a little.
        let done = 0.25 * (cell * cell - 1.0);
        let left = ((sigma * sigma - done).max(0.05)).sqrt() / cell;
        level(self, slots, &mut at, w0, h0, 1.0, [1.0, 0.0], left, false);
        level(self, slots, &mut at, w0, h0, 1.0, [0.0, 1.0], left, false);
        let result = at.unwrap_or(0);
        let t = &self.pool[result].texture;
        let uv = [x0, y0, 1.0 / (t.width() as f32 * cell), 1.0 / (t.height() as f32 * cell)];
        (Filter { passes, result }, uv)
    }

    fn post_bind(&self, view: &wgpu::TextureView) -> wgpu::BindGroup {
        let size = std::num::NonZeroU64::new(size_of::<Post>() as u64);
        self.gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post"),
            layout: &self.gpu.post_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: Res::Buffer(wgpu::BufferBinding { buffer: &self.post, offset: 0, size }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: Res::TextureView(view) },
                wgpu::BindGroupEntry { binding: 2, resource: Res::Sampler(&self.gpu.sampler) },
            ],
        })
    }

    /// Draws the scene onto `out`.
    pub fn render(&mut self, scene: &mut Scene, text: &mut TextSystem, time: f32, out: &wgpu::Texture, output: Output) {
        self.frame = self.frame.wrapping_add(1);
        self.read_times();
        self.sync_atlas(true, &mut text.mask);
        self.sync_atlas(false, &mut text.color);
        self.gpu.present_pipeline(out.format());

        let [w, h] = scene.size;
        if self.picture.as_ref().is_none_or(|t| (t.texture.width(), t.texture.height()) != (w, h)) {
            self.picture = Some(self.target(w, h, PICTURE));
        }
        for t in &mut self.pool {
            (t.busy, t.idle_frames) = (false, t.idle_frames + 1);
        }
        self.pool.retain(|t| t.idle_frames < 240);
        for k in &mut self.kept {
            (k.target.busy, k.target.idle_frames) = (false, k.target.idle_frames + 1);
        }
        // One spare per shader is enough to paint the next change into.
        self.kept.retain(|k| k.target.idle_frames < 90);

        // First pass over the list: decide on textures and write down every number.
        let mut globals = Slots::default();
        let mut posts = Slots::default();
        let window = rect(0.0, 0.0, w as f32, h as f32);
        let (scale, seed) = (scene.scale, (self.frame % 64) as f32);
        let view = |r: Rect| Globals { size: [r.w, r.h], scale, time, seed, text_boost: 1.22, origin: [r.x, r.y] };
        globals.push(view(window));
        enum Step {
            Op(usize),
            Begin {
                target: usize,
                slot: u32,
                size: [u32; 2],
            },
            Filter(Filter),
            Image {
                inst: u32,
                target: usize,
            },
            /// Paint a cached shader's picture.
            Make {
                kept: usize,
                id: ShaderId,
                fill: u32,
                params: u32,
                slot: u32,
            },
            Kept {
                inst: u32,
                kept: usize,
            },
            End,
        }
        let mut steps = Vec::with_capacity(scene.ops.len() + 8);
        let mut open: Vec<(usize, Rect)> = Vec::new();
        for i in 0..scene.ops.len() {
            match scene.ops[i] {
                Op::Draw { .. } | Op::Shader { .. } => steps.push(Step::Op(i)),
                Op::Glass { inst, sigma, area } => {
                    let (filter, uv) = self.plan(None, window, area, sigma.max(0.6), &mut posts);
                    scene.insts[inst as usize].uv = uv;
                    let target = filter.result;
                    steps.push(Step::Filter(filter));
                    steps.push(Step::Image { inst, target });
                }
                Op::Cached { id, fill, inst, params, size } => {
                    let bytes = bytes_of(&scene.params[params as usize]);
                    let key = crate::text::fnv(id.0 as u64 ^ (size[0] as u64) << 20 ^ (size[1] as u64) << 40, bytes);
                    let kept = match self.kept.iter().position(|k| k.key == key && k.size == size) {
                        Some(i) => i,
                        None => {
                            let room = |k: &Kept| !k.target.busy && k.target.idle_frames > 0 && k.size == size;
                            let i = self.kept.iter().position(room).unwrap_or_else(|| {
                                let target = self.target(size[0], size[1], FINE);
                                self.kept.push(Kept { key, size, target });
                                self.kept.len() - 1
                            });
                            self.kept[i].key = key;
                            let area = rect(0.0, 0.0, size[0] as f32, size[1] as f32);
                            steps.push(Step::Make { kept: i, id, fill, params, slot: globals.push(view(area)) });
                            i
                        }
                    };
                    (self.kept[kept].target.busy, self.kept[kept].target.idle_frames) = (true, 0);
                    steps.push(Step::Kept { inst, kept });
                }
                Op::Begin { area } => {
                    let (x, y) = (area.x.floor(), area.y.floor());
                    let size = [(area.right() - x).ceil().max(1.0), (area.bottom() - y).ceil().max(1.0)];
                    let area = rect(x, y, size[0], size[1]);
                    let size = size.map(|v| v as u32);
                    let target = self.borrow(size[0], size[1]);
                    steps.push(Step::Begin { target, slot: globals.push(view(area)), size });
                    open.push((target, area));
                }
                Op::End { inst, sigma, .. } => {
                    steps.push(Step::End);
                    let Some((layer, area)) = open.pop() else { continue };
                    let t = &self.pool[layer].texture;
                    let mut uv = [area.x, area.y, 1.0 / t.width() as f32, 1.0 / t.height() as f32];
                    let mut target = layer;
                    if sigma > 0.35 {
                        let (filter, blurred) = self.plan(Some(layer), area, area, sigma, &mut posts);
                        (uv, target) = (blurred, filter.result);
                        steps.push(Step::Filter(filter));
                    }
                    scene.insts[inst as usize].uv = uv;
                    steps.push(Step::Image { inst, target });
                }
            }
        }
        let (mode, white) = match output {
            Output::DisplayP3 => (0, 1.0),
            Output::Srgb => (1, 1.0),
            Output::ScRgb(white) => (2, white),
        };
        let last = posts.push(Post {
            src: [0.0, 0.0, 1.0, 1.0],
            step: [0.0; 2],
            sigma: white,
            mode,
            lo: [0.0; 2],
            hi: [1.0; 2],
        });

        self.upload(scene, &globals, &posts);

        // Second pass: record.
        for i in 0..self.pool.len() {
            if self.pool[i].post.is_none() {
                self.pool[i].post = Some(self.post_bind(&self.pool[i].view))
            }
        }
        if self.picture.as_ref().is_some_and(|p| p.post.is_none()) {
            let bind = self.picture.as_ref().map(|p| self.post_bind(&p.view));
            if let Some(p) = &mut self.picture {
                p.post = bind
            }
        }
        let (Some(picture), Some(base)) = (&self.picture, &self.base) else { return };
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        let times = |a: Option<u32>, b: Option<u32>| {
            let timer = self.timer.as_ref()?;
            let first = timer.free.last()?.first;
            Some(wgpu::RenderPassTimestampWrites {
                query_set: &timer.set,
                beginning_of_pass_write_index: a.map(|i| first + i),
                end_of_pass_write_index: b.map(|i| first + i),
            })
        };
        let begin = |enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, clear: bool, first: bool| {
            let load = if clear { wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT) } else { wgpu::LoadOp::Load };
            enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: if first { times(Some(0), None) } else { None },
                occlusion_query_set: None,
                multiview_mask: None,
            })
            .forget_lifetime()
        };
        let white = |id: Option<ImageId>| {
            let found = id.and_then(|id| self.gpu.images.get(id.0 as usize)).or(self.gpu.images.first());
            found.and_then(|i| i.as_ref()).map(|i| &i.bind)
        };
        // Which pipeline is bound, so that it is only set when it changes.
        let mut bound: Option<Pipe> = None;
        let set = |p: &mut wgpu::RenderPass<'static>, bound: &mut Option<Pipe>, pipe: Pipe| {
            if *bound != Some(pipe) {
                *bound = Some(pipe);
                p.set_pipeline(&self.gpu.ui[pipe as usize]);
            }
        };
        let mut stack: Vec<(&wgpu::TextureView, u32, [u32; 2])> = vec![(&picture.view, 0, [w, h])];
        let mut pass = Some(begin(&mut enc, &picture.view, true, true));
        for step in &steps {
            let top = *stack.last().unwrap_or(&(&picture.view, 0, [w, h]));
            if let Step::Filter(f) = step {
                pass = None;
                for &(from, to, slot, w, h, half) in &f.passes {
                    let source = from.map_or(picture, |i| &self.pool[i]);
                    let mut p = begin(&mut enc, &self.pool[to].view, true, false);
                    p.set_pipeline(if half { &self.gpu.down } else { &self.gpu.blur });
                    p.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
                    p.set_scissor_rect(0, 0, w, h);
                    p.set_bind_group(0, &source.post, &[slot]);
                    p.draw(0..3, 0..1);
                }
                continue;
            }
            if let Step::Make { kept, id, fill, params, slot } = step {
                pass = None;
                let k = &self.kept[*kept];
                let mut p = begin(&mut enc, &k.target.view, true, false);
                p.set_pipeline(&self.gpu.shaders[id.0 as usize].0);
                p.set_bind_group(0, base, &[*slot]);
                p.set_bind_group(1, &self.params_bind, &[params * PARAM_SLOT as u32]);
                p.draw(0..4, *fill..*fill + 1);
                continue;
            }
            if let Step::Begin { target, slot, size } = step {
                let t = &self.pool[*target];
                drop(pass.take());
                let mut p = begin(&mut enc, &t.view, true, false);
                p.set_viewport(0.0, 0.0, size[0] as f32, size[1] as f32, 0.0, 1.0);
                p.set_scissor_rect(0, 0, size[0], size[1]);
                p.set_bind_group(0, base, &[*slot]);
                pass = Some(p);
                bound = None;
                stack.push((&t.view, *slot, *size));
                continue;
            }
            if let Step::End = step {
                pass = None;
                stack.pop();
                continue;
            }
            let p = pass.get_or_insert_with(|| {
                bound = None;
                let mut p = begin(&mut enc, top.0, false, false);
                p.set_viewport(0.0, 0.0, top.2[0] as f32, top.2[1] as f32, 0.0, 1.0);
                p.set_scissor_rect(0, 0, top.2[0], top.2[1]);
                p
            });
            p.set_bind_group(0, base, &[top.1]);
            match step {
                Step::Op(i) => match scene.ops[*i] {
                    Op::Draw { start, end, image, pipe } => {
                        set(p, &mut bound, pipe);
                        if let Some(bind) = white(image) {
                            p.set_bind_group(1, bind, &[]);
                            p.draw(0..4, start..end);
                        }
                    }
                    Op::Shader { id, inst, params } => {
                        bound = None;
                        p.set_pipeline(&self.gpu.shaders[id.0 as usize].0);
                        p.set_bind_group(1, &self.params_bind, &[params * PARAM_SLOT as u32]);
                        p.draw(0..4, inst..inst + 1);
                    }
                    _ => {}
                },
                Step::Image { inst, .. } | Step::Kept { inst, .. } => {
                    set(p, &mut bound, Pipe::of(scene.insts[*inst as usize].ids[0]));
                    let picture = match step {
                        Step::Image { target, .. } => &self.pool[*target].image,
                        Step::Kept { kept, .. } => &self.kept[*kept].target.image,
                        _ => continue,
                    };
                    p.set_bind_group(1, picture, &[]);
                    p.draw(0..4, *inst..*inst + 1);
                }
                _ => {}
            }
        }
        drop(pass);
        let view = out.create_view(&Default::default());
        let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                // The whole window is overwritten; clearing just tells the GPU not to load it.
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: times(None, Some(1)),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        if let Some(pipe) = self.gpu.present.get(&out.format()) {
            p.set_pipeline(pipe);
            p.set_bind_group(0, &picture.post, &[last]);
            p.draw(0..3, 0..1);
        }
        drop(p);
        self.finish(enc);
    }

    fn upload(&mut self, scene: &Scene, globals: &Slots, posts: &Slots) {
        let gpu = &self.gpu;
        let fit = |b: &mut wgpu::Buffer, bytes: &[u8]| {
            let grow = bytes.len() as u64 > b.size();
            if grow {
                *b = make_buffer(&gpu.device, "grown", (bytes.len() as u64).next_power_of_two(), b.usage());
            }
            gpu.queue.write_buffer(b, 0, bytes);
            grow
        };
        let mut rebind = fit(&mut self.globals, &globals.0);
        rebind |= fit(&mut self.insts, cast_slice(&scene.insts));
        rebind |= fit(&mut self.clips, cast_slice(&scene.clips));
        if fit(&mut self.params, cast_slice::<Params, u8>(&scene.params)) {
            self.params_bind = params_bind(gpu, &self.params)
        }
        if fit(&mut self.post, &posts.0) {
            for t in self.pool.iter_mut().chain(&mut self.picture) {
                t.post = None
            }
        }
        if (rebind || self.base.is_none())
            && let (Some(masks), Some(colors)) = (&self.masks, &self.colors)
        {
            let size = std::num::NonZeroU64::new(size_of::<Globals>() as u64);
            let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
            self.base = Some(gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("base"),
                layout: &gpu.base_layout,
                entries: &[
                    entry(0, Res::Buffer(wgpu::BufferBinding { buffer: &self.globals, offset: 0, size })),
                    entry(1, self.insts.as_entire_binding()),
                    entry(2, self.clips.as_entire_binding()),
                    entry(3, Res::Sampler(&gpu.sampler)),
                    entry(4, Res::TextureView(masks)),
                    entry(5, Res::TextureView(colors)),
                ],
            }));
        }
    }

    fn finish(&mut self, enc: wgpu::CommandEncoder) {
        self.gpu.queue.submit([enc.finish()]);
        if let Some(t) = &mut self.timer
            && let Some(s) = t.free.pop()
        {
            let (tx, rx) = channel();
            self.gpu.queue.on_submitted_work_done(move || {
                let _ = tx.send(true);
            });
            t.drawing.push((s, rx));
        }
    }

    fn read_times(&mut self) {
        let Some(t) = &mut self.timer else { return };
        let _ = self.gpu.device.poll(wgpu::PollType::Poll);
        let done = |list: &mut Vec<(Stamp, Receiver<bool>)>| {
            let mut out = Vec::new();
            let mut i = 0;
            while i < list.len() {
                match list[i].1.try_recv() {
                    Ok(ok) => out.push((list.remove(i).0, ok)),
                    Err(_) => i += 1,
                }
            }
            out
        };
        let period = self.gpu.queue.get_timestamp_period();
        for (s, ok) in done(&mut t.waiting) {
            if ok {
                if let Ok(view) = s.read.slice(..).get_mapped_range() {
                    let v: Vec<u64> = view.as_chunks().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
                    if v[0] != 0 && v[1] > v[0] {
                        self.gpu_times.push((v[1] - v[0]) as f32 * period / 1e6)
                    }
                }
                s.read.unmap();
            }
            t.free.push(s);
        }
        let ready = done(&mut t.drawing);
        if !ready.is_empty() {
            let mut enc = self.gpu.device.create_command_encoder(&Default::default());
            for (s, _) in &ready {
                enc.resolve_query_set(&t.set, s.first..s.first + 2, &s.resolve, 0);
                enc.copy_buffer_to_buffer(&s.resolve, 0, &s.read, 0, 16);
            }
            self.gpu.queue.submit([enc.finish()]);
            for (s, _) in ready {
                let (tx, rx) = channel();
                s.read.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r.is_ok());
                });
                t.waiting.push((s, rx));
            }
        }
        if self.gpu_times.len() > 4096 {
            self.gpu_times.drain(..2048);
        }
    }

    /// Call after each frame that is part of a movement, with the time between refreshes in
    /// milliseconds. Returns the detail the next scene should use.
    pub(crate) fn govern(&mut self, period: f32) -> f32 {
        self.governor.step(&self.gpu_times, period)
    }

    /// Waits until the GPU has finished everything, so that [`Renderer::gpu_times`] is complete
    /// and frames do not overlap. For measuring.
    pub fn wait(&mut self) {
        for _ in 0..2 {
            let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
            self.read_times();
        }
    }

    /// Runs a custom shader once and keeps the result as an image.
    pub fn bake(&mut self, shader: ShaderId, params: &Params, w: u32, h: u32) -> ImageId {
        let texture = self.gpu.texture("baked", w, h, PICTURE, TARGET);
        let (mut scene, mut text) = (Scene::default(), TextSystem::new(false));
        scene.begin(w, h, 1.0);
        crate::scene::Painter::new(&mut scene, &mut text).shader(
            shader,
            rect(0.0, 0.0, w as f32, h as f32),
            Default::default(),
            params,
        );
        // Baking borrows the frame's buffers and atlases, so put the window's own back afterwards.
        let picture = self.picture.take();
        let atlases = (self.masks.take(), self.colors.take(), self.mask_tex.take(), self.color_tex.take());
        self.render(&mut scene, &mut text, 0.0, &texture, Output::DisplayP3);
        (self.masks, self.colors, self.mask_tex, self.color_tex) = atlases;
        (self.picture, self.base) = (picture, None);
        self.gpu.store(texture)
    }

    /// Draws the scene and reads it back as sRGB, eight bits per channel.
    pub fn capture(
        &mut self,
        scene: &mut Scene,
        text: &mut TextSystem,
        time: f32,
    ) -> Result<image::RgbaImage, GpuError> {
        let [w, h] = scene.size;
        let texture = self.gpu.texture("capture", w, h, PICTURE, TARGET);
        self.render(scene, text, time, &texture, Output::Srgb);
        let stride = (w * 4).next_multiple_of(256);
        let size = stride as u64 * h as u64;
        let buffer = make_buffer(&self.gpu.device, "read", size, wgpu::BufferUsages::MAP_READ);
        let mut enc = self.gpu.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None },
            },
            texture.size(),
        );
        self.gpu.queue.submit([enc.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.gpu.device.poll(wgpu::PollType::wait_indefinitely()).map_err(oops)?;
        let data = buffer.slice(..).get_mapped_range().map_err(oops)?;
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in data.chunks_exact(stride as usize) {
            out.extend_from_slice(&row[..(w * 4) as usize]);
        }
        image::RgbaImage::from_raw(w, h, out).ok_or_else(|| oops("size"))
    }

    /// Bytes held by targets, for the curious.
    pub fn target_bytes(&self) -> u64 {
        let bytes = |t: &Target| t.texture.width() as u64 * t.texture.height() as u64 * 4;
        let fine: u64 = self.kept.iter().map(|k| bytes(&k.target) * 2).sum();
        self.pool.iter().chain(&self.picture).map(bytes).sum::<u64>() + fine
    }
}

fn params_bind(gpu: &Gpu, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
    let size = std::num::NonZeroU64::new(PARAM_SLOT);
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("params"),
        layout: &gpu.params_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: Res::Buffer(wgpu::BufferBinding { buffer, offset: 0, size }),
        }],
    })
}

/// The complete WGSL of every pipeline, for checking that all of it translates to other systems.
pub fn shader_sources(custom: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut out = vec![("ui".into(), format!("{COMMON}{UI}")), ("post".into(), POST.into())];
    out.extend(custom.iter().map(|(name, s)| (name.to_string(), format!("{COMMON}{CUSTOM}{s}"))));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detail_follows_the_time_there_is() {
        let mut g = Governor::default();
        let mut times = vec![2.0; 24];
        assert_eq!(g.step(&times, 8.3), 1.0);
        times.extend([6.0; 24]);
        assert!(g.step(&times, 8.3) < 1.0);
        for _ in 0..10 {
            times.extend([1.0; 24]);
            g.step(&times, 8.3);
        }
        assert_eq!(g.step(&times, 8.3), 1.0);
    }
}
