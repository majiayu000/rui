//! Dioxus Native side of the comparison. Prints one line per case, in the format of
//! RUI's `benches/compare_frame.rs`, whose fixtures these match: same content and sizes,
//! a 1440x900 viewport at scale 2, 14 px Arial text.
//!
//! Dioxus Native is a `VirtualDom` writing into Blitz's DOM, which Stylo styles, Taffy
//! lays out, `blitz-paint` paints into an anyrender scene and Vello renders on wgpu.
//! The harness drives those crates without the winit shell. Each frame writes one
//! signal, then does what the shell does for a redraw: `DioxusDocument::poll` (the
//! vdom renders the dirty scopes and the mutations are applied to the DOM), `resolve`
//! (style, layout), `paint_scene` into a `vello::Scene`, and `render_to_texture` into an
//! offscreen texture, submitting without waiting for the GPU. The shell's own Vello
//! renderer blocks on the GPU after every frame (`VelloWindowRenderer::render` polls
//! with `wait_indefinitely`); this harness does not.
//!
//! `cargo run --release -- <case>...` runs the named cases, `--list` lists them.
//! Instructions are the whole process's retired instructions; allocations are counted
//! by this binary's allocator; GPU time comes from the same Metal hook RUI uses,
//! `benchmarks/gpui_compare/gpu_time.rs`, summed over the command buffers wgpu commits
//! for a frame. Draw calls are not counted here.

use anyrender::PaintScene;
use anyrender_vello::VelloScenePainter;
use blitz_dom::{DocumentConfig, ScrollBehavior, Widget, node::ComputedStyles};
use blitz_traits::shell::{ColorScheme, Viewport};
use dioxus_html::elements::prelude::*;
use dioxus_html::{self, GlobalAttributesExtension, html};
use dioxus_native_dom::{CustomWidgetAttr, DioxusDocument};
use dioxus_signals::{ReadableExt, Signal, WritableExt};
use dioxus_vdom::{Element, ScopeId, VirtualDom, consume_context};
use dioxus_vdom_macro::{Props, component, rsx};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use vello::kurbo::{Affine, Rect};
use vello::peniko::{Color, Fill};
use vello::wgpu;
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

#[path = "../../gpui_compare/gpu_time.rs"]
mod gpu_time;

const CASES: [&str; 7] = [
    "startup",
    "list_full",
    "list_full_rows",
    "list_virtual_1k",
    "list_virtual_100k",
    "text_paragraphs",
    "quad_grid",
];
const WARMUP: usize = 10;
const GPU_SETTLE: std::time::Duration = std::time::Duration::from_millis(100);
const SAMPLES: usize = 60;
const VIEWPORT: (f32, f32) = (1440.0, 900.0);
const SCALE_FACTOR: f32 = 2.0;
const WIDTH: u32 = (VIEWPORT.0 * SCALE_FACTOR) as u32;
const HEIGHT: u32 = (VIEWPORT.1 * SCALE_FACTOR) as u32;
const LIST_ROWS: usize = 2_000;
const ROW_HEIGHT: f32 = 28.0;
const VISIBLE_ROWS: usize = 32;
const PARAGRAPHS: usize = 200;
const EDITED_PARAGRAPH: usize = 3;
const WORDS: [&str; 16] = [
    "layout",
    "glyph",
    "frame",
    "render",
    "the",
    "a",
    "metal",
    "scene",
    "of",
    "quad",
    "wrapping",
    "paragraph",
    "to",
    "retained",
    "text",
    "atlas",
];
const GRID: (usize, usize) = (200, 60);
const CELL: (f64, f64) = (7.0, 15.0);
/// Arial is RUI's default face; Blitz finds it through the system font collection.
const STYLE: &str = "html, body { margin: 0; background: #000; color: #fff; \
     font-family: Arial; font-size: 14px; } \
     #main { display: block; height: 900px; }";

struct CountingAllocator;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: forwards every call to `System` unchanged; only counts allocations.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    fn mach_absolute_time() -> u64;
    fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
}

/// `rusage_info_v4` read as words: index 9 is `ri_phys_footprint`, 10
/// `ri_proc_start_abstime`, 31 `ri_instructions`.
fn rusage() -> [u64; 64] {
    let mut words = [0u64; 64];
    // SAFETY: flavor 4 writes a rusage_info_v4, far shorter than 64 words.
    let status = unsafe { proc_pid_rusage(std::process::id() as i32, 4, words.as_mut_ptr()) };
    assert_eq!(status, 0, "proc_pid_rusage failed");
    words
}

fn footprint_mb() -> f64 {
    rusage()[9] as f64 / 1_048_576.0
}

/// Milliseconds since the kernel started this process.
fn ms_since_process_start() -> f64 {
    let mut timebase = [0u32; 2];
    // SAFETY: writes a mach_timebase_info_data_t, two u32s.
    assert_eq!(unsafe { mach_timebase_info(&mut timebase) }, 0);
    // SAFETY: no preconditions.
    let ticks = unsafe { mach_absolute_time() }.saturating_sub(rusage()[10]);
    ticks as f64 * timebase[0] as f64 / timebase[1] as f64 / 1e6
}

fn percentile(values: &mut [f64], fraction: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * fraction).round() as usize]
}

/// What the component tree reads: which case to build and the one value a frame
/// changes (the selected row, the paragraph revision).
#[derive(Clone, Copy)]
struct Fixture {
    case: Case,
    turn: Signal<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    List,
    ListRows,
    Virtual(usize),
    Paragraphs,
    Grid,
}

fn row_style(selected: bool) -> String {
    let background = if selected { "#2d3748" } else { "#1a202c" };
    format!(
        "display: flex; height: {ROW_HEIGHT}px; align-items: center; \
         justify-content: space-between; background: {background};"
    )
}

/// The rows inline in the list's own render: the whole list re-renders and is diffed.
fn list_rows(selected: usize) -> Element {
    rsx! {
        div { id: "list", style: "height: 900px; overflow-y: scroll;",
            for index in 0..LIST_ROWS {
                div { key: "{index}", style: row_style(index == selected),
                    span { "task {index}: fix the failing check" }
                    span { "{index % 60} min" }
                }
            }
        }
    }
}

/// One row as a component: Dioxus re-renders it only when its props change.
#[allow(non_snake_case)]
#[component]
fn Row(index: usize, selected: bool) -> Element {
    rsx! {
        div { style: row_style(selected),
            span { "task {index}: fix the failing check" }
            span { "{index % 60} min" }
        }
    }
}

fn list_components(selected: usize) -> Element {
    rsx! {
        div { id: "list", style: "height: 900px; overflow-y: scroll;",
            for index in 0..LIST_ROWS {
                Row { key: "{index}", index, selected: index == selected }
            }
        }
    }
}

/// Dioxus has no virtual list: the rows on screen sit between two spacers that stand
/// for the rows above and below, inside a scroll container scrolled to the middle.
fn virtual_rows(count: usize, selected: usize) -> Element {
    let offset = count as f32 / 2.0 * ROW_HEIGHT;
    let first = ((offset / ROW_HEIGHT) as usize).min(count);
    let last = (first + (VIEWPORT.1 / ROW_HEIGHT).ceil() as usize + 1).min(count);
    let above = first as f32 * ROW_HEIGHT;
    let below = (count - last) as f32 * ROW_HEIGHT;
    rsx! {
        div { id: "list", style: "height: 900px; overflow-y: scroll;",
            div { style: "height: {above}px;" }
            for index in first..last {
                div { key: "{index}", style: row_style(index == selected),
                    span { "task {index}: fix the failing check" }
                    span { "{index % 60} min" }
                }
            }
            div { style: "height: {below}px;" }
        }
    }
}

/// Paragraph `index`: 8 to 127 words, the same on both sides.
fn paragraph(index: usize) -> String {
    let words = 8 + (index * 37) % 120;
    (0..words)
        .map(|word| WORDS[(index * 7 + word * 3) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

fn paragraphs(revision: usize) -> Element {
    rsx! {
        div { style: "height: 900px; overflow-y: scroll; box-sizing: border-box; \
                      padding: 16px; display: flex; flex-direction: column; gap: 8px;",
            for index in 0..PARAGRAPHS {
                div { key: "{index}", style: "line-height: 1.4;",
                    if index == EDITED_PARAGRAPH {
                        "{paragraph(index)} revision {revision}"
                    } else {
                        "{paragraph(index)}"
                    }
                }
            }
        }
    }
}

fn cell_color(row: usize, column: usize) -> Color {
    Color::from_rgb8(
        (column * 255 / GRID.0) as u8,
        (row * 255 / GRID.1) as u8,
        0x60,
    )
}

/// The grid as a custom widget, Blitz's canvas: it paints all 12 000 cells into a
/// fresh scene on every paint, the changed cell white.
struct Grid {
    changed: Rc<Cell<usize>>,
}

impl Widget for Grid {
    fn paint(
        &mut self,
        _ctx: &mut dyn anyrender::RenderContext,
        _styles: &ComputedStyles,
        _width: u32,
        _height: u32,
        scale: f64,
    ) -> anyrender::Scene {
        let mut scene = anyrender::Scene::new();
        let transform = Affine::scale(scale);
        let changed = self.changed.get();
        for row in 0..GRID.1 {
            for column in 0..GRID.0 {
                let color = if row * GRID.0 + column == changed {
                    Color::WHITE
                } else {
                    cell_color(row, column)
                };
                let (x, y) = (column as f64 * CELL.0, row as f64 * CELL.1);
                scene.fill(
                    Fill::NonZero,
                    transform,
                    color,
                    None,
                    &Rect::new(x, y, x + CELL.0, y + CELL.1),
                    anyrender::AntiAliasing::default(),
                );
            }
        }
        scene
    }
}

thread_local! {
    static GRID_CHANGED: Rc<Cell<usize>> = Rc::new(Cell::new(0));
}

fn grid() -> Element {
    let changed = GRID_CHANGED.with(Rc::clone);
    let width = GRID.0 as f64 * CELL.0;
    let height = GRID.1 as f64 * CELL.1;
    rsx! {
        object {
            style: "display: block; width: {width}px; height: {height}px;",
            "data": CustomWidgetAttr::new(Grid { changed }),
        }
    }
}

fn app() -> Element {
    let fixture: Fixture = consume_context();
    let turn = *fixture.turn.read();
    let body = match fixture.case {
        Case::List => list_rows(turn % LIST_ROWS),
        Case::ListRows => list_components(turn % LIST_ROWS),
        Case::Virtual(count) => virtual_rows(count, count / 2 + turn % VISIBLE_ROWS),
        Case::Paragraphs => paragraphs(turn),
        Case::Grid => grid(),
    };
    rsx! {
        style { {STYLE} }
        {body}
    }
}

/// What one runtime keeps across frames: the document, the device and the renderer.
struct Harness {
    doc: DioxusDocument,
    turn: Signal<usize>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    scene: Scene,
    texture: wgpu::Texture,
    target: wgpu::TextureView,
}

impl Harness {
    fn new(case: Case) -> Result<Self, Box<dyn std::error::Error>> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
        // Area antialiasing, as anyrender_vello's window renderer picks by default;
        // one shader-init thread, as it uses on macOS.
        let renderer = Renderer::new(
            &device,
            RendererOptions {
                antialiasing_support: AaSupport::area_only(),
                num_init_threads: std::num::NonZeroUsize::new(1),
                ..Default::default()
            },
        )?;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("dioxus_compare target"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let target = texture.create_view(&Default::default());

        let vdom = VirtualDom::new(app);
        let turn = vdom.in_runtime(|| Signal::new_in_scope(0usize, ScopeId::ROOT));
        vdom.provide_root_context(Fixture { case, turn });
        let mut doc = DioxusDocument::new(
            vdom,
            DocumentConfig {
                viewport: Some(Viewport::new(
                    WIDTH,
                    HEIGHT,
                    SCALE_FACTOR,
                    ColorScheme::Dark,
                )),
                ..Default::default()
            },
        );
        doc.initial_build();
        Ok(Self {
            doc,
            turn,
            device,
            queue,
            renderer,
            scene: Scene::new(),
            texture,
            target,
        })
    }

    /// Sets the turn, lets the vdom re-render and apply its mutations, then styles,
    /// lays out, paints and renders without waiting.
    fn frame(&mut self, turn: usize) -> Result<(), Box<dyn std::error::Error>> {
        let mut signal = self.turn;
        self.doc.vdom.in_runtime(|| signal.set(turn));
        blitz_dom::Document::poll(&mut self.doc, None);
        self.render()
    }

    fn render(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        {
            let mut inner = self.doc.inner.borrow_mut();
            inner.resolve(0.0);
            self.scene.reset();
            blitz_paint::paint_scene(
                &mut VelloScenePainter::new(&mut self.scene),
                &mut inner,
                SCALE_FACTOR as f64,
                WIDTH,
                HEIGHT,
                0,
                0,
            );
        }
        self.renderer.render_to_texture(
            &self.device,
            &self.queue,
            &self.scene,
            &self.target,
            &RenderParams {
                base_color: Color::BLACK,
                width: WIDTH,
                height: HEIGHT,
                antialiasing_method: AaConfig::Area,
            },
        )?;
        // Retire finished work without waiting, as a window's present does.
        let _ = self.device.poll(wgpu::PollType::Poll);
        Ok(())
    }

    /// Saves the last frame as a PNG when `COMPARE_PNG` names a directory.
    fn save_png(&self, case: &str) -> Result<(), Box<dyn std::error::Error>> {
        let Some(dir) = std::env::var_os("COMPARE_PNG") else {
            return Ok(());
        };
        let row = WIDTH * 4;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("dioxus_compare readback"),
            size: u64::from(row * HEIGHT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        self.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely())?;
        let pixels = buffer.slice(..).get_mapped_range()?.to_vec();
        let path = std::path::Path::new(&dir).join(format!("dioxus_{case}.png"));
        image::save_buffer(&path, &pixels, WIDTH, HEIGHT, image::ColorType::Rgba8)?;
        eprintln!("saved {}", path.display());
        Ok(())
    }

    /// Scrolls the `#list` container to `y`, after a first layout gave it a size.
    fn scroll_list(&mut self, y: f64) -> Result<(), Box<dyn std::error::Error>> {
        self.render()?;
        let mut inner = self.doc.inner.borrow_mut();
        let list = inner.get_element_by_id("list").ok_or("no #list element")?;
        inner.scroll_to(list, 0.0, y, ScrollBehavior::Instant);
        Ok(())
    }
}

fn measure(
    case: &str,
    harness: &mut Harness,
    mut frame: impl FnMut(&mut Harness, usize) -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    gpu_time::install();
    for turn in 0..WARMUP {
        frame(harness, turn)?;
    }
    std::thread::sleep(GPU_SETTLE);
    gpu_time::take();
    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());
    for turn in WARMUP..WARMUP + SAMPLES {
        gpu_time::set_frame(turn);
        let (i0, a0) = (rusage()[31], ALLOCATIONS.load(Ordering::Relaxed));
        let t0 = Instant::now();
        frame(harness, turn)?;
        ms.push(t0.elapsed().as_secs_f64() * 1e3);
        instructions.push(rusage()[31].saturating_sub(i0) as f64 / 1e6);
        allocations.push(ALLOCATIONS.load(Ordering::Relaxed).saturating_sub(a0) as f64);
    }
    gpu_time::set_frame(gpu_time::OUTSIDE_SAMPLE);
    let footprint = footprint_mb();
    std::thread::sleep(GPU_SETTLE);
    let (gpu_p50, gpu_p95) = match gpu_time::take_frames(WARMUP..WARMUP + SAMPLES) {
        Some(mut gpu_ms) => (percentile(&mut gpu_ms, 0.5), percentile(&mut gpu_ms, 0.95)),
        None => {
            eprintln!("dioxus {case}: a frame completed no command buffer; GPU time not reported");
            (f64::NAN, f64::NAN)
        }
    };
    println!(
        "dioxus {case} instructions_m={:.2} ms_p50={:.3} ms_p95={:.3} allocations={:.0} footprint_mb={footprint:.1} gpu_ms_p50={gpu_p50:.3} gpu_ms_p95={gpu_p95:.3}",
        percentile(&mut instructions, 0.5),
        percentile(&mut ms, 0.5),
        percentile(&mut ms, 0.95),
        percentile(&mut allocations, 0.5),
    );
    harness.save_png(case)
}

fn run(case: &str) -> Result<(), Box<dyn std::error::Error>> {
    match case {
        "startup" => {
            let to_fixture = ms_since_process_start();
            let t0 = Instant::now();
            let mut harness = Harness::new(Case::List)?;
            harness.render()?;
            let first_frame = t0.elapsed().as_secs_f64() * 1e3;
            println!(
                "dioxus startup process_to_fixture_ms={to_fixture:.1} first_frame_ms={first_frame:.1} process_to_first_frame_ms={:.1} footprint_mb={:.1}",
                ms_since_process_start(),
                footprint_mb()
            );
        }
        "list_full" | "list_full_rows" => {
            let fixture = if case == "list_full" {
                Case::List
            } else {
                Case::ListRows
            };
            let mut harness = Harness::new(fixture)?;
            measure(case, &mut harness, Harness::frame)?;
        }
        "list_virtual_1k" | "list_virtual_100k" => {
            let count = if case == "list_virtual_1k" {
                1_000
            } else {
                100_000
            };
            let mut harness = Harness::new(Case::Virtual(count))?;
            harness.scroll_list(count as f64 / 2.0 * ROW_HEIGHT as f64)?;
            measure(case, &mut harness, Harness::frame)?;
        }
        "text_paragraphs" => {
            let mut harness = Harness::new(Case::Paragraphs)?;
            measure(case, &mut harness, Harness::frame)?;
        }
        "quad_grid" => {
            let mut harness = Harness::new(Case::Grid)?;
            let changed = GRID_CHANGED.with(Rc::clone);
            measure(case, &mut harness, |harness, turn| {
                changed.set(turn % (GRID.0 * GRID.1));
                harness.render()
            })?;
        }
        _ => return Err(format!("unknown case {case}; cases: {}", CASES.join(" ")).into()),
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|arg| arg == "--list") {
        println!("{}", CASES.join("\n"));
        return Ok(());
    }
    let named: Vec<String> = std::env::args().skip(1).collect();
    if named.is_empty() {
        CASES.iter().try_for_each(|case| run(case))
    } else {
        named.iter().try_for_each(|case| run(case))
    }
}
