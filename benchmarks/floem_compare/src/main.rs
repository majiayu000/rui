//! Floem side of the comparison. Prints one line per case, in the format of RUI's
//! `benches/compare_frame.rs`, whose fixtures these match: same content and sizes, a
//! 1440x900 window, 14 px Arial text.
//!
//! Floem 0.2 cannot draw offscreen: its renderer is built on a window's surface and
//! its window handle is private to the crate. So this harness opens a real 1440x900
//! window (at the display's scale, 2 on this machine) and runs Floem's own event loop:
//! each frame is Floem's update, style, layout and paint passes, vger's encode and
//! submit, and the surface present, which waits for the display.
//!
//! A frame is measured from one paint to the next. A 1x1 probe view painted last in
//! the window marks each paint; it schedules the next change with `exec_after(0)`,
//! and the timer, the change and every pass that follows count to the next frame.
//! Instructions are the whole process's retired instructions, the event loop and
//! present included; allocations are counted by this binary's allocator; GPU time
//! comes from the Metal hook RUI uses, `benchmarks/gpui_compare/gpu_time.rs`, summed
//! over the command buffers a frame commits. Wall time is bound by the display's
//! refresh, so it is not comparable with the offscreen sides.
//!
//! Floem is fine-grained reactive: a change reruns only the closures that read the
//! signal it set. Its views are built once; there is no rebuild of the whole view.
//!
//! `cargo run --release -- <case>` runs one case, `--list` lists them.

use floem::kurbo::{Point, Rect};
use floem::peniko::Color;
use floem::prelude::*;
use floem::reactive::{create_effect, create_memo};
use floem::views::{VirtualDirection, VirtualItemSize, VirtualVector, virtual_stack};
use floem::window::WindowConfig;
use floem::{AnyView, Application, View, ViewId, action::exec_after, context::PaintCx};
use floem_renderer::Renderer;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[path = "../../gpui_compare/gpu_time.rs"]
mod gpu_time;

const CASES: [&str; 7] = [
    "startup",
    "list_full",
    "list_virtual_1k",
    "list_virtual_100k",
    "text_paragraphs",
    "quad_grid",
    "empty",
];
const WARMUP: usize = 10;
const GPU_SETTLE: Duration = Duration::from_millis(100);
const SAMPLES: usize = 60;
const VIEWPORT: (f64, f64) = (1440.0, 900.0);
const LIST_ROWS: usize = 2_000;
const ROW_HEIGHT: f64 = 28.0;
const VISIBLE_ROWS: usize = 32;
const FONT_SIZE: f32 = 14.0;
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

fn hex(color: u32) -> Color {
    Color::rgb8((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

fn text_style(s: floem::style::Style) -> floem::style::Style {
    s.font_family("Arial".to_string())
        .font_size(FONT_SIZE)
        .color(Color::WHITE)
}

/// One row: a 28 px box with a background, a title on the left and a time on the
/// right. Its background reads `selected`, so only rows whose selection changed
/// restyle.
fn row(index: usize, selected: impl Fn() -> bool + 'static) -> impl IntoView {
    h_stack((
        text(format!("task {index}: fix the failing check")).style(text_style),
        text(format!("{} min", index % 60)).style(text_style),
    ))
    .style(move |s| {
        s.width_full()
            .height(ROW_HEIGHT)
            .items_center()
            .justify_between()
            .background(hex(if selected() { 0x2d3748 } else { 0x1a202c }))
    })
}

/// Paragraph `index`: 8 to 127 words, the same on both sides.
fn paragraph(index: usize) -> String {
    let words = 8 + (index * 37) % 120;
    (0..words)
        .map(|word| WORDS[(index * 7 + word * 3) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

fn cell_color(row: usize, column: usize) -> u32 {
    (((column * 255 / GRID.0) as u32) << 16) | (((row * 255 / GRID.1) as u32) << 8) | 0x60
}

/// The grid: a view that fills every cell each paint, the changed one white. Floem
/// 0.2 has no canvas view; a custom view's `paint` is how it draws shapes.
struct Grid {
    id: ViewId,
    changed: RwSignal<usize>,
}

impl View for Grid {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, cx: &mut PaintCx) {
        let changed = self.changed.get_untracked();
        for row in 0..GRID.1 {
            for column in 0..GRID.0 {
                let color = if row * GRID.0 + column == changed {
                    0xffffff
                } else {
                    cell_color(row, column)
                };
                let origin = Point::new(column as f64 * CELL.0, row as f64 * CELL.1);
                let rect = Rect::from_origin_size(origin, CELL);
                cx.fill(&rect, hex(color), 0.0);
            }
        }
    }
}

/// The rows of a virtual list: just their indices.
struct Rows(usize);

impl VirtualVector<usize> for Rows {
    fn total_len(&self) -> usize {
        self.0
    }

    fn slice(&mut self, range: Range<usize>) -> impl Iterator<Item = usize> {
        range
    }
}

/// Counts and times the frames between paints.
struct Recorder {
    case: &'static str,
    frame: usize,
    turn: RwSignal<usize>,
    start: (u64, u64, Instant),
    ms: Vec<f64>,
    instructions: Vec<f64>,
    allocations: Vec<f64>,
}

impl Recorder {
    fn mark() -> (u64, u64, Instant) {
        (
            rusage()[31],
            ALLOCATIONS.load(Ordering::Relaxed),
            Instant::now(),
        )
    }

    /// Called at the end of each paint pass.
    fn painted(recorder: &Rc<RefCell<Self>>) {
        let mut this = recorder.borrow_mut();
        let frame = this.frame;
        if this.case == "startup" {
            if frame == 0 {
                // The first frame is submitted and presented after this paint pass.
                exec_after(Duration::ZERO, move |_| {
                    println!(
                        "floem startup process_to_first_frame_ms={:.1} footprint_mb={:.1}",
                        ms_since_process_start(),
                        footprint_mb()
                    );
                    floem::quit_app();
                });
            }
            this.frame += 1;
            return;
        }
        if frame > WARMUP {
            let (i0, a0, t0) = this.start;
            this.ms.push(t0.elapsed().as_secs_f64() * 1e3);
            this.instructions
                .push(rusage()[31].saturating_sub(i0) as f64 / 1e6);
            this.allocations
                .push(ALLOCATIONS.load(Ordering::Relaxed).saturating_sub(a0) as f64);
        }
        if frame == WARMUP + SAMPLES {
            this.report();
            // Floem cannot read its frame back: `COMPARE_HOLD` keeps the window
            // open on the last frame so it can be checked by eye.
            if std::env::var_os("COMPARE_HOLD").is_none() {
                floem::quit_app();
            }
            return;
        }
        if frame == WARMUP {
            drop(this);
            std::thread::sleep(GPU_SETTLE);
            gpu_time::take();
            this = recorder.borrow_mut();
        }
        // Buffers committed from here to the next paint belong to the next frame.
        gpu_time::set_frame(frame + 1);
        this.frame += 1;
        this.start = Self::mark();
        let turn = this.turn;
        exec_after(Duration::ZERO, move |_| turn.set(frame + 1));
    }

    fn report(&mut self) {
        let footprint = footprint_mb();
        std::thread::sleep(GPU_SETTLE);
        let frames = WARMUP + 1..WARMUP + SAMPLES + 1;
        let (gpu_p50, gpu_p95) = match gpu_time::take_frames(frames) {
            Some(mut gpu_ms) => (percentile(&mut gpu_ms, 0.5), percentile(&mut gpu_ms, 0.95)),
            None => {
                eprintln!(
                    "floem {}: a frame completed no command buffer; GPU time not reported",
                    self.case
                );
                (f64::NAN, f64::NAN)
            }
        };
        println!(
            "floem {} instructions_m={:.2} ms_p50={:.3} ms_p95={:.3} allocations={:.0} footprint_mb={footprint:.1} gpu_ms_p50={gpu_p50:.3} gpu_ms_p95={gpu_p95:.3}",
            self.case,
            percentile(&mut self.instructions, 0.5),
            percentile(&mut self.ms, 0.5),
            percentile(&mut self.ms, 0.95),
            percentile(&mut self.allocations, 0.5),
        );
    }
}

/// The view painted last: it reports each paint to the recorder.
struct Probe {
    id: ViewId,
    recorder: Rc<RefCell<Recorder>>,
}

impl View for Probe {
    fn id(&self) -> ViewId {
        self.id
    }

    fn paint(&mut self, _cx: &mut PaintCx) {
        Recorder::painted(&self.recorder);
    }
}

fn fixture(case: &'static str, turn: RwSignal<usize>) -> AnyView {
    match case {
        "startup" | "list_full" => {
            // One selection signal per row, as a Floem app keeps per-row state: a
            // frame flips two of them.
            let selected: Rc<Vec<RwSignal<bool>>> = Rc::new(
                (0..LIST_ROWS)
                    .map(|index| RwSignal::new(index == 0))
                    .collect(),
            );
            let rows = v_stack_from_iter((0..LIST_ROWS).map(|index| {
                let flag = selected[index];
                row(index, move || flag.get())
            }))
            .style(|s| s.width_full());
            create_effect(move |previous: Option<usize>| {
                let now = turn.get() % LIST_ROWS;
                if let Some(previous) = previous {
                    selected[previous].set(false);
                }
                selected[now].set(true);
                now
            });
            scroll(rows).style(|s| s.size_full()).into_any()
        }
        "list_virtual_1k" | "list_virtual_100k" => {
            let count = if case == "list_virtual_1k" {
                1_000
            } else {
                100_000
            };
            let selected = create_memo(move |_| count / 2 + turn.get() % VISIBLE_ROWS);
            let list = virtual_stack(
                VirtualDirection::Vertical,
                VirtualItemSize::Fixed(Box::new(|| ROW_HEIGHT)),
                move || Rows(count),
                |index| *index,
                move |index| row(index, move || selected.get() == index),
            )
            .style(|s| s.flex_col().width_full());
            let offset = count as f64 / 2.0 * ROW_HEIGHT;
            scroll(list)
                .scroll_to(move || Some(Point::new(0.0, offset)))
                .style(|s| s.size_full())
                .into_any()
        }
        "text_paragraphs" => {
            let paragraphs = v_stack_from_iter((0..PARAGRAPHS).map(|index| {
                if index == EDITED_PARAGRAPH {
                    label(move || format!("{} revision {}", paragraph(index), turn.get()))
                        .style(|s| text_style(s).line_height(1.4).width_full())
                        .into_any()
                } else {
                    text(paragraph(index))
                        .style(|s| text_style(s).line_height(1.4).width_full())
                        .into_any()
                }
            }))
            .style(|s| s.width_full().padding(16.0).gap(8.0));
            scroll(paragraphs).style(|s| s.size_full()).into_any()
        }
        "quad_grid" => {
            let id = ViewId::new();
            let changed = RwSignal::new(0);
            create_effect(move |_| {
                changed.set(turn.get() % (GRID.0 * GRID.1));
                id.request_paint();
            });
            Grid { id, changed }
                .style(|s| {
                    s.width(GRID.0 as f64 * CELL.0)
                        .height(GRID.1 as f64 * CELL.1)
                })
                .into_any()
        }
        // Nothing but the black window: what the event loop, timer, paint pass and
        // present cost without a fixture.
        "empty" => empty().into_any(),
        _ => unreachable!("cases are checked before the window opens"),
    }
}

fn root(case: &'static str) -> impl IntoView {
    gpu_time::install();
    let turn = RwSignal::new(0);
    let recorder = Rc::new(RefCell::new(Recorder {
        case,
        frame: 0,
        turn,
        start: Recorder::mark(),
        ms: Vec::new(),
        instructions: Vec::new(),
        allocations: Vec::new(),
    }));
    let probe_id = ViewId::new();
    if case == "empty" {
        // No fixture reads the turn, so the probe asks for each frame itself.
        create_effect(move |_| {
            turn.track();
            probe_id.request_paint();
        });
    }
    let probe = Probe {
        id: probe_id,
        recorder,
    }
    .style(|s| s.absolute().size(1.0, 1.0).z_index(1));
    stack((fixture(case, turn), probe)).style(|s| s.size_full().background(Color::BLACK))
}

/// One case per process: a window and its event loop.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|arg| arg == "--list") {
        println!("{}", CASES.join("\n"));
        return Ok(());
    }
    let named: Vec<String> = std::env::args().skip(1).collect();
    let [case] = named.as_slice() else {
        return Err(format!("name one case: {}", CASES.join(" ")).into());
    };
    let Some(&case) = CASES.iter().find(|known| *known == case) else {
        return Err(format!("unknown case {case}; cases: {}", CASES.join(" ")).into());
    };
    Application::new()
        .window(
            move |_| root(case),
            Some(
                WindowConfig::default()
                    .size((VIEWPORT.0, VIEWPORT.1))
                    .title("floem_compare"),
            ),
        )
        .run();
    Ok(())
}
