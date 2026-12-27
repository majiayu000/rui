//! Freya side of the comparison. Prints one line per case, in the format of RUI's
//! `benches/compare_frame.rs`, whose fixtures these match: same content and sizes, a
//! 1440x900 window at scale 2, 14 px Arial text.
//!
//! Freya draws offscreen only through `freya-testing`'s `TestingRunner`, which renders
//! into a Skia raster surface: the CPU path Freya ships as
//! `RendererPreference::Software`. Its Metal renderer needs a window (a
//! `CAMetalLayer`), and the runner's tree is private, so a GPU surface cannot be put
//! under it from outside. GPU time is therefore not reported.
//!
//! Each frame writes one `State` the root component reads, then does what a window's
//! redraw does: `sync_and_update` (components rerun, the element tree diffed and
//! mutated, layout measured, accessibility committed) and `render_to_surface`, which
//! paints the tree into a 2880x1800 raster surface the runner keeps.
//!
//! `cargo run --release -- <case>...` runs the named cases, `--list` lists them;
//! `COMPARE_PNG=<dir>` saves each case's last frame. Instructions are the whole
//! process's retired instructions; allocations are counted by this binary's allocator.

use freya::engine::prelude::{Paint, SkColor, SkRect};
use freya::prelude::*;
use freya_testing::TestingRunner;
use std::alloc::{GlobalAlloc, Layout, System};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const CASES: [&str; 6] = [
    "startup",
    "list_full",
    "list_virtual_1k",
    "list_virtual_100k",
    "text_paragraphs",
    "quad_grid",
];
const WARMUP: usize = 10;
const SAMPLES: usize = 60;
const SCALE_FACTOR: f64 = 2.0;
const PIXELS: (f32, f32) = (2880.0, 1800.0);
const LIST_ROWS: usize = 2_000;
const ROW_HEIGHT: f32 = 28.0;
const VISIBLE_ROWS: usize = 32;
const FONT_SIZE: f32 = 14.0;
/// RUI's default face, so both sides shape and rasterize the same glyphs.
const FONT_PATH: &str = "/System/Library/Fonts/Supplemental/Arial.ttf";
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

fn rgb(color: u32) -> (u8, u8, u8) {
    ((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

fn text(content: String) -> Label {
    label()
        .text(content)
        .font_family("Arial")
        .font_size(FONT_SIZE)
        .color((255, 255, 255))
}

/// One row: a 28 px rect with a background, a title on the left and a time on the
/// right.
fn row(index: usize, selected: bool) -> Element {
    rect()
        .key(index)
        .width(Size::fill())
        .height(Size::px(ROW_HEIGHT))
        .background(rgb(if selected { 0x2d3748 } else { 0x1a202c }))
        .horizontal()
        .main_align(Alignment::SpaceBetween)
        .cross_align(Alignment::Center)
        .child(text(format!("task {index}: fix the failing check")))
        .child(text(format!("{} min", index % 60)))
        .into()
}

/// Paragraph `index`: 8 to 127 words, the same on both sides.
fn paragraph_text(index: usize) -> String {
    let words = 8 + (index * 37) % 120;
    (0..words)
        .map(|word| WORDS[(index * 7 + word * 3) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

fn cell_color(row: usize, column: usize) -> u32 {
    (((column * 255 / GRID.0) as u32) << 16) | (((row * 255 / GRID.1) as u32) << 8) | 0x60
}

/// Which fixture the root component draws, and the turn it draws.
static CASE: OnceLock<String> = OnceLock::new();

#[derive(Clone, Copy)]
struct Turn(State<usize>);

#[derive(Clone, Copy)]
struct Scroll(ScrollController);

fn virtual_count(case: &str) -> usize {
    if case == "list_virtual_1k" {
        1_000
    } else {
        100_000
    }
}

/// The root component: the whole fixture, rebuilt from `Turn` each frame.
fn app() -> impl IntoElement {
    let Turn(turn) = use_consume::<Turn>();
    let turn = *turn.read();
    let case = CASE.get().expect("case set before the runner").as_str();
    let root = rect()
        .width(Size::fill())
        .height(Size::fill())
        .background((0, 0, 0));
    match case {
        "startup" | "list_full" => {
            let selected = turn % LIST_ROWS;
            root.child(
                ScrollView::new()
                    .children((0..LIST_ROWS).map(|index| row(index, index == selected))),
            )
        }
        "list_virtual_1k" | "list_virtual_100k" => {
            let count = virtual_count(case);
            let selected = count / 2 + turn % VISIBLE_ROWS;
            let Scroll(controller) = use_consume::<Scroll>();
            root.child(
                VirtualScrollView::new_with_data_controlled(
                    selected,
                    |item, &selected| row(item.index, item.index == selected),
                    controller,
                )
                .length(count)
                .item_size(ROW_HEIGHT),
            )
        }
        "text_paragraphs" => root.child(
            ScrollView::new().child(
                rect()
                    .width(Size::fill())
                    .padding(16.)
                    .spacing(8.)
                    .children((0..PARAGRAPHS).map(|index| {
                        let mut content = paragraph_text(index);
                        if index == EDITED_PARAGRAPH {
                            content.push_str(&format!(" revision {turn}"));
                        }
                        text(content)
                            .key(index)
                            .width(Size::fill())
                            .line_height(1.4)
                    })),
            ),
        ),
        "quad_grid" => {
            let changed = turn % (GRID.0 * GRID.1);
            // Match the CPU grid's clear color in the margin to the right.
            root.background((25, 25, 25)).child(
                rect()
                    .width(Size::px(GRID.0 as f32 * CELL.0))
                    .height(Size::px(GRID.1 as f32 * CELL.1))
                    .background(RenderCallback::new(move |ctx| {
                        let RenderTarget::Background { canvas, .. } = &ctx.target else {
                            unreachable!()
                        };
                        let mut paint = Paint::default();
                        for row in 0..GRID.1 {
                            for column in 0..GRID.0 {
                                let color = if row * GRID.0 + column == changed {
                                    0xffffff
                                } else {
                                    cell_color(row, column)
                                };
                                let (r, g, b) = rgb(color);
                                paint.set_color(SkColor::from_rgb(r, g, b));
                                let cell = SkRect::from_xywh(
                                    column as f32 * CELL.0,
                                    row as f32 * CELL.1,
                                    CELL.0,
                                    CELL.1,
                                );
                                canvas.draw_rect(cell, &paint);
                            }
                        }
                    })),
            )
        }
        _ => unreachable!("cases are checked before the runner starts"),
    }
}

struct Harness {
    runner: TestingRunner,
    turn: State<usize>,
}

impl Harness {
    fn new(case: &str) -> Self {
        CASE.set(case.to_string()).expect("one case per process");
        let (mut runner, turn) = TestingRunner::new(
            app,
            (PIXELS.0, PIXELS.1).into(),
            |runner| {
                runner.provide_root_context(|| {
                    // Scrolled to the middle, as the other sides' virtual lists are.
                    let offset = virtual_count(case) as f32 / 2.0 * ROW_HEIGHT;
                    Scroll(ScrollController::new(0, -(offset as i32)))
                });
                runner.provide_root_context(|| Turn(State::create(0)))
            },
            SCALE_FACTOR,
        );
        let arial = std::fs::read(FONT_PATH).expect("Arial is a macOS system font");
        runner.set_fonts(HashMap::from([("Arial", arial.as_slice())]));
        runner.set_default_fonts(&[Cow::Borrowed("Arial")]);
        Self {
            runner,
            turn: turn.0,
        }
    }

    fn frame(&mut self, turn: usize) {
        *self.turn.write() = turn;
        self.runner.sync_and_update();
        self.runner.render_to_surface();
    }

    /// Saves the last frame as a PNG when `COMPARE_PNG` names a directory.
    fn save_png(&mut self, case: &str) {
        if let Some(dir) = std::env::var_os("COMPARE_PNG") {
            let path = std::path::Path::new(&dir).join(format!("freya_{case}.png"));
            self.runner.render_to_file(&path);
            eprintln!("saved {}", path.display());
        }
    }
}

fn measure(case: &str, harness: &mut Harness) {
    for turn in 0..WARMUP {
        harness.frame(turn);
    }
    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());
    for turn in WARMUP..WARMUP + SAMPLES {
        let (i0, a0) = (rusage()[31], ALLOCATIONS.load(Ordering::Relaxed));
        let t0 = Instant::now();
        harness.frame(turn);
        ms.push(t0.elapsed().as_secs_f64() * 1e3);
        instructions.push(rusage()[31].saturating_sub(i0) as f64 / 1e6);
        allocations.push(ALLOCATIONS.load(Ordering::Relaxed).saturating_sub(a0) as f64);
    }
    println!(
        "freya {case} instructions_m={:.2} ms_p50={:.3} ms_p95={:.3} allocations={:.0} footprint_mb={:.1}",
        percentile(&mut instructions, 0.5),
        percentile(&mut ms, 0.5),
        percentile(&mut ms, 0.95),
        percentile(&mut allocations, 0.5),
        footprint_mb(),
    );
    harness.save_png(case);
}

fn run(case: &str) -> Result<(), Box<dyn std::error::Error>> {
    if !CASES.contains(&case) {
        return Err(format!("unknown case {case}; cases: {}", CASES.join(" ")).into());
    }
    if case == "startup" {
        let to_fixture = ms_since_process_start();
        let t0 = Instant::now();
        let mut harness = Harness::new(case);
        harness.frame(0);
        let first_frame = t0.elapsed().as_secs_f64() * 1e3;
        println!(
            "freya startup process_to_fixture_ms={to_fixture:.1} first_frame_ms={first_frame:.1} process_to_first_frame_ms={:.1} footprint_mb={:.1}",
            ms_since_process_start(),
            footprint_mb()
        );
    } else {
        let mut harness = Harness::new(case);
        measure(case, &mut harness);
    }
    Ok(())
}

/// One case per process: the root component reads its case from a `OnceLock`.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|arg| arg == "--list") {
        println!("{}", CASES.join("\n"));
        return Ok(());
    }
    let named: Vec<String> = std::env::args().skip(1).collect();
    match named.as_slice() {
        [case] => run(case),
        _ => Err(format!("name one case: {}", CASES.join(" ")).into()),
    }
}
