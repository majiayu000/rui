//! A single visible run. See run.py for the two isolated builds.
#![allow(dead_code, unused_imports)]
#[path = "../../benches/compare_frame/process_counters.rs"]
mod counters;
#[path = "../../benchmarks/gpui_compare/gpu_time.rs"]
mod gpu_time;
#[path = "../../benches/compare_grid/mod.rs"]
mod grid;

use grid::{CELL, ChangedCell, GRID, changed_cell, static_grid};
use rui::core::frame_pipeline::FramePipeline;
use rui::elements::element::LayoutNodes;
use rui::renderer::text::TextMeasureCache;
use rui::renderer::wgpu::{RetainedTarget, WgpuRenderer};
use rui::renderer::{RendererResourceLimits, Scene};
use rui::{AppContext, Size, div};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use taffy::prelude::TaffyTree;

#[link(name = "AppKit", kind = "framework")]
#[link(name = "CoreGraphics", kind = "framework")]
#[link(name = "QuartzCore", kind = "framework")]
#[link(name = "objc")]
unsafe extern "C" {
    fn probe_open() -> *mut c_void;
    fn probe_pump();
    fn probe_visible() -> bool;
    fn probe_verify() -> bool;
    fn probe_close();
    fn probe_now() -> f64;
    fn probe_tag(i: u32);
    fn probe_count(i: u32) -> u32;
    fn probe_presented(i: u32) -> f64;
    fn probe_acquire(i: u32) -> f64;
    fn probe_acquired(i: u32) -> f64;
    fn probe_draw_time(i: u32) -> f64;
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
}

// Every pool and the panel live and drain on the main thread.
struct Pool(*mut c_void);
impl Pool {
    fn new() -> Self {
        Self(unsafe { objc_autoreleasePoolPush() })
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        unsafe { objc_autoreleasePoolPop(self.0) }
    }
}
struct Window;
impl Drop for Window {
    fn drop(&mut self) {
        unsafe { probe_close() }
    }
}
fn now() -> f64 {
    unsafe { probe_now() }
}

fn check_window() {
    unsafe {
        probe_pump();
        assert!(probe_visible(), "window hidden, off screen, or focused");
    }
}

const FRAMES: usize = 140;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _pool = Pool::new();
    let depth: usize = std::env::args().nth(1).unwrap().parse()?;
    assert!(matches!(depth, 1 | 3));
    let layer = unsafe { probe_open() };
    if layer.is_null() {
        return Err("no visible window".into());
    }
    let _guard = Window;
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    // SAFETY: the panel retains its CAMetalLayer until after the surface drops.
    let s = unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))?
    };
    let (mut renderer, mut surface) = WgpuRenderer::with_surface(
        &instance,
        s,
        (2880, 1800),
        RendererResourceLimits::default(),
    )?;
    let mut target = RetainedTarget::new();
    let mut context = AppContext::new();
    let grid = [context.create(())];
    let cell = [context.create(ChangedCell(0))];
    let mut build = move |cx: &mut AppContext| {
        div()
            .w(GRID.0 as f32 * CELL.0)
            .h(GRID.1 as f32 * CELL.1)
            .children(cx.rows(&grid, |_: &(), _| static_grid()))
            .children(cx.rows(&cell, |c: &ChangedCell, _| changed_cell(c.0)))
    };
    let mut root = div();
    let mut taffy = TaffyTree::new();
    let mut nodes = LayoutNodes::new();
    let mut measurer = TextMeasureCache::new();
    let mut scene = Scene::new();
    let viewport = Size::new(1440.0, 900.0);
    let mut pending = VecDeque::with_capacity(depth);
    let mut rows = Vec::with_capacity(FRAMES);
    gpu_time::install();
    for i in 0..FRAMES {
        let _p = Pool::new();
        check_window();
        unsafe { probe_tag(i as u32) };
        gpu_time::set_frame(i);
        let start = now();
        if pending.len() == depth {
            renderer.device().poll(wgpu::PollType::Wait {
                submission_index: pending.pop_front(),
                timeout: Some(Duration::from_secs(3)),
            })?;
        }
        let ready = now();
        context.get_mut(cell[0]).unwrap().0 = i;
        context.notify(cell[0].id());
        FramePipeline::build_frame_retained(
            &mut context,
            &mut root,
            &mut build,
            &mut taffy,
            &mut nodes,
            &mut scene,
            &mut measurer,
            viewport,
        )?;
        if !surface.present(&mut renderer, &scene, &mut target, viewport)? {
            return Err(format!("no drawable at frame {i}").into());
        }
        let end = now();
        pending.push_back(renderer.bench_submission.take().unwrap());
        // The callback after present may include an additional transition.
        let after = Arc::new(OnceLock::new());
        let capture = after.clone();
        renderer.queue().on_submitted_work_done(move || {
            capture.set(now()).unwrap();
        });
        rows.push((start, ready, end, after));
    }
    let footprint = counters::memory_mb();
    renderer.device().poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: Some(Duration::from_secs(5)),
    })?;
    gpu_time::set_frame(usize::MAX);
    let until = now() + 2.0;
    while (0..FRAMES).any(|i| unsafe { probe_count(i as u32) == 0 }) && now() < until {
        check_window();
        std::thread::sleep(Duration::from_millis(2));
    }
    check_window();
    assert!(unsafe { probe_verify() }, "display unavailable");
    renderer.device().poll(wgpu::PollType::Poll)?;
    let gpu = gpu_time::take_frames(0..FRAMES).ok_or("missing GPU timestamp")?;
    println!(
        "turn,start,ready,end,acquire,acquired,render_callback,present_callback,gpu_ms,presented,present_count,footprint_mib"
    );
    for (i, (start, ready, end, after)) in rows.into_iter().enumerate() {
        let j = i as u32;
        let (acq, got, draw, pres, count) = unsafe {
            (
                probe_acquire(j),
                probe_acquired(j),
                probe_draw_time(j),
                probe_presented(j),
                probe_count(j),
            )
        };
        println!(
            "{i},{start:.9},{ready:.9},{end:.9},{acq:.9},{got:.9},{draw:.9},{:.9},{:.9},{pres:.9},{count},{footprint:.4}",
            after.get().ok_or("unobserved callback")?,
            gpu[i]
        );
    }
    Ok(())
}
