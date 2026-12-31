//! Path data on its way into the path buffer: kept staging memory, refused
//! frames and lost devices.

use super::WgpuRenderer;
use super::tests::renderers;
use crate::core::color::Rgba;
use crate::core::geometry::{Bounds, Edges, Size};
use crate::core::style::Corners;
use crate::renderer::metal::tests::{HEIGHT, WIDTH};
use crate::renderer::{PathVertex, Primitive, Scene};

/// Wavy strokes, tens of thousands of tiles once there are enough of them.
fn wavy_strokes(strokes: usize, phase: f32) -> Scene {
    let mut scene = Scene::new();
    for stroke in 0..strokes {
        let vertices: std::sync::Arc<[PathVertex]> = (0..260)
            .map(|at| {
                let turn = at as f32 * 0.37 + stroke as f32 + phase;
                let x = (at as f32 * 7.3 + stroke as f32) % WIDTH;
                PathVertex::new(x, HEIGHT * (0.5 + 0.48 * turn.sin()))
            })
            .collect();
        scene.insert(Primitive::Path {
            vertices,
            offset: crate::core::geometry::Point::ZERO,
            color: Rgba::new(0.1, 0.4, 0.8, 0.05),
            stroke_width: Some(1.0),
        });
    }
    scene
}

#[test]
fn large_path_uploads_through_kept_staging_match_a_fresh_renderer() {
    let Some((_, mut renderer)) = renderers() else {
        return;
    };
    let viewport = Size::new(WIDTH, HEIGHT);
    // Large frames in a row, a small one, larger again, then many small ones.
    let strokes = [60, 60, 60, 2, 60, 60, 160, 160, 60, 60];
    let mut kept = Vec::new();
    for (frame, strokes) in strokes.into_iter().enumerate() {
        let scene = wavy_strokes(strokes, frame as f32);
        let actual = renderer
            .capture_frame_pixels(&scene, viewport)
            .expect("kept renderer");
        let fresh = WgpuRenderer::new()
            .expect("fresh renderer")
            .capture_frame_pixels(&scene, viewport)
            .expect("fresh capture");
        assert!(actual == fresh, "frame {frame}");
        kept.push(renderer.path_staging.chunk());
    }
    assert_eq!(kept[0], 0, "one large frame keeps nothing");
    assert!(kept[1] > super::FRAME_UPLOAD_CHUNK_BYTES);
    assert!(kept[7] > kept[1], "grown for the larger frames");
    for _ in 0..32 {
        renderer
            .capture_frame_pixels(&wavy_strokes(1, 0.0), viewport)
            .expect("small frame");
    }
    assert_eq!(renderer.path_staging.chunk(), 0, "given back");
}

/// A frame of paths: a new one every frame, then `kept` ones of about
/// `vertices` vertices, which are gathered in the kept path data.
fn turning_and_kept_paths(
    kept: &[std::sync::Arc<[PathVertex]>],
    vertices: usize,
    frame: usize,
) -> Scene {
    let mut scene = Scene::new();
    let turning = ring(60.0 + frame as f32, 110.0, vertices / 2);
    for (index, vertices) in std::iter::once(&turning).chain(kept).enumerate() {
        scene.insert(Primitive::Path {
            vertices: vertices.clone(),
            offset: Default::default(),
            color: Rgba::new(0.9, 0.1 * index as f32, 0.4, 0.8),
            stroke_width: None,
        });
    }
    scene
}

/// A jagged ring too large for the atlas.
fn ring(center: f32, radius: f32, vertices: usize) -> std::sync::Arc<[PathVertex]> {
    (0..vertices)
        .map(|at| {
            let angle = at as f32 / vertices as f32 * std::f32::consts::TAU;
            let radius = if at % 2 == 0 { radius } else { radius * 0.4 };
            PathVertex::new(center + angle.sin() * radius, center - angle.cos() * radius)
        })
        .collect()
}

/// A texture of 256 by 192 pixels.
fn texture(renderer: &WgpuRenderer, usage: wgpu::TextureUsages) -> wgpu::Texture {
    renderer.device().create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 256,
            height: 192,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: super::TARGET_FORMAT,
        usage,
        view_formats: &[],
    })
}

#[test]
fn a_refused_frame_leaves_the_kept_path_data_usable() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    if renderers().is_none() {
        return;
    }
    let viewport = Size::new(256.0, 192.0);
    // Paths that share the frame's upload chunk, and paths far larger.
    for vertices in [120, 20_000] {
        let kept: Vec<_> = (0..4)
            .map(|at| ring(100.0 + 9.0 * at as f32, 150.0 - 9.0 * at as f32, vertices))
            .collect();
        for refused_at in 0..6 {
            let mut renderer = WgpuRenderer::new().expect("renderer");
            let mut control = WgpuRenderer::new().expect("control");
            let errors = Arc::new(AtomicU32::new(0));
            let seen = Arc::clone(&errors);
            renderer.device().on_uncaptured_error(Arc::new(move |_| {
                seen.fetch_add(1, Ordering::Relaxed);
            }));
            for frame in 0..refused_at + 4 {
                let scene = turning_and_kept_paths(&kept, vertices, frame);
                let expected = control
                    .capture_frame_pixels_at_scale(&scene, viewport, 1.0)
                    .expect("control frame");
                if frame == refused_at {
                    // It cannot be drawn into, so the submission is refused.
                    let texture = texture(&renderer, wgpu::TextureUsages::TEXTURE_BINDING);
                    renderer
                        .render(&scene, &texture, viewport)
                        .expect("wgpu reports the texture itself");
                    assert!(errors.load(Ordering::Relaxed) > 0, "the frame was refused");
                    continue;
                }
                let actual = renderer
                    .capture_frame_pixels_at_scale(&scene, viewport, 1.0)
                    .expect("frame");
                assert!(
                    actual == expected,
                    "{vertices} vertices, frame {refused_at} refused: frame {frame} differs"
                );
            }
        }
    }
}

/// Mapping staging memory of a lost device panics, while the queue only tells
/// the application's handler, so paths may not be staged where it is lost.
#[test]
fn paths_on_a_lost_device_fail_as_queue_writes_do() {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Arc, Mutex};
    if renderers().is_none() {
        return;
    }
    let viewport = Size::new(256.0, 192.0);
    // Paths in a buffer that the lost device cannot grow, then paths too large
    // for the frame's chunk beside so many quads that the queue takes those.
    for (vertices, quads, more, returns) in [(60, 0, 40, false), (150_000, 60_000, 0, true)] {
        let mut renderer = WgpuRenderer::new().expect("renderer");
        let told = Arc::new(Mutex::new(String::new()));
        let to = Arc::clone(&told);
        renderer
            .device()
            .on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
                *to.lock().unwrap() += &error.to_string();
            }));
        let texture = texture(&renderer, wgpu::TextureUsages::RENDER_ATTACHMENT);
        for frame in 0..6 {
            let lost = frame >= 3;
            let paths = if lost { 1 + more } else { 1 };
            let kept: Vec<_> = (0..paths)
                .map(|at| ring(100.0 + at as f32, 90.0 - at as f32, vertices))
                .collect();
            let mut scene = turning_and_kept_paths(&kept, vertices, frame);
            for at in 0..quads {
                scene.insert(Primitive::Quad {
                    bounds: Bounds::from_xywh((at % 256) as f32, (at / 256 % 192) as f32, 1.0, 1.0),
                    background: Rgba::new(0.5, 0.3, 0.1, 0.5),
                    border_color: Rgba::TRANSPARENT,
                    border_widths: Edges::ZERO,
                    corner_radii: Corners::ZERO,
                });
            }
            if frame <= 3 {
                let finished = wgpu::PollType::wait_indefinitely();
                renderer.device().poll(finished).unwrap();
            }
            if frame == 3 {
                renderer.device().destroy();
            }
            told.lock().unwrap().clear();
            let done = catch_unwind(AssertUnwindSafe(|| {
                renderer.render(&scene, &texture, viewport)
            }));
            assert_eq!(done.is_ok(), !lost || returns, "frame {frame}");
            if lost && !returns {
                let told = told.lock().unwrap();
                assert!(told.contains("'rui paths'"), "frame {frame}: {told}");
            }
        }
    }
}

/// A frame past the device's limits is refused, and so are later ones. Whether
/// the queue or a belt takes those shows in what they return, which must not
/// depend on how the paths among them are uploaded.
#[test]
fn staged_paths_leave_the_queue_as_queued_ones_do() {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        return;
    };
    // When a refused frame is told to be done also hangs on the driver's timing,
    // which now and then lets the belt take a later one.
    let expected = [true, true, true, false, false, false, true, false, false];
    let returned: Vec<_> = (0..8).map(|_| frames_past_the_limits(&adapter)).collect();
    assert!(returned.contains(&expected), "{returned:?}");
}

/// Whether each of nine frames was `Ok`, of which the middle three are past
/// the device's limits.
fn frames_past_the_limits(adapter: &wgpu::Adapter) -> [bool; 9] {
    let limits = wgpu::Limits {
        max_buffer_size: 4 << 20,
        max_storage_buffer_binding_size: 4 << 20,
        ..Default::default()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits,
        ..Default::default()
    }))
    .expect("a device of small limits");
    device.on_uncaptured_error(std::sync::Arc::new(|_| {}));
    let info = adapter.get_info();
    let mut renderer =
        WgpuRenderer::from_device(device, queue, info, Default::default()).expect("renderer");
    let viewport = Size::new(256.0, 192.0);
    // The first small frame after them is staged; its end is never told, so
    // the queue takes the others, and says that the frame buffer is not there.
    std::array::from_fn(|frame| {
        let mut scene = Scene::new();
        if !(3..6).contains(&frame) {
            scene = turning_and_kept_paths(&[], 200, frame);
        } else {
            // No paths, so that they leave nothing in the queue themselves.
            for at in 0..60_000 {
                scene.insert(Primitive::Quad {
                    bounds: Bounds::from_xywh((at % 250) as f32, (at / 250) as f32, 1.0, 1.0),
                    background: Rgba::new(0.5, 0.3, 0.1, 0.5),
                    border_color: Rgba::TRANSPARENT,
                    border_widths: Edges::ZERO,
                    corner_radii: Corners::ZERO,
                });
            }
        }
        let texture = texture(&renderer, wgpu::TextureUsages::RENDER_ATTACHMENT);
        if frame <= 3 {
            let finished = wgpu::PollType::wait_indefinitely();
            renderer.device().poll(finished).expect("poll");
        }
        renderer.render(&scene, &texture, viewport).is_ok()
    })
}

/// While other work is still on the queue, a lost device keeps the frame's own
/// memory mapped but makes no more, so the first chunk for paths is not there.
#[test]
fn a_device_lost_with_work_in_flight_leaves_the_paths_to_the_queue() {
    let Some((_, mut renderer)) = renderers() else {
        return;
    };
    let viewport = Size::new(256.0, 192.0);
    let texture = texture(&renderer, wgpu::TextureUsages::RENDER_ATTACHMENT);
    // One large frame: the next is the first to have a chunk of its own.
    let scene = turning_and_kept_paths(&[], 150_000, 0);
    renderer
        .render(&scene, &texture, viewport)
        .expect("a frame before the loss");
    let finished = wgpu::PollType::wait_indefinitely();
    renderer.device().poll(finished).expect("poll");
    assert_eq!(renderer.path_staging.chunk(), 0);

    let size = 1 << 26;
    let buffers = [(); 2].map(|()| {
        renderer.device().create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    });
    let mut encoder = renderer
        .device()
        .create_command_encoder(&Default::default());
    for at in 0..480 {
        encoder.copy_buffer_to_buffer(&buffers[at % 2], 0, &buffers[1 - at % 2], 0, size);
    }
    renderer.queue().submit([encoder.finish()]);
    renderer.device().destroy();
    let scene = turning_and_kept_paths(&[], 150_000, 1);
    renderer
        .render(&scene, &texture, viewport)
        .expect("a lost device refuses the frame without a word");
    assert!(renderer.path_staging.chunk() > 0, "a chunk was asked for");
}
