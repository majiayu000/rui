//! Makepad side of the comparison. Prints one line per case, in the format of RUI's
//! `benches/compare_frame.rs`, whose fixtures these match: same content and sizes, a
//! 1440x900 view at scale 2, 14 px Arial text.
//!
//! Makepad has no headless mode: frames only come from its own macOS event loop, which
//! runs the next-frame handlers, the draw event and the Metal repaint on an 8 ms timer.
//! Its Studio mode (`--stdin-loop`) renders into a texture another Makepad process
//! shares over XPC, which a harness cannot stand in for. So this app opens no window:
//! it draws into an offscreen `Pass` with a texture of its own, which Makepad repaints
//! as `DrawPassMode::Texture` (no drawable, no vsync wait), and each pass commits one
//! Metal command buffer without waiting.
//!
//! A frame is everything from one `NextFrame` event to the next: the state change, the
//! draw event (Makepad draws the whole draw list again), the Metal encode and commit,
//! and what Makepad's timer tick does around them. Instructions are the whole
//! process's retired instructions over that span; allocations are counted by this
//! binary's allocator; GPU time comes from the same Metal hook RUI uses,
//! `benchmarks/gpui_compare/gpu_time.rs`. Wall time is not reported: frames are paced
//! by the timer.
//!
//! `cargo run --release -- <case>` runs one case; `--list` lists them.

use makepad_widgets::*;
use std::alloc::{GlobalAlloc, Layout as AllocLayout, System};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[path = "../../gpui_compare/gpu_time.rs"]
mod gpu_time;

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
const VIEWPORT: (f64, f64) = (1440.0, 900.0);
const SCALE_FACTOR: f64 = 2.0;
const LIST_ROWS: usize = 2_000;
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

struct CountingAllocator;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: forwards every call to `System` unchanged; only counts allocations.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: AllocLayout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: AllocLayout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: AllocLayout, new_size: usize) -> *mut u8 {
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

live_design! {
    use link::theme::*;
    use link::shaders::*;
    use link::widgets::*;

    // 14 px: Makepad sizes text in points at 96 dpi.
    ARIAL = {
        font_size: 10.5,
        font_family: {
            latin = font("/System/Library/Fonts/Supplemental/Arial.ttf", 0.0, 0.0)
        }
    }

    RowText = <Label> {
        draw_text: { text_style: <ARIAL> {}, color: #fff }
    }

    Row = <View> {
        width: Fill, height: 28, flow: Right, align: { y: 0.5 },
        show_bg: true, draw_bg: { color: #1a202c }
        title = <RowText> {}
        <Filler> {}
        time = <RowText> {}
    }

    Paragraph = <Label> {
        width: Fill,
        draw_text: { text_style: <ARIAL> { line_spacing: 1.4 }, color: #fff }
    }

    pub GridBase = {{Grid}} {}

    App = {{App}} {
        list: <FlatList> {
            width: Fill, height: Fill, flow: Down,
            Row = <Row> {}
        }
        virtual_list: <PortalList> {
            width: Fill, height: Fill, flow: Down,
            Row = <Row> {}
        }
        paragraphs: <FlatList> {
            width: Fill, height: Fill, flow: Down, padding: 16, spacing: 8,
            Paragraph = <Paragraph> {}
        }
        grid: <GridBase> {
            width: 1400, height: 900,
            draw_cell: { color: #fff }
        }
    }
}

fn cell_color(row: usize, column: usize) -> Vec4 {
    vec4(
        (column * 255 / GRID.0) as f32 / 255.0,
        (row * 255 / GRID.1) as f32 / 255.0,
        0x60 as f32 / 255.0,
        1.0,
    )
}

/// The grid as one widget that draws all 12 000 cells with one `DrawColor` each
/// frame, the changed cell white.
#[derive(Live, LiveHook, Widget)]
pub struct Grid {
    #[walk]
    walk: Walk,
    #[redraw]
    #[live]
    draw_cell: DrawColor,
    #[rust]
    changed: usize,
}

impl Widget for Grid {
    fn draw_walk(&mut self, cx: &mut Cx2d, _scope: &mut Scope, walk: Walk) -> DrawStep {
        let rect = cx.walk_turtle(walk);
        for row in 0..GRID.1 {
            for column in 0..GRID.0 {
                self.draw_cell.color = if row * GRID.0 + column == self.changed {
                    vec4(1.0, 1.0, 1.0, 1.0)
                } else {
                    cell_color(row, column)
                };
                self.draw_cell.draw_abs(
                    cx,
                    Rect {
                        pos: rect.pos + dvec2(column as f64 * CELL.0, row as f64 * CELL.1),
                        size: dvec2(CELL.0, CELL.1),
                    },
                );
            }
        }
        DrawStep::done()
    }

    fn handle_event(&mut self, _cx: &mut Cx, _event: &Event, _scope: &mut Scope) {}
}

/// Paragraph `index`: 8 to 127 words, the same on both sides.
fn paragraph(index: usize) -> String {
    let words = 8 + (index * 37) % 120;
    (0..words)
        .map(|word| WORDS[(index * 7 + word * 3) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

fn row_color(selected: bool) -> Vec4 {
    if selected {
        vec4(
            0x2d as f32 / 255.0,
            0x37 as f32 / 255.0,
            0x48 as f32 / 255.0,
            1.0,
        )
    } else {
        vec4(
            0x1a as f32 / 255.0,
            0x20 as f32 / 255.0,
            0x2c as f32 / 255.0,
            1.0,
        )
    }
}

/// Fills a row the first time it is drawn, and sets its background when its
/// selection changes.
fn draw_row(cx: &mut Cx2d, row: &WidgetRef, index: usize, selected: bool, fresh: bool) {
    if fresh {
        row.label(id!(title))
            .set_text(cx, &format!("task {index}: fix the failing check"));
        row.label(id!(time))
            .set_text(cx, &format!("{} min", index % 60));
    }
    let color = row_color(selected);
    row.apply_over(cx, live! { draw_bg: { color: (color) } });
    row.draw_all(cx, &mut Scope::empty());
}

/// Draw calls and instances in draw list `id` and the lists nested in it.
fn draw_stats(cx: &Cx, id: DrawListId) -> (usize, usize) {
    let items = &cx.draw_lists[id].draw_items;
    let (mut calls, mut instances) = (0, 0);
    for index in 0..items.len() {
        let item = &items[index];
        if let Some(sub) = item.sub_list() {
            let (c, i) = draw_stats(cx, sub);
            calls += c;
            instances += i;
        } else if let Some(call) = item.draw_call() {
            let floats = item.instances.as_ref().map_or(0, Vec::len);
            if floats > 0 {
                calls += 1;
                instances += floats / call.total_instance_slots.max(1);
            }
        }
    }
    (calls, instances)
}

/// The measured span of frames and what it has collected.
#[derive(Default)]
struct Meter {
    turn: usize,
    /// Draw calls and instances of the last frame drawn.
    draws: (usize, usize),
    draw_calls: Vec<f64>,
    instances: Vec<f64>,
    last: Option<(u64, u64)>,
    instructions: Vec<f64>,
    allocations: Vec<f64>,
}

#[derive(Live, LiveHook)]
pub struct App {
    #[live]
    list: WidgetRef,
    #[live]
    virtual_list: WidgetRef,
    #[live]
    paragraphs: WidgetRef,
    #[live]
    grid: WidgetRef,
    #[rust]
    case: String,
    #[rust]
    target: Option<(Pass, Texture, DrawList2d)>,
    #[rust]
    meter: Meter,
    #[rust]
    started: Option<Instant>,
    /// For each row of the full list, whether it was drawn selected last frame.
    #[rust]
    drawn_selected: Vec<Option<bool>>,
    #[rust]
    paragraphs_filled: bool,
}

impl LiveRegister for App {
    fn live_register(cx: &mut Cx) {
        makepad_widgets::live_design(cx);
    }
}

impl App {
    fn selected(&self) -> usize {
        let turn = self.meter.turn;
        match self.case.as_str() {
            "list_virtual_1k" => 500 + turn % VISIBLE_ROWS,
            "list_virtual_100k" => 50_000 + turn % VISIBLE_ROWS,
            _ => turn % LIST_ROWS,
        }
    }

    fn draw(&mut self, cx: &mut Cx2d) {
        let (pass, texture, mut draw_list) = self.target.take().expect("pass made at startup");
        cx.begin_pass(&pass, Some(SCALE_FACTOR));
        draw_list.begin_always(cx);
        cx.begin_pass_sized_turtle(Layout::flow_down());
        let scope = &mut Scope::empty();
        let selected = self.selected();
        match self.case.as_str() {
            "list_full" | "startup" => {
                while let Some(item) = self.list.draw_walk(cx, scope, Walk::fill()).step() {
                    if let Some(mut list) = item.as_flat_list().borrow_mut() {
                        for index in 0..LIST_ROWS {
                            let is_selected = index == selected;
                            let last = self.drawn_selected[index];
                            let Some(row) = list.item(cx, LiveId(index as u64), live_id!(Row))
                            else {
                                continue;
                            };
                            if last != Some(is_selected) {
                                draw_row(cx, &row, index, is_selected, last.is_none());
                                self.drawn_selected[index] = Some(is_selected);
                            } else {
                                row.draw_all(cx, scope);
                            }
                        }
                    }
                }
            }
            "list_virtual_1k" | "list_virtual_100k" => {
                let count = if self.case == "list_virtual_1k" {
                    1_000
                } else {
                    100_000
                };
                while let Some(item) = self.virtual_list.draw_walk(cx, scope, Walk::fill()).step() {
                    if let Some(mut list) = item.as_portal_list().borrow_mut() {
                        list.set_item_range(cx, 0, count);
                        while let Some(index) = list.next_visible_item(cx) {
                            let row = list.item(cx, index, live_id!(Row));
                            draw_row(cx, &row, index, index == selected, true);
                        }
                    }
                }
            }
            "text_paragraphs" => {
                let revision = self.meter.turn;
                let filled = self.paragraphs_filled;
                while let Some(item) = self.paragraphs.draw_walk(cx, scope, Walk::fill()).step() {
                    if let Some(mut list) = item.as_flat_list().borrow_mut() {
                        for index in 0..PARAGRAPHS {
                            let Some(label) =
                                list.item(cx, LiveId(index as u64), live_id!(Paragraph))
                            else {
                                continue;
                            };
                            if index == EDITED_PARAGRAPH {
                                label.set_text(
                                    cx,
                                    &format!("{} revision {revision}", paragraph(index)),
                                );
                            } else if !filled {
                                label.set_text(cx, &paragraph(index));
                            }
                            label.draw_all(cx, scope);
                        }
                    }
                }
                self.paragraphs_filled = true;
            }
            "quad_grid" => {
                if let Some(mut grid) = self.grid.borrow_mut::<Grid>() {
                    grid.changed = self.meter.turn % (GRID.0 * GRID.1);
                }
                self.grid.draw_all(cx, scope);
            }
            other => panic!("unknown case {other}; cases: {}", CASES.join(" ")),
        }
        cx.end_pass_sized_turtle();
        draw_list.end(cx);
        cx.end_pass(&pass);
        self.meter.draws = draw_stats(cx, draw_list.id());
        self.target = Some((pass, texture, draw_list));
    }

    /// Called at the start of every frame: closes the previous frame's span.
    fn next_frame(&mut self, cx: &mut Cx) {
        let now = (rusage()[31], ALLOCATIONS.load(Ordering::Relaxed));
        if self.case == "startup" {
            if self.meter.turn == 1 {
                let first_frame = self.started.expect("set at startup").elapsed();
                println!(
                    "makepad startup first_frame_ms={:.1} process_to_first_frame_ms={:.1} footprint_mb={:.1}",
                    first_frame.as_secs_f64() * 1e3,
                    ms_since_process_start(),
                    footprint_mb()
                );
                std::process::exit(0);
            }
        } else if let Some((i0, a0)) = self.meter.last
            && self.meter.turn > WARMUP
        {
            self.meter
                .instructions
                .push(now.0.saturating_sub(i0) as f64 / 1e6);
            self.meter.allocations.push(now.1.saturating_sub(a0) as f64);
            self.meter.draw_calls.push(self.meter.draws.0 as f64);
            self.meter.instances.push(self.meter.draws.1 as f64);
        }
        if self.meter.instructions.len() == SAMPLES {
            self.report();
        }
        if self.meter.turn == WARMUP {
            gpu_time::take();
        }
        gpu_time::set_frame(self.meter.turn);
        self.meter.last = Some(now);
        self.meter.turn += 1;
        cx.redraw_all();
        cx.new_next_frame();
    }

    fn report(&mut self) -> ! {
        gpu_time::set_frame(gpu_time::OUTSIDE_SAMPLE);
        let footprint = footprint_mb();
        std::thread::sleep(std::time::Duration::from_millis(100));
        // Each span's commit carries the tag its `NextFrame` set: the sampled spans are
        // the frames tagged WARMUP .. WARMUP + SAMPLES.
        let frames = WARMUP..WARMUP + SAMPLES;
        let (gpu_p50, gpu_p95) = match gpu_time::take_frames(frames) {
            Some(mut gpu_ms) => (percentile(&mut gpu_ms, 0.5), percentile(&mut gpu_ms, 0.95)),
            None => {
                eprintln!("makepad {}: a frame completed no command buffer", self.case);
                (f64::NAN, f64::NAN)
            }
        };
        println!(
            "makepad {} instructions_m={:.2} allocations={:.0} footprint_mb={footprint:.1} draw_calls={:.0} instances={:.0} gpu_ms_p50={gpu_p50:.3} gpu_ms_p95={gpu_p95:.3}",
            self.case,
            percentile(&mut self.meter.instructions, 0.5),
            percentile(&mut self.meter.allocations, 0.5),
            percentile(&mut self.meter.draw_calls, 0.5),
            percentile(&mut self.meter.instances, 0.5),
        );
        std::process::exit(0);
    }
}

impl AppMain for App {
    fn handle_event(&mut self, cx: &mut Cx, event: &Event) {
        match event {
            Event::Startup => {
                self.started = Some(Instant::now());
                self.case = std::env::args()
                    .nth(1)
                    .unwrap_or_else(|| "list_full".into());
                if self.case == "--list" {
                    println!("{}", CASES.join("\n"));
                    std::process::exit(0);
                }
                if !CASES.contains(&self.case.as_str()) {
                    eprintln!("unknown case {}; cases: {}", self.case, CASES.join(" "));
                    std::process::exit(2);
                }
                gpu_time::install();
                let pass = Pass::new_with_name(cx, "makepad_compare");
                pass.set_size(cx, dvec2(VIEWPORT.0, VIEWPORT.1));
                let texture = Texture::new_with_format(
                    cx,
                    TextureFormat::RenderBGRAu8 {
                        size: TextureSize::Auto,
                        initial: true,
                    },
                );
                pass.add_color_texture(
                    cx,
                    &texture,
                    PassClearColor::ClearWith(vec4(0.0, 0.0, 0.0, 1.0)),
                );
                let draw_list = DrawList2d::new(cx);
                self.target = Some((pass, texture, draw_list));
                self.drawn_selected = vec![None; LIST_ROWS];
                if let Some(count) = match self.case.as_str() {
                    "list_virtual_1k" => Some(1_000),
                    "list_virtual_100k" => Some(100_000),
                    _ => None,
                } {
                    self.virtual_list
                        .as_portal_list()
                        .set_first_id_and_scroll(count / 2, 0.0);
                }
                cx.new_next_frame();
            }
            Event::NextFrame(_) => self.next_frame(cx),
            Event::Draw(draw) => {
                let mut cx_draw = CxDraw::new(cx, draw);
                let cx = &mut Cx2d::new(&mut cx_draw);
                self.draw(cx);
            }
            _ => {}
        }
    }
}

app_main!(App);

fn main() {
    app_main();
}
