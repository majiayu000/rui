//! Vizia side of the comparison. Prints one line per case, in the format of RUI's
//! `benches/compare_frame.rs`, whose fixtures these match: same content and sizes, a
//! 1440x900 window at scale 2, 14 px Arial text.
//!
//! The harness drives Vizia's `BackendContext` without winit. It builds the view tree
//! as `vizia_winit`'s `Application` does, then each frame sets one signal and runs what
//! `vizia_winit` runs before a redraw (drain the reactive runtime, flush events and
//! bindings, restyle, animate, lay out) and then its redraw: `draw` into a Skia surface
//! and `flush_and_submit`. Vizia's winit backend draws through Skia's OpenGL backend
//! into the window; here Skia's Metal backend draws into an offscreen render target, so
//! the frame submits to Metal without waiting, as RUI's offscreen frames do.
//!
//! `cargo run --release -- <case>...` runs the named cases, `--list` lists them.
//! Instructions are the whole process's retired instructions; allocations are counted
//! by this binary's allocator; GPU time comes from the same Metal hook RUI uses,
//! `benchmarks/gpui_compare/gpu_time.rs`, summed over the command buffers Skia commits
//! for a frame. Draw calls are not counted here.

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use vizia::backend::{BackendContext, WindowDescription};
use vizia::context::WindowState;
use vizia::events::EventManager;
use vizia::prelude::*;
use vizia::vg as skia;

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
const VIEWPORT: (u32, u32) = (1440, 900);
const SCALE_FACTOR: f32 = 2.0;
const LIST_ROWS: usize = 2_000;
const ROW_HEIGHT: f32 = 28.0;
const VISIBLE_ROWS: usize = 32;
/// RUI's default face, so both sides shape and rasterize the same glyphs.
const FONT_PATH: &str = "/System/Library/Fonts/Supplemental/Arial.ttf";
const STYLE: &str = ":root { font-family: Arial; font-size: 14px; \
     background-color: #000000; color: #ffffff; } \
     label { color: #ffffff; }";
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
const CELL: (f32, f32) = (7.0, 15.0);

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
    fn objc_msgSend();
    fn sel_registerName(name: *const std::ffi::c_char) -> *const c_void;
}

#[link(name = "Metal", kind = "framework")]
unsafe extern "C" {
    fn MTLCreateSystemDefaultDevice() -> *mut c_void;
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

fn hex(color: u32) -> Color {
    Color::rgb((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

fn row_color(selected: bool) -> Color {
    hex(if selected { 0x2d3748 } else { 0x1a202c })
}

/// One row: a background, a title on the left and a time on the right.
fn row(cx: &mut Context, index: usize, background: impl Res<Color> + 'static) {
    HStack::new(cx, move |cx| {
        Label::new(cx, format!("task {index}: fix the failing check"));
        Element::new(cx).width(Stretch(1.0));
        Label::new(cx, format!("{} min", index % 60));
    })
    .height(Pixels(ROW_HEIGHT))
    .width(Stretch(1.0))
    .alignment(Alignment::Left)
    .background_color(background);
}

/// The 2000-row list rebuilt whole whenever `selected` changes: a `Binding` around the
/// list, the way a Vizia view rebuilds its content from a signal.
fn list_rebuilt(cx: &mut Context, selected: Signal<usize>) {
    ScrollView::new(cx, move |cx| {
        Binding::new(cx, selected, move |cx| {
            let selected = selected.get();
            VStack::new(cx, |cx| {
                for index in 0..LIST_ROWS {
                    row(cx, index, row_color(index == selected));
                }
            })
            .height(Auto);
        });
    });
}

/// The rows built once; each row's background is bound to a memo of `selected`, so
/// only the two rows whose selection changed rebuild their binding.
fn list_bound(cx: &mut Context, selected: Signal<usize>) {
    ScrollView::new(cx, move |cx| {
        VStack::new(cx, |cx| {
            for index in 0..LIST_ROWS {
                row(cx, index, selected.map(move |&s| row_color(s == index)));
            }
        })
        .height(Auto);
    });
}

/// `VirtualList` over `count` items; rows bind like `list_bound`. Returns the list's
/// entity.
fn virtual_list(cx: &mut Context, count: usize, selected: Signal<usize>) -> Entity {
    let items: Vec<usize> = (0..count).collect();
    VirtualList::new(cx, items, ROW_HEIGHT, move |cx, index, _item| {
        HStack::new(cx, move |cx| {
            Label::new(cx, format!("task {index}: fix the failing check"));
            Element::new(cx).width(Stretch(1.0));
            Label::new(cx, format!("{} min", index % 60));
        })
        .height(Pixels(ROW_HEIGHT))
        .width(Stretch(1.0))
        .alignment(Alignment::Left)
        .background_color(selected.map(move |&s| row_color(s == index)))
    })
    .width(Stretch(1.0))
    .height(Stretch(1.0))
    .entity()
}

/// Paragraph `index`: 8 to 127 words, the same on both sides.
fn paragraph(index: usize) -> String {
    let words = 8 + (index * 37) % 120;
    (0..words)
        .map(|word| WORDS[(index * 7 + word * 3) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// 200 wrapping labels; the edited one is bound to the revision.
fn paragraphs(cx: &mut Context, revision: Signal<usize>) {
    ScrollView::new(cx, move |cx| {
        VStack::new(cx, move |cx| {
            for index in 0..PARAGRAPHS {
                let label = if index == EDITED_PARAGRAPH {
                    Label::new(
                        cx,
                        revision.map(move |&r| format!("{} revision {r}", paragraph(index))),
                    )
                } else {
                    Label::new(cx, paragraph(index))
                };
                label.text_wrap(true).width(Stretch(1.0));
            }
        })
        .padding(Pixels(16.0))
        .gap(Pixels(8.0))
        .height(Auto);
    });
}

fn cell_color(row: usize, column: usize) -> skia::Color {
    skia::Color::from_rgb(
        (column * 255 / GRID.0) as u8,
        (row * 255 / GRID.1) as u8,
        0x60,
    )
}

/// The grid as one view that paints all 12 000 cells with Skia in `draw`, the changed
/// cell white; it is redrawn whenever `changed` is set.
struct Grid {
    changed: Signal<usize>,
}

impl View for Grid {
    fn draw(&self, cx: &mut DrawContext, canvas: &skia::Canvas) {
        let bounds = cx.bounds();
        let scale = cx.scale_factor();
        let changed = self.changed.get();
        let mut paint = skia::Paint::default();
        for row in 0..GRID.1 {
            for column in 0..GRID.0 {
                let color = if row * GRID.0 + column == changed {
                    skia::Color::WHITE
                } else {
                    cell_color(row, column)
                };
                paint.set_color(color);
                let x = bounds.x + column as f32 * CELL.0 * scale;
                let y = bounds.y + row as f32 * CELL.1 * scale;
                canvas.draw_rect(
                    skia::Rect::from_xywh(x, y, CELL.0 * scale, CELL.1 * scale),
                    &paint,
                );
            }
        }
    }
}

fn grid(cx: &mut Context, changed: Signal<usize>) {
    Grid { changed }
        .build(cx, |_| {})
        .width(Pixels(GRID.0 as f32 * CELL.0))
        .height(Pixels(GRID.1 as f32 * CELL.1))
        .bind(changed, |mut handle| handle.needs_redraw());
}

/// The window's view; content is added under it.
struct Root;

impl View for Root {}

/// Sends `[receiver selector]` returning an object.
unsafe fn send_id(receiver: *mut c_void, name: &CStr) -> *mut c_void {
    let send: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
        unsafe { std::mem::transmute(objc_msgSend as unsafe extern "C" fn()) };
    unsafe { send(receiver, sel_registerName(name.as_ptr())) }
}

/// What one runtime keeps across frames: the context, Skia's Metal context and the
/// two surfaces `draw` takes (the target and the retained back buffer it blits from).
struct Harness {
    cx: BackendContext,
    events: EventManager,
    gpu: skia::gpu::DirectContext,
    surface: skia::Surface,
    dirty_surface: skia::Surface,
}

impl Harness {
    fn new(content: impl FnOnce(&mut Context)) -> Result<Self, Box<dyn std::error::Error>> {
        // SAFETY: plain Metal calls; the backend context retains both objects.
        let backend = unsafe {
            let device = MTLCreateSystemDefaultDevice();
            let queue = send_id(device, c"newCommandQueue");
            skia::gpu::mtl::BackendContext::new(device as _, queue as _)
        };
        let mut gpu = skia::gpu::direct_contexts::make_metal(&backend, None)
            .ok_or("Skia could not create a Metal context")?;
        let size = (
            (VIEWPORT.0 as f32 * SCALE_FACTOR) as i32,
            (VIEWPORT.1 as f32 * SCALE_FACTOR) as i32,
        );
        let mut target = || {
            skia::gpu::surfaces::render_target(
                &mut gpu,
                skia::gpu::Budgeted::Yes,
                &skia::ImageInfo::new_n32_premul(size, None),
                None,
                skia::gpu::SurfaceOrigin::TopLeft,
                None,
                false,
                None,
            )
            .ok_or("Skia could not create a Metal render target")
        };
        let (surface, dirty_surface) = (target()?, target()?);

        // As `vizia_winit`'s `Application::new`, then its `resumed`.
        let mut cx = BackendContext::new(Context::new());
        Runtime::init_on_ui_thread();
        cx.renegotiate_language();
        cx.0.add_built_in_styles();
        cx.0.add_font_mem(std::fs::read(FONT_PATH)?);
        cx.0.add_stylesheet(STYLE)?;
        content(cx.context());
        let description = WindowDescription {
            inner_size: WindowSize::new(VIEWPORT.0, VIEWPORT.1),
            ..Default::default()
        };
        cx.add_main_window(Entity::root(), &description, SCALE_FACTOR);
        cx.add_window(Root);
        cx.0.windows.insert(
            Entity::root(),
            WindowState {
                window_description: description,
                ..Default::default()
            },
        );
        // As its first resize.
        cx.set_window_size(Entity::root(), size.0 as f32, size.1 as f32);
        cx.needs_refresh(Entity::root());
        Ok(Self {
            cx,
            events: EventManager::new(),
            gpu,
            surface,
            dirty_surface,
        })
    }

    /// What `vizia_winit` runs before a redraw, then the redraw, submitting without
    /// waiting.
    fn frame(&mut self) {
        Runtime::drain_pending_work();
        self.events.flush_events(self.cx.context(), |_| {});
        self.cx.process_style_updates();
        self.cx.process_animations();
        self.cx.process_visual_updates();
        if self
            .cx
            .draw(Entity::root(), &mut self.surface, &mut self.dirty_surface)
        {
            self.gpu.flush_and_submit();
        }
    }
}

impl Harness {
    /// Saves the last frame as a PNG when `COMPARE_PNG` names a directory.
    fn save_png(&mut self, case: &str) -> Result<(), Box<dyn std::error::Error>> {
        let Some(dir) = std::env::var_os("COMPARE_PNG") else {
            return Ok(());
        };
        let png = self
            .surface
            .image_snapshot()
            .encode(Some(&mut self.gpu), skia::EncodedImageFormat::PNG, None)
            .ok_or("Skia could not encode the frame")?;
        let path = std::path::Path::new(&dir).join(format!("vizia_{case}.png"));
        std::fs::write(&path, png.as_bytes())?;
        eprintln!("saved {}", path.display());
        Ok(())
    }
}

fn measure(
    case: &str,
    harness: &mut Harness,
    mut frame: impl FnMut(&mut Harness, usize),
) -> Result<(), Box<dyn std::error::Error>> {
    gpu_time::install();
    for turn in 0..WARMUP {
        frame(harness, turn);
    }
    std::thread::sleep(GPU_SETTLE);
    gpu_time::take();
    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());
    for turn in WARMUP..WARMUP + SAMPLES {
        gpu_time::set_frame(turn);
        let (i0, a0) = (rusage()[31], ALLOCATIONS.load(Ordering::Relaxed));
        let t0 = Instant::now();
        frame(harness, turn);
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
            eprintln!("vizia {case}: a frame completed no command buffer; GPU time not reported");
            (f64::NAN, f64::NAN)
        }
    };
    println!(
        "vizia {case} instructions_m={:.2} ms_p50={:.3} ms_p95={:.3} allocations={:.0} footprint_mb={footprint:.1} gpu_ms_p50={gpu_p50:.3} gpu_ms_p95={gpu_p95:.3}",
        percentile(&mut instructions, 0.5),
        percentile(&mut ms, 0.5),
        percentile(&mut ms, 0.95),
        percentile(&mut allocations, 0.5),
    );
    harness.save_png(case)
}

fn run(case: &str) -> Result<(), Box<dyn std::error::Error>> {
    // The one value a frame changes: the selected row, the revision, the white cell.
    let turn = Signal::new(0usize);
    match case {
        "startup" => {
            let to_fixture = ms_since_process_start();
            let t0 = Instant::now();
            let mut harness = Harness::new(|cx| list_rebuilt(cx, turn))?;
            harness.frame();
            let first_frame = t0.elapsed().as_secs_f64() * 1e3;
            println!(
                "vizia startup process_to_fixture_ms={to_fixture:.1} first_frame_ms={first_frame:.1} process_to_first_frame_ms={:.1} footprint_mb={:.1}",
                ms_since_process_start(),
                footprint_mb()
            );
        }
        "list_full" | "list_full_rows" => {
            let mut harness = if case == "list_full" {
                Harness::new(|cx| list_rebuilt(cx, turn))?
            } else {
                Harness::new(|cx| list_bound(cx, turn))?
            };
            measure(case, &mut harness, |harness, n| {
                turn.set(n % LIST_ROWS);
                harness.frame();
            })?;
        }
        "list_virtual_1k" | "list_virtual_100k" => {
            let count = if case == "list_virtual_1k" {
                1_000
            } else {
                100_000
            };
            let mut list = Entity::null();
            let mut harness = Harness::new(|cx| list = virtual_list(cx, count, turn))?;
            // Scrolled to the middle once the list has a size, with the event its
            // scroll view sends when scrolled.
            harness.frame();
            harness
                .cx
                .context()
                .emit_to(list, ListEvent::Scroll(0.0, 0.5));
            measure(case, &mut harness, |harness, n| {
                turn.set(count / 2 + n % VISIBLE_ROWS);
                harness.frame();
            })?;
        }
        "text_paragraphs" => {
            let mut harness = Harness::new(|cx| paragraphs(cx, turn))?;
            measure(case, &mut harness, |harness, n| {
                turn.set(n);
                harness.frame();
            })?;
        }
        "quad_grid" => {
            let mut harness = Harness::new(|cx| grid(cx, turn))?;
            measure(case, &mut harness, |harness, n| {
                turn.set(n % (GRID.0 * GRID.1));
                harness.frame();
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
