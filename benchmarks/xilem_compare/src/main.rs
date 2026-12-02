//! Masonry side of the comparison: the widget layer Xilem 0.4 renders through.
//! Prints one line per case, in the format of RUI's `benches/compare_frame.rs`, whose
//! fixtures these match: same content and sizes, a 1440x900 window at scale 2, 14 px
//! Arial text.
//!
//! Xilem's own view layer is not driven here: its `ViewCtx` can only be made inside
//! `masonry_winit`'s event loop. Each frame instead changes one thing by editing the
//! widgets directly, as Xilem's rebuild does once it has diffed the views, then does
//! what `masonry_winit` does for a redraw: `RenderRoot::redraw` (update, layout and
//! paint passes into a Vello `Scene`) and `vello::Renderer::render_to_texture` into an
//! offscreen texture, submitting without waiting. The blit from that texture to the
//! window's surface is left out.
//!
//! `cargo run --release -- <case>...` runs the named cases, `--list` lists them.
//! Instructions are the whole process's retired instructions; allocations are counted
//! by this binary's allocator; GPU time comes from the Metal hook RUI uses,
//! `benchmarks/gpui_compare/gpu_time.rs`, summed over the command buffers wgpu commits
//! for a frame.

use masonry::app::{RenderRoot, RenderRootOptions, RenderRootSignal, WindowSizePolicy};
use masonry::core::{
    AccessCtx, BoxConstraints, ChildrenIds, LayoutCtx, NewWidget, NoAction, PaintCtx,
    PropertiesMut, PropertiesRef, RegisterCtx, StyleProperty, Widget, WidgetId,
};
use masonry::dpi::PhysicalSize;
use masonry::kurbo::{Affine, Rect, Size};
use masonry::parley::style::{FontFamily, FontStack, LineHeight};
use masonry::peniko::{Color, Fill};
use masonry::properties::types::{CrossAxisAlignment, Length};
use masonry::properties::{Background, LineBreaking, Padding};
use masonry::vello::{self, AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};
use masonry::widgets::{Flex, Label, Portal, SizedBox, VirtualScroll, VirtualScrollAction};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Instant;
use vello::wgpu;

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
const GPU_SETTLE: std::time::Duration = std::time::Duration::from_millis(100);
const SAMPLES: usize = 60;
const SCALE_FACTOR: f64 = 2.0;
const PIXELS: (u32, u32) = (2880, 1800);
const LIST_ROWS: usize = 2_000;
const ROW_HEIGHT: f64 = 28.0;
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
    Color::from_rgb8((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

fn row_color(selected: bool) -> Background {
    Background::Color(hex(if selected { 0x2d3748 } else { 0x1a202c }))
}

fn label(text: String) -> Label {
    Label::new(text)
        .with_style(StyleProperty::FontStack(FontStack::Single(
            FontFamily::Named("Arial".into()),
        )))
        .with_style(StyleProperty::FontSize(FONT_SIZE))
}

/// One row: a 28 px box with a background around a title on the left and a time on
/// the right.
fn row_widget(index: usize, id: WidgetId) -> NewWidget<SizedBox> {
    let content = Flex::row()
        .with_child(NewWidget::new(label(format!(
            "task {index}: fix the failing check"
        ))))
        .with_flex_spacer(1.0)
        .with_child(NewWidget::new(label(format!("{} min", index % 60))));
    let mut row = NewWidget::new_with_id(
        SizedBox::new(NewWidget::new(content))
            .height(Length::px(ROW_HEIGHT))
            .expand_width(),
        id,
    );
    row.properties.insert(row_color(false));
    row
}

/// Paragraph `index`: 8 to 127 words, the same on both sides.
fn paragraph(index: usize) -> String {
    let words = 8 + (index * 37) % 120;
    (0..words)
        .map(|word| WORDS[(index * 7 + word * 3) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

fn paragraph_widget(content: String, id: WidgetId) -> NewWidget<Label> {
    let mut widget = NewWidget::new_with_id(
        label(content).with_style(StyleProperty::LineHeight(LineHeight::FontSizeRelative(1.4))),
        id,
    );
    widget.properties.insert(LineBreaking::WordWrap);
    widget
}

fn cell_color(row: usize, column: usize) -> u32 {
    (((column * 255 / GRID.0) as u32) << 16) | (((row * 255 / GRID.1) as u32) << 8) | 0x60
}

/// The grid: a widget that fills every cell into the scene each paint, the changed
/// one white. Masonry has no canvas widget; this is how its own examples draw.
struct Grid {
    changed: usize,
}

impl Widget for Grid {
    type Action = NoAction;

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn layout(
        &mut self,
        _ctx: &mut LayoutCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        bc: &BoxConstraints,
    ) -> Size {
        bc.constrain(Size::new(GRID.0 as f64 * CELL.0, GRID.1 as f64 * CELL.1))
    }

    fn paint(&mut self, _ctx: &mut PaintCtx<'_>, _props: &PropertiesRef<'_>, scene: &mut Scene) {
        for row in 0..GRID.1 {
            for column in 0..GRID.0 {
                let color = if row * GRID.0 + column == self.changed {
                    0xffffff
                } else {
                    cell_color(row, column)
                };
                let origin = (column as f64 * CELL.0, row as f64 * CELL.1);
                let rect = Rect::from_origin_size(origin, CELL);
                scene.fill(Fill::NonZero, Affine::IDENTITY, hex(color), None, &rect);
            }
        }
    }

    fn accessibility_role(&self) -> masonry::accesskit::Role {
        masonry::accesskit::Role::Canvas
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        _node: &mut masonry::accesskit::Node,
    ) {
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }
}

/// What one window keeps across frames: the widget tree, the device and renderer.
struct Harness {
    root: RenderRoot,
    signals: mpsc::Receiver<RenderRootSignal>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    scene: Scene,
    texture: wgpu::Texture,
    target: wgpu::TextureView,
}

impl Harness {
    fn new(root_widget: NewWidget<dyn Widget>) -> Result<Self, Box<dyn std::error::Error>> {
        let (sender, signals) = mpsc::channel();
        let mut root = RenderRoot::new(
            root_widget,
            move |signal| {
                let _ = sender.send(signal);
            },
            RenderRootOptions {
                default_properties: Arc::new(masonry::theme::default_property_set()),
                use_system_fonts: true,
                size_policy: WindowSizePolicy::User,
                size: PhysicalSize::new(PIXELS.0, PIXELS.1),
                scale_factor: SCALE_FACTOR,
                test_font: None,
            },
        );
        let arial = std::fs::read(FONT_PATH).expect("Arial is a macOS system font");
        root.register_fonts(masonry::peniko::Blob::new(Arc::new(arial)));
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..Default::default()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
        // What `masonry_winit` asks for.
        let renderer = Renderer::new(
            &device,
            RendererOptions {
                antialiasing_support: AaSupport::area_only(),
                ..Default::default()
            },
        )?;
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("xilem_compare target"),
            size: wgpu::Extent3d {
                width: PIXELS.0,
                height: PIXELS.1,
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
        Ok(Self {
            root,
            signals,
            device,
            queue,
            renderer,
            scene: Scene::new(),
            texture,
            target,
        })
    }

    fn frame(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let (scene, _) = self.root.redraw();
        // As `masonry_winit` does: the scene is in logical pixels.
        self.scene.reset();
        self.scene.append(&scene, Some(Affine::scale(SCALE_FACTOR)));
        let params = RenderParams {
            base_color: Color::BLACK,
            width: PIXELS.0,
            height: PIXELS.1,
            antialiasing_method: AaConfig::Area,
        };
        self.renderer.render_to_texture(
            &self.device,
            &self.queue,
            &self.scene,
            &self.target,
            &params,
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
        let row = PIXELS.0 * 4;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("xilem_compare readback"),
            size: u64::from(row * PIXELS.1),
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
        self.device.poll(wgpu::PollType::Wait)?;
        let pixels = buffer.slice(..).get_mapped_range().to_vec();
        let path = std::path::Path::new(&dir).join(format!("masonry_{case}.png"));
        image::save_buffer(&path, &pixels, PIXELS.0, PIXELS.1, image::ColorType::Rgba8)?;
        eprintln!("saved {}", path.display());
        Ok(())
    }

    /// Answers the `VirtualScroll`'s requests for rows, as an app driver does.
    fn load_rows(&mut self, scroll: WidgetId, selected: usize) {
        while let Ok(signal) = self.signals.try_recv() {
            let RenderRootSignal::Action(action, id) = signal else {
                continue;
            };
            if id != scroll {
                continue;
            }
            let Ok(action) = action.downcast::<VirtualScrollAction>() else {
                continue;
            };
            self.root.edit_widget(scroll, |mut widget| {
                let mut scroll = widget.downcast::<VirtualScroll>();
                VirtualScroll::will_handle_action(&mut scroll, &action);
                for index in action.old_active.clone() {
                    if !action.target.contains(&index) {
                        VirtualScroll::remove_child(&mut scroll, index);
                    }
                }
                for index in action.target.clone() {
                    if !action.old_active.contains(&index) {
                        let mut row = row_widget(index as usize, WidgetId::next());
                        if index as usize == selected {
                            row.properties.insert(row_color(true));
                        }
                        VirtualScroll::add_child(&mut scroll, index, row.erased());
                    }
                }
            });
        }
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
    let footprint = footprint_mb();
    std::thread::sleep(GPU_SETTLE);
    // A frame's GPU time is the busy time the command buffers committed in it add
    // together.
    let (gpu_p50, gpu_p95) = match gpu_time::take_frames(WARMUP..WARMUP + SAMPLES) {
        Some(mut gpu_ms) => (percentile(&mut gpu_ms, 0.5), percentile(&mut gpu_ms, 0.95)),
        None => {
            eprintln!("masonry {case}: a frame completed no command buffer; GPU time not reported");
            (f64::NAN, f64::NAN)
        }
    };
    println!(
        "masonry {case} instructions_m={:.2} ms_p50={:.3} ms_p95={:.3} allocations={:.0} footprint_mb={footprint:.1} gpu_ms_p50={gpu_p50:.3} gpu_ms_p95={gpu_p95:.3}",
        percentile(&mut instructions, 0.5),
        percentile(&mut ms, 0.5),
        percentile(&mut ms, 0.95),
        percentile(&mut allocations, 0.5),
    );
    harness.save_png(case)
}

/// The 2000-row list in a `Portal`, and the ids of its rows.
fn list() -> (NewWidget<dyn Widget>, Vec<WidgetId>) {
    let ids: Vec<WidgetId> = (0..LIST_ROWS).map(|_| WidgetId::next()).collect();
    let column = ids.iter().enumerate().fold(
        Flex::column()
            .cross_axis_alignment(CrossAxisAlignment::Fill)
            .with_gap(Length::ZERO),
        |column, (index, &id)| column.with_child(row_widget(index, id)),
    );
    let portal = Portal::new(NewWidget::new(column)).constrain_horizontal(true);
    (NewWidget::new(portal).erased(), ids)
}

fn select(harness: &mut Harness, ids: &[WidgetId], previous: usize, selected: usize) {
    harness.root.edit_widget(ids[previous], |mut row| {
        row.insert_prop(row_color(false));
    });
    harness.root.edit_widget(ids[selected], |mut row| {
        row.insert_prop(row_color(true));
    });
}

fn run(case: &str) -> Result<(), Box<dyn std::error::Error>> {
    match case {
        "startup" => {
            let to_fixture = ms_since_process_start();
            let t0 = Instant::now();
            let (root, _) = list();
            let mut harness = Harness::new(root)?;
            harness.frame()?;
            let first_frame = t0.elapsed().as_secs_f64() * 1e3;
            println!(
                "masonry startup process_to_fixture_ms={to_fixture:.1} first_frame_ms={first_frame:.1} process_to_first_frame_ms={:.1} footprint_mb={:.1}",
                ms_since_process_start(),
                footprint_mb()
            );
        }
        "list_full" => {
            let (root, ids) = list();
            let mut harness = Harness::new(root)?;
            harness.frame()?;
            measure(case, &mut harness, |harness, turn| {
                let selected = turn % LIST_ROWS;
                select(harness, &ids, (turn + LIST_ROWS - 1) % LIST_ROWS, selected);
                harness.frame()
            })?;
        }
        "list_virtual_1k" | "list_virtual_100k" => {
            let count = if case == "list_virtual_1k" {
                1_000
            } else {
                100_000
            };
            let scroll = WidgetId::next();
            let widget = VirtualScroll::new(count as i64 / 2).with_valid_range(0..count as i64);
            let mut harness = Harness::new(NewWidget::new_with_id(widget, scroll).erased())?;
            // The scroll asks for rows after its first layout; a few rounds fill the screen.
            for _ in 0..4 {
                harness.frame()?;
                harness.load_rows(scroll, count / 2);
            }
            let mut previous = count / 2;
            measure(case, &mut harness, |harness, turn| {
                let selected = count / 2 + turn % VISIBLE_ROWS;
                harness.root.edit_widget(scroll, |mut widget| {
                    let mut scroll = widget.downcast::<VirtualScroll>();
                    VirtualScroll::child_mut(&mut scroll, previous as i64)
                        .insert_prop(row_color(false));
                    VirtualScroll::child_mut(&mut scroll, selected as i64)
                        .insert_prop(row_color(true));
                });
                previous = selected;
                harness.frame()?;
                harness.load_rows(scroll, selected);
                Ok(())
            })?;
        }
        "text_paragraphs" => {
            let ids: Vec<WidgetId> = (0..PARAGRAPHS).map(|_| WidgetId::next()).collect();
            let column = ids.iter().enumerate().fold(
                Flex::column()
                    .cross_axis_alignment(CrossAxisAlignment::Fill)
                    .with_gap(Length::px(8.0)),
                |column, (index, &id)| column.with_child(paragraph_widget(paragraph(index), id)),
            );
            let mut column = NewWidget::new(column);
            column.properties.insert(Padding::all(16.0));
            let portal = Portal::new(column).constrain_horizontal(true);
            let mut harness = Harness::new(NewWidget::new(portal).erased())?;
            harness.frame()?;
            measure(case, &mut harness, |harness, turn| {
                let mut content = paragraph(EDITED_PARAGRAPH);
                content.push_str(&format!(" revision {turn}"));
                harness
                    .root
                    .edit_widget(ids[EDITED_PARAGRAPH], |mut widget| {
                        Label::set_text(&mut widget.downcast::<Label>(), content);
                    });
                harness.frame()
            })?;
        }
        "quad_grid" => {
            let id = WidgetId::next();
            let mut harness =
                Harness::new(NewWidget::new_with_id(Grid { changed: 0 }, id).erased())?;
            harness.frame()?;
            measure(case, &mut harness, |harness, turn| {
                harness.root.edit_widget(id, |mut widget| {
                    let mut grid = widget.downcast::<Grid>();
                    grid.widget.changed = turn % (GRID.0 * GRID.1);
                    grid.ctx.request_paint_only();
                });
                harness.frame()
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
