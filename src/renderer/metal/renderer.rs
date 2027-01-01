//! Metal renderer implementation

use super::batch::{BufferLayout, InstancePool, bind_vertex_value, write_slice};
use super::capture::{create_capture_texture, new_texture, read_texture_rgba, texture_extent};
use super::glyph::GlyphPages;
use super::retained::{RetainedPipelines, RetainedTarget};
use super::shader_cache::ShaderLibrary;
use super::{CommandBuffer, Device, Drawable, PipelineState, Texture};
use crate::core::geometry::{Bounds, Size};
use crate::renderer::plan::{Draw, FrameData, FramePlanner, ScissorRect, clear_linear};
use crate::renderer::{
    Renderer, RendererDeviceDiagnostics, RendererDiagnostics, RendererError,
    RendererPrimitiveSupport, RendererResourceError, RendererResourceKind, RendererResourceLimits,
    RendererTelemetryRecorder, Scene,
};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::*;
use objc2_quartz_core::CAMetalDrawable;

mod encoding;
#[cfg(test)]
mod glyph_tests;
mod offscreen;
mod resources;

/// Offscreen frames the GPU may be behind by, as a window's drawables allow.
const MAX_OFFSCREEN_FRAMES_IN_FLIGHT: usize = 3;

/// Steps, in pixels, the kept offscreen texture grows by.
const OFFSCREEN_GROWTH: usize = 256;

/// Pixel format of every render target: drawables, captures and offscreen
/// textures. Blending happens in linear light and stores sRGB-encoded bytes.
pub(crate) const TARGET_PIXEL_FORMAT: MTLPixelFormat = MTLPixelFormat::BGRA8Unorm_sRGB;

/// Uniform data passed to shaders
#[repr(C)]
#[derive(Clone, Copy)]
struct Uniforms {
    viewport_size: [f32; 2],
    drawable_size: [f32; 2],
}

/// What the last rendered frame asked of the GPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MetalFrameStats {
    /// Draw calls encoded.
    pub draw_calls: u32,
    /// Instances those draws drew.
    pub instances: u32,
    /// Device pixels drawn again: the whole target, or the damage of a
    /// retained frame.
    pub redrawn_pixels: u64,
}

/// A frame drawn into a [`RetainedTarget`] and copied to `copy_to`.
struct RetainedCopy<'a> {
    /// What to draw again, in logical pixels; `None` draws everything.
    damage: Option<Bounds>,
    copy_to: &'a Texture,
}

impl From<ScissorRect> for MTLScissorRect {
    fn from(rect: ScissorRect) -> Self {
        Self {
            x: rect.x as usize,
            y: rect.y as usize,
            width: rect.width as usize,
            height: rect.height as usize,
        }
    }
}

/// A [`MetalRenderer`] being created on another thread; see
/// [`MetalRenderer::spawn`].
pub struct PendingMetalRenderer {
    creation: Result<std::thread::JoinHandle<Result<MetalRenderer, RendererError>>, RendererError>,
}

impl PendingMetalRenderer {
    /// Waits for the renderer, or for the error that stopped its creation.
    pub fn wait(self) -> Result<MetalRenderer, RendererError> {
        self.creation?.join().unwrap_or_else(|_| {
            Err(RendererError::render_failed(
                "creating the Metal renderer panicked",
            ))
        })
    }
}

/// Metal-based renderer
pub struct MetalRenderer {
    device: Retained<Device>,
    command_queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
    sprite_pipeline: Retained<PipelineState>,
    /// Glyphs and aligned plain quads inside their clips: see `simple_fragment`.
    simple_pipeline: Retained<PipelineState>,
    /// Draws of nothing but paths.
    path_pipeline: Retained<PipelineState>,
    image_pipeline: Retained<PipelineState>,
    retained_pipelines: RetainedPipelines,
    sampler: Retained<ProtocolObject<dyn MTLSamplerState>>,
    /// Bound for sprite draws that sample no atlas page.
    empty_page: Retained<Texture>,
    /// Bound for sprite draws that sample no color atlas page.
    empty_color_page: Retained<Texture>,
    /// Glyph, image and path caches, and the image textures uploaded for them.
    planner: FramePlanner<Retained<Texture>>,
    glyph_pages: GlyphPages,
    color_pages: GlyphPages,
    offscreen_target: Option<Retained<Texture>>,
    frame: FrameData<Retained<Texture>>,
    instances: InstancePool,
    /// Command buffers the GPU has not finished, with the frame each drew.
    frames_in_flight: Vec<(u64, Retained<CommandBuffer>)>,
    frame_stats: MetalFrameStats,
    /// GPU time of the last frame that waited for completion.
    gpu_time: Option<std::time::Duration>,
    /// Time what the profiler shows: GPU time of frames found finished, and
    /// the wait for a presented frame's commands to be scheduled.
    profiling: bool,
    completed_gpu_time: Option<std::time::Duration>,
    scheduled_wait: Option<std::time::Duration>,
}

/// The shader library `name` from `source`, defining every function in `functions`.
fn load_library(
    device: &Device,
    name: &str,
    source: &str,
    functions: &[&str],
) -> Result<ShaderLibrary, RendererError> {
    ShaderLibrary::load(device, name, &with_color(source), functions).map_err(|err| {
        RendererError::render_failed(format!("failed to compile {name} shader: {err}"))
    })
}

/// A pipeline drawing into the target format with source-over blending, from
/// `library`, and its descriptor for the shader cache.
fn pipeline_from(
    device: &Device,
    library: &ShaderLibrary,
    vertex: &str,
    fragment: &str,
) -> Result<
    (
        Retained<PipelineState>,
        Retained<MTLRenderPipelineDescriptor>,
    ),
    RendererError,
> {
    let function = |name: &str| {
        library
            .function(name)
            .map_err(|err| RendererError::render_failed(format!("missing {name} shader: {err}")))
    };
    let desc = MTLRenderPipelineDescriptor::new();
    let (vertex_function, fragment_function) = (function(vertex)?, function(fragment)?);
    desc.setVertexFunction(Some(&vertex_function));
    desc.setFragmentFunction(Some(&fragment_function));
    // SAFETY: attachment 0 is within the attachments Metal supports.
    let color = unsafe { desc.colorAttachments().objectAtIndexedSubscript(0) };
    color.setPixelFormat(TARGET_PIXEL_FORMAT);
    color.setBlendingEnabled(true);
    color.setSourceRGBBlendFactor(MTLBlendFactor::SourceAlpha);
    color.setDestinationRGBBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    color.setSourceAlphaBlendFactor(MTLBlendFactor::One);
    color.setDestinationAlphaBlendFactor(MTLBlendFactor::OneMinusSourceAlpha);
    let pipeline = library.pipeline(device, &desc).map_err(|err| {
        RendererError::render_failed(format!("failed to create {fragment} pipeline: {err}"))
    })?;
    Ok((pipeline, desc))
}

/// The blended pipelines `(vertex, fragment)` of the shader library `name`,
/// and how it was loaded for the `RUI_PROFILE` line.
fn blended_pipelines<const N: usize>(
    device: &Device,
    name: &str,
    source: &str,
    pipelines: [(&str, &str); N],
) -> Result<([Retained<PipelineState>; N], String), RendererError> {
    let mut functions: Vec<&str> = Vec::with_capacity(N * 2);
    for (vertex, fragment) in pipelines {
        for function in [vertex, fragment] {
            if !functions.contains(&function) {
                functions.push(function);
            }
        }
    }
    let library = load_library(device, name, source, &functions)?;
    let started = std::time::Instant::now();
    let mut states = Vec::with_capacity(N);
    let mut descs = Vec::with_capacity(N);
    for (vertex, fragment) in pipelines {
        let (state, desc) = pipeline_from(device, &library, vertex, fragment)?;
        states.push(state);
        descs.push(desc);
    }
    let elapsed = started.elapsed();
    let descs: Vec<&MTLRenderPipelineDescriptor> = descs.iter().map(|desc| &**desc).collect();
    library.store(device, &descs);
    let states = states
        .try_into()
        .unwrap_or_else(|_| unreachable!("one pipeline per entry"));
    Ok((states, library.report(elapsed)))
}

/// The GPU to draw with. `MTLCreateSystemDefaultDevice` picks the GPU of the
/// main display, which took 35-60 ms in a fresh process, against 13-30 ms to
/// list the devices. With one GPU, as on Apple silicon, there is no choice to make.
fn default_device() -> Option<Retained<Device>> {
    let devices = MTLCopyAllDevices();
    if devices.count() == 1 {
        devices.firstObject()
    } else {
        MTLCreateSystemDefaultDevice()
    }
}

// SAFETY: Metal devices, queues, pipelines, samplers, textures and buffers may
// be used from any thread, and a command buffer here is only touched by the
// renderer that owns it, so moving the renderer to another thread is sound.
unsafe impl Send for MetalRenderer {}

impl MetalRenderer {
    pub fn new() -> Result<Self, RendererError> {
        Self::with_resource_limits(RendererResourceLimits::default())
    }

    /// Starts creating a renderer on another thread and returns at once, so the
    /// caller can load fonts and lay out its first frame meanwhile. Opening the
    /// Metal device and building pipelines is most of what a renderer costs to
    /// create.
    pub fn spawn(limits: RendererResourceLimits) -> PendingMetalRenderer {
        let creation = std::thread::Builder::new()
            .name(String::from("rui-renderer-init"))
            .spawn(move || Self::with_resource_limits(limits))
            .map_err(|err| {
                RendererError::render_failed(format!(
                    "failed to start the renderer creation thread: {err}"
                ))
            });
        PendingMetalRenderer { creation }
    }

    pub fn with_resource_limits(limits: RendererResourceLimits) -> Result<Self, RendererError> {
        let started = std::time::Instant::now();
        let device = default_device()
            .ok_or_else(|| RendererError::backend_unavailable("Metal device is unavailable"))?;
        let command_queue = device.newCommandQueue().ok_or_else(|| {
            RendererError::backend_unavailable("Metal command queue is unavailable")
        })?;
        let device_time = started.elapsed();

        // The shaders load at the same time: compiled from source on a first
        // launch, each takes tens of milliseconds.
        let (sprite, image, retained) = std::thread::scope(|scope| {
            let retained = scope.spawn(|| RetainedPipelines::new(&device));
            let sprite = scope.spawn(|| {
                blended_pipelines(
                    &device,
                    "sprite",
                    super::shaders::SPRITE_SHADER,
                    [
                        ("sprite_vertex", "sprite_fragment"),
                        ("sprite_vertex", "simple_fragment"),
                        ("sprite_vertex", "path_fragment"),
                    ],
                )
            });
            let image = blended_pipelines(
                &device,
                "image",
                super::shaders::IMAGE_SHADER,
                [("image_vertex", "image_fragment")],
            );
            let sprite = sprite.join().unwrap_or_else(|_| {
                Err(RendererError::render_failed(
                    "compiling the sprite shader panicked",
                ))
            });
            let retained = retained.join().unwrap_or_else(|_| {
                Err(RendererError::render_failed(
                    "compiling the copy shader panicked",
                ))
            });
            (sprite, image, retained)
        });
        let (
            ([sprite_pipeline, simple_pipeline, path_pipeline], sprite),
            ([image_pipeline], image),
            (retained_pipelines, retained),
        ) = (sprite?, image?, retained?);
        let shaders_time = started.elapsed() - device_time;

        // Sampler for images/text
        let sampler_desc = MTLSamplerDescriptor::new();
        sampler_desc.setMinFilter(MTLSamplerMinMagFilter::Linear);
        sampler_desc.setMagFilter(MTLSamplerMinMagFilter::Linear);
        sampler_desc.setSAddressMode(MTLSamplerAddressMode::ClampToEdge);
        sampler_desc.setTAddressMode(MTLSamplerAddressMode::ClampToEdge);
        let sampler = device
            .newSamplerStateWithDescriptor(&sampler_desc)
            .ok_or_else(|| RendererError::render_failed("failed to create the sampler"))?;

        let empty =
            |format| new_texture(&device, format, (1, 1), None, MTLTextureUsage::ShaderRead);
        let empty_page = empty(MTLPixelFormat::R8Unorm);
        let empty_color_page = empty(MTLPixelFormat::RGBA8Unorm_sRGB);

        let renderer = Self {
            device,
            command_queue,
            sprite_pipeline,
            simple_pipeline,
            path_pipeline,
            image_pipeline,
            retained_pipelines,
            sampler,
            empty_page,
            empty_color_page,
            planner: FramePlanner::new(&limits),
            offscreen_target: None,
            glyph_pages: GlyphPages::coverage(),
            color_pages: GlyphPages::color(),
            frame: FrameData::default(),
            instances: InstancePool::default(),
            frames_in_flight: Vec::new(),
            frame_stats: MetalFrameStats::default(),
            gpu_time: None,
            profiling: false,
            completed_gpu_time: None,
            scheduled_wait: None,
        };
        if RendererTelemetryRecorder::enabled_from_env().is_some() {
            let ms = |time: std::time::Duration| time.as_secs_f64() * 1e3;
            let total = started.elapsed();
            eprintln!(
                "rui renderer_init device_ms={:.1} shaders_ms={:.1} {sprite} {image} {retained} resources_ms={:.1} total_ms={:.1}",
                ms(device_time),
                ms(shaders_time),
                ms(total - device_time - shaders_time),
                ms(total)
            );
        }
        Ok(renderer)
    }

    /// Get the Metal device
    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn diagnostics(&self) -> RendererDiagnostics {
        <Self as Renderer>::diagnostics(self)
    }

    /// Draw calls and instances of the last frame rendered.
    pub fn last_frame_stats(&self) -> MetalFrameStats {
        self.frame_stats
    }

    /// GPU time of the last frame, when it waited for the GPU (captures).
    pub fn last_gpu_time(&self) -> Option<std::time::Duration> {
        self.gpu_time
    }

    /// Whether to time frames for [`Self::completed_gpu_time`] and
    /// [`Self::scheduled_wait`]. Off by default.
    pub fn set_profiling(&mut self, on: bool) {
        self.profiling = on;
        if !on {
            self.completed_gpu_time = None;
            self.scheduled_wait = None;
        }
    }

    /// GPU time of the latest frame the GPU finished, while
    /// [`Self::set_profiling`] is on. Frames are found finished when a later
    /// one begins, so this is a frame or more behind.
    pub fn completed_gpu_time(&self) -> Option<std::time::Duration> {
        self.completed_gpu_time
    }

    /// How long the last presented frame waited for its commands to be
    /// scheduled before presenting, while [`Self::set_profiling`] is on.
    pub fn scheduled_wait(&self) -> Option<std::time::Duration> {
        self.scheduled_wait
    }

    /// How many paths are drawn from the atlas.
    #[cfg(test)]
    pub(super) fn placed_path_sprites(&self) -> usize {
        self.planner.placed_path_sprites()
    }

    /// Has the next text drawn empty the glyph atlas, as a font loading does.
    #[cfg(test)]
    pub(super) fn fonts_changed(&mut self) {
        self.planner.text_cache.fonts_changed();
    }

    /// The kept offscreen texture.
    #[cfg(test)]
    pub(super) fn offscreen_target(&self) -> Option<Retained<Texture>> {
        self.offscreen_target.clone()
    }

    /// Plan draws in scene order rather than overlap order.
    #[cfg(test)]
    pub(super) fn set_scene_order(&mut self, scene_order: bool) {
        self.frame.plan.scene_order = scene_order;
    }

    /// Render a scene to a drawable through the window's `target`, drawing
    /// again only what changed since the frame the target shows.
    pub fn render_retained(
        &mut self,
        scene: &Scene,
        target: &mut RetainedTarget,
        drawable: &Drawable,
        viewport_size: Size,
    ) -> Result<(), RendererError> {
        let output = drawable.texture();
        self.render_retained_to(
            scene,
            target,
            &output,
            (output.width(), output.height()),
            viewport_size,
            Some(drawable),
            false,
        )
    }

    /// Draws through `target` and copies the frame to the top left `extent`
    /// device pixels of `output`; the target is that size.
    #[allow(clippy::too_many_arguments)]
    fn render_retained_to(
        &mut self,
        scene: &Scene,
        target: &mut RetainedTarget,
        output: &Texture,
        extent: (usize, usize),
        viewport_size: Size,
        present_drawable: Option<&Drawable>,
        wait_until_completed: bool,
    ) -> Result<(), RendererError> {
        let font_generation = crate::renderer::system_fonts::system_font_generation();
        let (texture, damage) = target.prepare(
            &self.device,
            scene,
            extent.0,
            extent.1,
            viewport_size,
            font_generation,
        );
        self.render_to_texture(
            scene,
            &texture,
            extent,
            viewport_size,
            present_drawable,
            wait_until_completed,
            Some(RetainedCopy {
                damage,
                copy_to: output,
            }),
        )?;
        target.drew(scene, viewport_size, font_generation);
        Ok(())
    }

    /// Render a scene to a drawable
    pub fn render(
        &mut self,
        scene: &Scene,
        drawable: &Drawable,
        viewport_size: Size,
    ) -> Result<(), RendererError> {
        let texture = drawable.texture();
        self.render_to_texture(
            scene,
            &texture,
            (texture.width(), texture.height()),
            viewport_size,
            Some(drawable),
            false,
            None,
        )
    }

    /// Draws `scene` into the top left `extent` device pixels of `texture`.
    #[allow(clippy::too_many_arguments)]
    fn render_to_texture(
        &mut self,
        scene: &Scene,
        texture: &Texture,
        extent: (usize, usize),
        viewport_size: Size,
        present_drawable: Option<&Drawable>,
        wait_until_completed: bool,
        retained: Option<RetainedCopy<'_>>,
    ) -> Result<(), RendererError> {
        RendererPrimitiveSupport::metal().validate_scene(scene)?;

        // Atlas pages only finished frames drew from may be evicted.
        let time_completed = self.profiling;
        let mut completed_gpu_time = None;
        self.frames_in_flight.retain(|(_, command_buffer)| {
            let status = command_buffer.status();
            if time_completed && status == MTLCommandBufferStatus::Completed {
                // Oldest first, so the newest finished frame is kept.
                completed_gpu_time = Some(gpu_time(command_buffer));
            }
            !matches!(
                status,
                MTLCommandBufferStatus::Completed | MTLCommandBufferStatus::Error
            )
        });
        if completed_gpu_time.is_some() {
            self.completed_gpu_time = completed_gpu_time;
        }
        let oldest_in_flight = self.frames_in_flight.iter().map(|(frame, _)| *frame).min();
        self.planner.begin_frame(oldest_in_flight)?;
        self.frame_stats = MetalFrameStats::default();
        self.gpu_time = None;

        let drawable_size = Size::new(extent.0 as f32, extent.1 as f32);

        let mut frame = std::mem::take(&mut self.frame);
        let damage = retained.as_ref().and_then(|retained| retained.damage);
        let built = self.planner.build(
            &mut frame,
            scene,
            (extent.0 as u64, extent.1 as u64),
            viewport_size,
            damage,
            &*self.device,
        );
        let result = built.and_then(|()| {
            self.encode_frame(
                &mut frame,
                texture,
                drawable_size,
                viewport_size,
                present_drawable,
                wait_until_completed,
                retained.as_ref(),
            )
        });
        self.frame = frame;
        result
    }
}

/// Shader source with the shared color helpers in front.
fn with_color(source: &str) -> String {
    [super::shaders::COLOR_SHADER, source].concat()
}

impl Renderer for MetalRenderer {
    type Target = Drawable;

    fn render(
        &mut self,
        scene: &Scene,
        target: &Self::Target,
        viewport_size: Size,
    ) -> Result<(), RendererError> {
        MetalRenderer::render(self, scene, target, viewport_size)
    }

    fn diagnostics(&self) -> RendererDiagnostics {
        RendererDiagnostics::new(
            RendererDeviceDiagnostics {
                backend: String::from("metal"),
                device_name: self.device.name().to_string(),
                is_headless: self.device.isHeadless(),
                unified_memory: Some(self.device.hasUnifiedMemory()),
                recommended_max_working_set_size: Some(self.device.recommendedMaxWorkingSetSize()),
            },
            vec![
                self.planner.textures.stats(),
                self.planner.image_cache.stats(),
                self.planner.text_cache.resource_stats(),
            ],
        )
        .with_unsupported_primitives(RendererPrimitiveSupport::metal().unsupported_primitives())
        .with_unknown_font_families(self.planner.text_cache.unknown_font_families().to_vec())
    }
}

/// `GPUEndTime - GPUStartTime` of a completed command buffer.
fn gpu_time(command_buffer: &CommandBuffer) -> std::time::Duration {
    let (start, end) = (command_buffer.GPUStartTime(), command_buffer.GPUEndTime());
    std::time::Duration::from_secs_f64((end - start).max(0.0))
}
