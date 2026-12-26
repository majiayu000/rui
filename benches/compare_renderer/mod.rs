//! The renderer the comparison cases draw with: Metal, or with the `wgpu` feature and
//! `RUI_COMPARE_BACKEND=wgpu`, RUI's wgpu backend (on Metal underneath on macOS, on
//! Vulkan on Linux). `RUI_COMPARE_BACKEND=cpu` draws with the prototype in `cpu`,
//! which needs no GPU, nor any renderer feature.
pub mod cpu;

use cpu::CpuRenderer;
use rui::Size;
#[cfg(all(target_os = "macos", feature = "metal"))]
use rui::renderer::RendererResourceLimits;
#[cfg(all(target_os = "macos", feature = "metal"))]
use rui::renderer::metal::{MetalRenderer, PendingMetalRenderer};
#[cfg(feature = "wgpu")]
use rui::renderer::wgpu::WgpuRenderer;
use rui::renderer::{RendererError, Scene};
#[cfg(feature = "wgpu")]
use std::collections::VecDeque;

/// Frames submitted and not yet finished before the next one waits, as
/// `MetalRenderer::render_offscreen` allows.
#[cfg(feature = "wgpu")]
const MAX_FRAMES_IN_FLIGHT: usize = 3;

#[cfg(not(all(target_os = "macos", feature = "metal")))]
const NO_METAL: &str = "this build has no Metal: set RUI_COMPARE_BACKEND to wgpu or cpu";

/// The renderer every case draws with, picked by `RUI_COMPARE_BACKEND`.
#[allow(clippy::large_enum_variant)] // one per process
pub enum BenchRenderer {
    #[cfg(all(target_os = "macos", feature = "metal"))]
    Metal(MetalRenderer),
    #[cfg(feature = "wgpu")]
    Wgpu {
        renderer: WgpuRenderer,
        /// One offscreen texture per size drawn, so the resize cases, which
        /// alternate two widths, allocate none after warmup, as Metal does.
        textures: Vec<wgpu::Texture>,
        /// A submission right after each frame still in flight, oldest first.
        /// Submissions finish in order, so each one finishing means its frame did.
        in_flight: VecDeque<wgpu::SubmissionIndex>,
        serial: bool,
    },
    Cpu(CpuRenderer),
}

/// A renderer being created on another thread.
pub enum PendingBenchRenderer {
    #[cfg(all(target_os = "macos", feature = "metal"))]
    Metal(PendingMetalRenderer),
    #[cfg(feature = "wgpu")]
    Wgpu(std::thread::JoinHandle<Result<WgpuRenderer, RendererError>>),
    Cpu,
}

impl PendingBenchRenderer {
    pub fn wait(self) -> Result<BenchRenderer, Box<dyn std::error::Error>> {
        Ok(match self {
            #[cfg(all(target_os = "macos", feature = "metal"))]
            Self::Metal(pending) => BenchRenderer::Metal(pending.wait()?),
            #[cfg(feature = "wgpu")]
            Self::Wgpu(handle) => BenchRenderer::wgpu(
                handle
                    .join()
                    .map_err(|_| "wgpu renderer thread panicked")??,
            ),
            Self::Cpu => BenchRenderer::Cpu(CpuRenderer::new()),
        })
    }
}

#[derive(PartialEq)]
enum Backend {
    Metal,
    Wgpu,
    Cpu,
}

fn requested() -> Result<Backend, Box<dyn std::error::Error>> {
    match std::env::var("RUI_COMPARE_BACKEND").as_deref() {
        Err(_) | Ok("metal") => Ok(Backend::Metal),
        Ok("wgpu") if cfg!(feature = "wgpu") => Ok(Backend::Wgpu),
        Ok("wgpu") => Err("RUI_COMPARE_BACKEND=wgpu needs `--features wgpu`".into()),
        Ok("cpu") => Ok(Backend::Cpu),
        Ok(other) => {
            Err(format!("RUI_COMPARE_BACKEND must be metal, wgpu or cpu, not {other}").into())
        }
    }
}

#[cfg(feature = "wgpu")]
impl Drop for BenchRenderer {
    /// Lets the frames in flight finish first, so dropping the device does not time
    /// out waiting for them, as it does under valgrind.
    fn drop(&mut self) {
        #[allow(irrefutable_let_patterns)] // wgpu is the only backend off macOS
        if let Self::Wgpu { renderer, .. } = self {
            let _ = renderer.device().poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
        }
    }
}

impl BenchRenderer {
    pub fn new() -> Result<Self, Box<dyn std::error::Error>> {
        match requested()? {
            #[cfg(feature = "wgpu")]
            Backend::Wgpu => Ok(Self::wgpu(WgpuRenderer::new()?)),
            Backend::Cpu => Ok(Self::Cpu(CpuRenderer::new())),
            _ => Self::metal(),
        }
    }

    #[cfg(feature = "wgpu")]
    fn wgpu(renderer: WgpuRenderer) -> Self {
        #[cfg(target_os = "linux")]
        {
            let device = renderer.diagnostics().device;
            eprintln!(
                "compare_frame backend={} device={:?}",
                device.backend, device.device_name
            );
        }
        Self::Wgpu {
            renderer,
            textures: Vec::new(),
            in_flight: VecDeque::new(),
            serial: std::env::var("COMPARE_WGPU_SERIAL").as_deref() == Ok("1"),
        }
    }

    pub fn spawn() -> Result<PendingBenchRenderer, Box<dyn std::error::Error>> {
        let backend = requested()?;
        if backend == Backend::Cpu {
            return Ok(PendingBenchRenderer::Cpu);
        }
        #[cfg(feature = "wgpu")]
        if backend == Backend::Wgpu {
            return Ok(PendingBenchRenderer::Wgpu(std::thread::spawn(
                WgpuRenderer::new,
            )));
        }
        #[cfg(all(target_os = "macos", feature = "metal"))]
        return Ok(PendingBenchRenderer::Metal(MetalRenderer::spawn(
            RendererResourceLimits::default(),
        )));
        #[cfg(not(all(target_os = "macos", feature = "metal")))]
        Err(NO_METAL.into())
    }

    pub fn metal() -> Result<Self, Box<dyn std::error::Error>> {
        #[cfg(all(target_os = "macos", feature = "metal"))]
        return Ok(Self::Metal(MetalRenderer::new()?));
        #[cfg(not(all(target_os = "macos", feature = "metal")))]
        Err(NO_METAL.into())
    }

    pub fn render_offscreen(
        &mut self,
        scene: &Scene,
        viewport: Size,
        scale_factor: f32,
    ) -> Result<(), RendererError> {
        match self {
            #[cfg(all(target_os = "macos", feature = "metal"))]
            Self::Metal(renderer) => renderer.render_offscreen(scene, viewport, scale_factor),
            Self::Cpu(renderer) => renderer.render(scene, viewport, scale_factor),
            #[cfg(feature = "wgpu")]
            Self::Wgpu {
                renderer,
                textures,
                in_flight,
                serial,
            } => {
                let (width, height) = (
                    (viewport.width * scale_factor).round() as u32,
                    (viewport.height * scale_factor).round() as u32,
                );
                // Wait for the oldest frame only, as Metal does, so the other two
                // keep running while this one is prepared.
                while in_flight.len() >= MAX_FRAMES_IN_FLIGHT {
                    let oldest = in_flight.pop_front();
                    renderer
                        .device()
                        .poll(wgpu::PollType::Wait {
                            submission_index: oldest,
                            timeout: None,
                        })
                        .map_err(|err| RendererError::render_failed(err.to_string()))?;
                }
                let kept = textures
                    .iter()
                    .find(|t| t.width() == width && t.height() == height)
                    .cloned();
                let target = match kept {
                    Some(target) => target,
                    None => {
                        let target = renderer.device().create_texture(&wgpu::TextureDescriptor {
                            label: Some("compare_frame target"),
                            size: wgpu::Extent3d {
                                width,
                                height,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: rui::renderer::wgpu::TARGET_FORMAT,
                            usage: if std::env::var_os("RUI_COMPARE_PNG").is_some() {
                                wgpu::TextureUsages::RENDER_ATTACHMENT
                                    | wgpu::TextureUsages::COPY_SRC
                            } else {
                                wgpu::TextureUsages::RENDER_ATTACHMENT
                            },
                            view_formats: &[],
                        });
                        textures.push(target.clone());
                        target
                    }
                };
                renderer.render(scene, &target, viewport)?;
                if !*serial {
                    // In the pipelined mode, bound in-flight work with a submission
                    // that finishes immediately after the frame.
                    in_flight.push_back(renderer.queue().submit([]));
                }
                Ok(())
            }
        }
    }

    pub fn is_serial_wgpu(&self) -> bool {
        match self {
            #[cfg(all(target_os = "macos", feature = "metal"))]
            Self::Metal(_) => false,
            #[cfg(feature = "wgpu")]
            Self::Wgpu { serial, .. } => *serial,
            Self::Cpu(_) => false,
        }
    }

    /// The share of its buffer the CPU prototype redrew last; `None` on a GPU.
    pub fn redrawn_percent(&self) -> Option<f64> {
        match self {
            Self::Cpu(renderer) => Some(renderer.redrawn_percent()),
            #[allow(unreachable_patterns)] // without a GPU backend
            _ => None,
        }
    }

    /// With one frame in flight, waiting for the queue needs no synthetic submission.
    pub fn wait_for_serial_frame(&self) -> Result<(), RendererError> {
        #[cfg(feature = "wgpu")]
        if let Self::Wgpu {
            renderer,
            serial: true,
            ..
        } = self
        {
            renderer
                .device()
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|err| RendererError::render_failed(err.to_string()))?;
        }
        Ok(())
    }

    /// Read the queued frame itself on wgpu. Only fixed-size fixtures save PNGs.
    pub fn last_frame_pixels(
        &mut self,
        scene: &Scene,
        viewport: Size,
        scale_factor: f32,
    ) -> Result<Vec<u8>, RendererError> {
        #[cfg(feature = "wgpu")]
        if let Self::Wgpu {
            renderer, textures, ..
        } = self
        {
            let [target] = textures.as_slice() else {
                return Err(RendererError::render_failed(
                    "expected one offscreen target",
                ));
            };
            return renderer.read_rgba(target);
        }
        let mut pixels = self.capture_frame_pixels_at_scale(scene, viewport, scale_factor)?;
        // The other backends redraw the fixture for viewing, with an opaque background.
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(pixels)
    }

    pub fn capture_frame_pixels_at_scale(
        &mut self,
        scene: &Scene,
        viewport: Size,
        scale_factor: f32,
    ) -> Result<Vec<u8>, RendererError> {
        match self {
            #[cfg(all(target_os = "macos", feature = "metal"))]
            Self::Metal(renderer) => {
                renderer.capture_frame_pixels_at_scale(scene, viewport, scale_factor)
            }
            #[cfg(feature = "wgpu")]
            Self::Wgpu { renderer, .. } => {
                renderer.capture_frame_pixels_at_scale(scene, viewport, scale_factor)
            }
            Self::Cpu(renderer) => {
                renderer.render(scene, viewport, scale_factor)?;
                Ok(renderer.pixels().to_vec())
            }
        }
    }

    /// Whether each frame commits exactly one command buffer, as Metal's does.
    #[cfg(all(target_os = "macos", any(feature = "metal", feature = "wgpu")))]
    pub fn one_buffer_per_frame(&self) -> bool {
        #[cfg(feature = "metal")]
        return matches!(self, Self::Metal(_));
        #[cfg(not(feature = "metal"))]
        false
    }

    /// Draw calls and instances of the last frame.
    pub fn last_frame_stats(&self) -> (u32, u32) {
        match self {
            #[cfg(all(target_os = "macos", feature = "metal"))]
            Self::Metal(renderer) => {
                let stats = renderer.last_frame_stats();
                (stats.draw_calls, stats.instances)
            }
            #[cfg(feature = "wgpu")]
            Self::Wgpu { renderer, .. } => {
                let stats = renderer.last_frame_stats();
                (stats.draw_calls, stats.instances)
            }
            Self::Cpu(renderer) => renderer.last_frame_stats(),
        }
    }
}
