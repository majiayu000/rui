//! A CPU pixel renderer for the comparison fixtures: the prototype of issue #391.
//!
//! It exists to measure what drawing RUI's scenes without a GPU costs and lives in
//! the bench on purpose; `docs/cpu-renderer-evaluation.md` has the numbers and the
//! decision. It draws plain rectangles on device pixels, coverage text and
//! rectangular clips into one RGBA buffer it keeps between frames, and redraws only
//! where the frame's display list differs from the one before, or with
//! `RUI_COMPARE_CPU_FULL=1` all of it. Everything else is an
//! `UnsupportedPrimitive` error, never a wrong pixel.
//!
//! Colors are blended in linear light and stored sRGB encoded, as `MetalRenderer`'s
//! target holds them; the buffer is opaque. Glyphs come shaped and rasterized from
//! `TextGlyphCache`, which both GPU backends fill their atlases from.

use rui::elements::text::TextAlign;
use rui::renderer::text::{ShapedText, TextError, TextGlyphCache, TextRequest};
use rui::renderer::{Primitive, RendererError, Scene};
use rui::{Bounds, Size};
use std::sync::Arc;

/// What `MetalRenderer` clears to: sRGB 0.1, which it rounds down, opaque.
const CLEAR: [u8; 4] = [25, 25, 25, 255];
/// Separate areas redrawn in one frame; past this they become their union.
const MAX_DIRTY: usize = 16;

/// Device pixels `[x0, y0, x1, y1)`.
type Rect = [i32; 4];

fn intersect(a: Rect, b: Rect) -> Rect {
    [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]
}

fn union(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn is_empty(rect: Rect) -> bool {
    rect[0] >= rect[2] || rect[1] >= rect[3]
}

/// One visible thing to draw. `area` is every pixel it can touch, cut to its clip.
#[derive(Clone)]
struct Item {
    area: Rect,
    color: [f32; 4],
    /// `None` fills `area`.
    text: Option<TextRun>,
}

#[derive(Clone)]
struct TextRun {
    shaped: Arc<ShapedText>,
    origin_x: f32,
    line_top: f32,
    device_font_size: f32,
}

impl Item {
    /// Whether both draw the same pixels. Shaped texts come from a cache, and each
    /// item keeps its own alive, so equal addresses are the same glyphs.
    fn same(&self, other: &Self) -> bool {
        self.area == other.area
            && self.color == other.color
            && match (&self.text, &other.text) {
                (None, None) => true,
                (Some(a), Some(b)) => {
                    Arc::ptr_eq(&a.shaped, &b.shaped)
                        && a.origin_x == b.origin_x
                        && a.line_top == b.line_top
                        && a.device_font_size == b.device_font_size
                }
                _ => false,
            }
    }
}

/// sRGB bytes to linear light in 16 bits, and back from its top 14.
struct Transfer {
    linear: [u16; 256],
    encoded: Vec<u8>,
}

fn to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(value: f32) -> f32 {
    if value <= 0.003_130_8 {
        value * 12.92
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    }
}

fn unit_to_u16(value: f32) -> u16 {
    (value.clamp(0.0, 1.0) * 65535.0).round() as u16
}

impl Transfer {
    fn new() -> Self {
        Self {
            linear: std::array::from_fn(|byte| unit_to_u16(to_linear(byte as f32 / 255.0))),
            encoded: (0..1 << 14)
                .map(|value| (to_srgb((value as f32 + 0.5) / 16384.0) * 255.0).round() as u8)
                .collect(),
        }
    }

    /// `source` over `under`, `alpha` out of 65535.
    fn blend(&self, source: [u16; 3], alpha: u32, under: &mut [u8; 4]) {
        let rest = 65535 - alpha;
        for (channel, source) in under[..3].iter_mut().zip(source) {
            let linear = self.linear[usize::from(*channel)];
            // At most 65535 * 65535, which fits.
            let mixed = (u32::from(source) * alpha + u32::from(linear) * rest) >> 16;
            *channel = self.encoded[(mixed >> 2) as usize];
        }
    }
}

struct AtlasPage {
    width: usize,
    coverage: Vec<u8>,
}

pub struct CpuRenderer {
    text: TextGlyphCache,
    pages: Vec<AtlasPage>,
    epoch: u64,
    transfer: Transfer,
    size: [i32; 2],
    pixels: Vec<u8>,
    items: Vec<Item>,
    previous: Vec<Item>,
    dirty: Vec<Rect>,
    redraw_all: bool,
}

fn text_error(err: TextError) -> RendererError {
    RendererError::render_failed(format!("text rendering failed: {err:?}"))
}

fn unsupported(primitive: &Primitive, reason: &str) -> RendererError {
    RendererError::unsupported_primitive("cpu prototype", primitive.kind(), reason)
}

/// `bounds` in device pixels, or `None` when an edge falls between two.
fn on_pixels(bounds: Bounds, scale: f32) -> Option<Rect> {
    let edges = [bounds.x(), bounds.y(), bounds.max_x(), bounds.max_y()].map(|edge| edge * scale);
    edges
        .iter()
        .all(|edge| (edge - edge.round()).abs() < 1e-3)
        .then(|| edges.map(|edge| edge.round() as i32))
}

/// A clip in device pixels, rounded as the GPU backends round their scissors.
fn clip_rect(bounds: Bounds, scale: f32) -> Rect {
    let x = (bounds.x() * scale).round() as i32;
    let y = (bounds.y() * scale).round() as i32;
    [
        x,
        y,
        x + (bounds.width() * scale).round().max(0.0) as i32,
        y + (bounds.height() * scale).round().max(0.0) as i32,
    ]
}

impl CpuRenderer {
    pub fn new() -> Self {
        Self {
            text: TextGlyphCache::new(),
            pages: Vec::new(),
            epoch: 0,
            transfer: Transfer::new(),
            size: [0; 2],
            pixels: Vec::new(),
            items: Vec::new(),
            previous: Vec::new(),
            dirty: Vec::new(),
            redraw_all: std::env::var("RUI_COMPARE_CPU_FULL").as_deref() == Ok("1"),
        }
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Areas and items of the last frame.
    pub fn last_frame_stats(&self) -> (u32, u32) {
        (self.dirty.len() as u32, self.items.len() as u32)
    }

    /// The share of the buffer the last frame redrew.
    pub fn redrawn_percent(&self) -> f64 {
        let area = |rect: &Rect| f64::from(rect[2] - rect[0]) * f64::from(rect[3] - rect[1]);
        let all = f64::from(self.size[0]) * f64::from(self.size[1]);
        self.dirty
            .iter()
            .map(area)
            .fold(0.0, |sum, area| sum + area)
            / all
            * 100.0
    }

    pub fn render(
        &mut self,
        scene: &Scene,
        viewport: Size,
        scale: f32,
    ) -> Result<(), RendererError> {
        self.text.begin_frame();
        // A frame is drawn when `render` returns, so only this one's pages are in use.
        self.text.set_completed_frame(self.text.frame());
        let size = [viewport.width, viewport.height].map(|side| (side * scale).round() as i32);
        let resized = size != self.size;
        if resized {
            self.size = size;
            self.pixels = vec![0; size[0] as usize * size[1] as usize * 4];
        }
        std::mem::swap(&mut self.items, &mut self.previous);
        self.items.clear();
        if let Err(err) = self.build_items(scene, viewport, scale) {
            // The buffer still holds the frame before: draw everything next time.
            self.size = [0; 2];
            return Err(err);
        }
        self.dirty.clear();
        if resized || self.redraw_all {
            self.dirty.push([0, 0, size[0], size[1]]);
        } else {
            self.find_dirty();
        }
        self.store_new_glyphs();
        for index in 0..self.dirty.len() {
            self.draw(self.dirty[index], scale)?;
        }
        Ok(())
    }

    fn build_items(
        &mut self,
        scene: &Scene,
        viewport: Size,
        scale: f32,
    ) -> Result<(), RendererError> {
        let window = Bounds::from_xywh(0.0, 0.0, viewport.width, viewport.height);
        let buffer = [0, 0, self.size[0], self.size[1]];
        let mut clips = vec![(window, buffer)];
        for primitive in scene.primitives() {
            let (visible, clip) = clips[clips.len() - 1];
            match primitive {
                Primitive::PushClip { bounds, .. } => {
                    let inner = visible
                        .intersection(bounds)
                        .unwrap_or(Bounds::from_xywh(0.0, 0.0, 0.0, 0.0));
                    clips.push((inner, intersect(buffer, clip_rect(inner, scale))));
                }
                Primitive::PopClip => {
                    if clips.len() > 1 {
                        clips.pop();
                    }
                }
                _ if !primitive.may_touch(&visible) => {}
                Primitive::Quad {
                    bounds,
                    background,
                    border_widths: edges,
                    corner_radii: radii,
                    ..
                } => {
                    let border = [edges.top, edges.right, edges.bottom, edges.left];
                    let corners = [
                        radii.top_left,
                        radii.top_right,
                        radii.bottom_right,
                        radii.bottom_left,
                    ];
                    if border != [0.0; 4] || corners != [0.0; 4] {
                        return Err(unsupported(primitive, "a border or rounded corners"));
                    }
                    let Some(rect) = on_pixels(*bounds, scale) else {
                        return Err(unsupported(primitive, "an edge between device pixels"));
                    };
                    let area = intersect(rect, clip);
                    if !is_empty(area) && background.a > 0.0 {
                        self.items.push(Item {
                            area,
                            color: background.to_array(),
                            text: None,
                        });
                    }
                }
                Primitive::Text {
                    bounds,
                    content,
                    color,
                    font_size,
                    font_weight,
                    font_family,
                    font_features,
                    line_height,
                    align,
                    direction,
                } => {
                    let request = TextRequest::new(
                        content,
                        *font_size,
                        *font_weight,
                        font_family.as_deref(),
                        *line_height,
                    )
                    .with_direction(*direction)
                    .with_font_features(font_features.as_slice());
                    let Some(shaped) = self.text.shape(request).map_err(text_error)? else {
                        continue;
                    };
                    // Placed as `FramePlanner::build_text` places it.
                    let ink = shaped.metrics.ink_bounds;
                    let slack = bounds.width() - ink.width();
                    let x = bounds.x()
                        + match align {
                            TextAlign::Left => 0.0,
                            TextAlign::Center => slack * 0.5,
                            TextAlign::Right => slack,
                        };
                    let height = shaped.ascent - shaped.descent;
                    let run = TextRun {
                        origin_x: x - ink.x(),
                        line_top: bounds.y() + (bounds.height() - height) * 0.5,
                        device_font_size: font_size * scale,
                        shaped,
                    };
                    let mut area = [i32::MAX, i32::MAX, i32::MIN, i32::MIN];
                    let sprites = self
                        .text
                        .sprites(&run.shaped, run.origin_x, run.device_font_size, scale)
                        .map_err(text_error)?;
                    for sprite in sprites {
                        if sprite.color {
                            return Err(unsupported(primitive, "a color glyph"));
                        }
                        area = union(area, sprite_rect(sprite, run.line_top, scale));
                    }
                    let area = intersect(area, clip);
                    if !is_empty(area) {
                        self.items.push(Item {
                            area,
                            color: color.to_array(),
                            text: Some(run),
                        });
                    }
                }
                _ => return Err(unsupported(primitive, "not in the prototype")),
            }
        }
        Ok(())
    }

    /// The areas where this frame's items differ from the last frame's.
    fn find_dirty(&mut self) {
        let (now, then) = (&self.items, &self.previous);
        let shorter = now.len().min(then.len());
        let same = |pair: &(&Item, &Item)| pair.0.same(pair.1);
        let prefix = now.iter().zip(then).take_while(same).count();
        let suffix = if now.len() == then.len() {
            0
        } else {
            now.iter()
                .rev()
                .zip(then.iter().rev())
                .take(shorter - prefix)
                .take_while(same)
                .count()
        };
        let now = &now[prefix..now.len() - suffix];
        let then = &then[prefix..then.len() - suffix];
        let aligned = now.len() == then.len();
        for index in 0..now.len().max(then.len()) {
            if aligned && now[index].same(&then[index]) {
                continue;
            }
            for item in [now.get(index), then.get(index)].into_iter().flatten() {
                add_dirty(&mut self.dirty, item.area);
            }
        }
    }

    fn store_new_glyphs(&mut self) {
        if self.epoch != self.text.epoch() {
            self.epoch = self.text.epoch();
            self.pages.clear();
        }
        // Slots are written whole and read at whole pixels, so an emptied page
        // needs no clearing.
        self.text.take_cleared_pages();
        for upload in self.text.take_uploads() {
            while self.pages.len() <= upload.slot.page {
                let (width, height) = self
                    .text
                    .atlas()
                    .page_extent(self.pages.len())
                    .expect("an uploaded glyph is on an atlas page");
                self.pages.push(AtlasPage {
                    width: width as usize,
                    coverage: vec![0; width as usize * height as usize],
                });
            }
            let page = &mut self.pages[upload.slot.page];
            let rect = upload.slot.rect;
            let width = rect.width as usize;
            for (row, coverage) in upload.pixels.chunks_exact(width).enumerate() {
                let start = (rect.y as usize + row) * page.width + rect.x as usize;
                page.coverage[start..start + width].copy_from_slice(coverage);
            }
        }
    }

    fn draw(&mut self, dirty: Rect, scale: f32) -> Result<(), RendererError> {
        let stride = self.size[0] as usize * 4;
        for y in dirty[1]..dirty[3] {
            row(&mut self.pixels, stride, y, dirty[0], dirty[2])
                .as_chunks_mut::<4>()
                .0
                .fill(CLEAR);
        }
        for item in &self.items {
            let area = intersect(item.area, dirty);
            if is_empty(area) {
                continue;
            }
            let [r, g, b, a] = item.color.map(|channel| channel.clamp(0.0, 1.0));
            let source = [r, g, b].map(|channel| unit_to_u16(to_linear(channel)));
            let alpha = u32::from(unit_to_u16(a));
            let Some(run) = &item.text else {
                let opaque = [r, g, b, 1.0].map(|channel| (channel * 255.0).round() as u8);
                for y in area[1]..area[3] {
                    let pixels = row(&mut self.pixels, stride, y, area[0], area[2]);
                    for pixel in pixels.as_chunks_mut::<4>().0 {
                        if alpha == 65535 {
                            *pixel = opaque;
                        } else {
                            self.transfer.blend(source, alpha, pixel);
                        }
                    }
                }
                continue;
            };
            // `glyph_fragment`'s remap of coverage, for this color's luma.
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let opacity: [u32; 256] = std::array::from_fn(|byte| {
                let dark = 1.0 - to_unit(self.transfer.linear[255 - byte]);
                let light = to_unit(self.transfer.linear[byte]);
                u32::from(unit_to_u16(a * (dark + (light - dark) * luma)))
            });
            let sprites = self
                .text
                .sprites(&run.shaped, run.origin_x, run.device_font_size, scale)
                .map_err(text_error)?;
            for sprite in sprites {
                let rect = sprite_rect(sprite, run.line_top, scale);
                let visible = intersect(rect, area);
                if is_empty(visible) {
                    continue;
                }
                let page = &self.pages[sprite.page as usize];
                let height = page.coverage.len() / page.width;
                let left = (sprite.uv[0] * page.width as f32).round() as i32 - rect[0];
                let top = (sprite.uv[1] * height as f32).round() as i32 - rect[1];
                for y in visible[1]..visible[3] {
                    let start = (y + top) as usize * page.width;
                    let coverage = &page.coverage[start + (visible[0] + left) as usize..];
                    let pixels = row(&mut self.pixels, stride, y, visible[0], visible[2]);
                    for (pixel, coverage) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(coverage)
                    {
                        if *coverage > 0 {
                            let alpha = opacity[usize::from(*coverage)];
                            self.transfer.blend(source, alpha, pixel);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

fn to_unit(value: u16) -> f32 {
    f32::from(value) / 65535.0
}

fn row(pixels: &mut [u8], stride: usize, y: i32, x0: i32, x1: i32) -> &mut [u8] {
    let start = y as usize * stride;
    &mut pixels[start + x0 as usize * 4..start + x1 as usize * 4]
}

fn sprite_rect(sprite: &rui::renderer::text::GlyphSprite, line_top: f32, scale: f32) -> Rect {
    let x = (sprite.x * scale).round() as i32;
    let y = ((line_top + sprite.baseline_y) * scale).round() as i32 + sprite.top;
    let (width, height) = (sprite.width * scale, sprite.height * scale);
    [x, y, x + width.round() as i32, y + height.round() as i32]
}

/// Adds `area`, keeping the areas disjoint so nothing is blended twice.
fn add_dirty(dirty: &mut Vec<Rect>, mut area: Rect) {
    while let Some(index) = dirty
        .iter()
        .position(|other| !is_empty(intersect(*other, area)))
    {
        area = union(area, dirty.swap_remove(index));
    }
    dirty.push(area);
    if dirty.len() > MAX_DIRTY {
        let all = dirty.drain(..).reduce(union);
        dirty.extend(all);
    }
}
