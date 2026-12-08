//! A shaped text's glyphs resolved to atlas sprites, kept for the next frame.
//!
//! Looking every glyph up in the atlas each frame costs a hash lookup per glyph
//! drawn. A text drawn again at the same horizontal position, with none of the
//! atlas evicted since, reuses its sprites and only marks their pages drawn.

use super::{PlacedGlyph, SUBPIXEL_VARIANTS, ShapedText, TextError, TextGlyphCache};
use crate::renderer::resources::{RendererResourceError, RendererResourceKind};
use crate::renderer::text_face_size::face_size;
use crate::renderer::text_shaping::{GlyphDraft, TextShapingFont};
use std::sync::Arc;

/// `glyphs`, each on the requested face's baseline, `ascent` below the line
/// top, at its face's size.
pub(super) fn place_glyphs(
    fonts: &[TextShapingFont],
    glyphs: &[GlyphDraft],
    ascent: f32,
) -> Vec<PlacedGlyph> {
    glyphs
        .iter()
        .filter(|glyph| glyph.font_index < fonts.len())
        .map(|glyph| PlacedGlyph {
            font_index: glyph.font_index as u32,
            glyph_id: glyph.glyph_id,
            x: glyph.x_offset,
            baseline_y: ascent + glyph.y_offset,
            font_scale: face_size(fonts, glyph.font_index, 1.0),
        })
        .collect()
}

/// One inked glyph of a placed text: its atlas sprite, left edge and size in
/// logical pixels; its vertical place is left to the line it is drawn on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlyphSprite {
    pub x: f32,
    pub width: f32,
    pub height: f32,
    /// The glyph's baseline from the line top, in logical pixels.
    pub baseline_y: f32,
    /// The bitmap's top from the baseline, in device pixels.
    pub top: i32,
    /// Position and size in the page, as fractions of the page.
    pub uv: [f32; 4],
    /// In the color atlas rather than the coverage atlas.
    pub color: bool,
    pub page: u32,
}

const PAGE_NONE: u32 = u32::MAX;
const PAGE_COLOR_BIT: u32 = 0x8000_0000;

#[inline]
fn pack_page(color: bool, page: usize) -> u32 {
    if color {
        (page as u32) | PAGE_COLOR_BIT
    } else {
        page as u32
    }
}

#[inline]
pub(super) fn unpack_page(packed: u32) -> (bool, usize) {
    (
        (packed & PAGE_COLOR_BIT) != 0,
        (packed & !PAGE_COLOR_BIT) as usize,
    )
}

/// The sprites of one shaped text at one origin and scale, stored inline in
/// its [`super::shaped_entry::ShapedEntry`] so rendering needs one lookup.
pub(super) struct InlinePlacedText {
    pub(super) origin_x: u32,
    pub(super) device_font_size: u32,
    pub(super) scale_factor: u32,
    pub(super) generation: u64,
    pub(super) sprites: Vec<GlyphSprite>,
    /// First atlas page (`PAGE_NONE` when empty); almost every text uses one page.
    pub(super) first_page: u32,
    /// Additional pages beyond `first_page`, allocated only for multi-page text.
    /// Boxed to keep single-page `InlinePlacedText` 16 bytes smaller inline.
    #[allow(clippy::box_collection)]
    pub(super) extra_pages: Option<Box<Vec<(bool, usize)>>>,
}

impl InlinePlacedText {
    pub(super) fn with_capacity(glyphs: usize) -> Self {
        Self {
            origin_x: 0,
            device_font_size: 0,
            scale_factor: 0,
            generation: 0,
            sprites: Vec::with_capacity(glyphs),
            first_page: PAGE_NONE,
            extra_pages: None,
        }
    }

    #[inline]
    pub(super) fn matches(
        &self,
        origin_x: f32,
        device_font_size: f32,
        scale_factor: f32,
        generation: u64,
    ) -> bool {
        self.origin_x == origin_x.to_bits()
            && self.device_font_size == device_font_size.to_bits()
            && self.scale_factor == scale_factor.to_bits()
            && self.generation == generation
    }

    #[inline]
    pub(super) fn single_page(&self) -> Option<(bool, usize)> {
        if self.first_page != PAGE_NONE && self.extra_pages.is_none() {
            Some(unpack_page(self.first_page))
        } else {
            None
        }
    }

    #[inline]
    fn record_page(&mut self, color: bool, page: usize) {
        let packed = pack_page(color, page);
        if self.first_page == PAGE_NONE {
            self.first_page = packed;
        } else if self.first_page != packed {
            let extra = self.extra_pages.get_or_insert_with(Box::default);
            if !extra.contains(&(color, page)) {
                extra.push((color, page));
            }
        }
    }

    #[inline]
    pub(super) fn for_each_page(&self, mut f: impl FnMut(bool, usize)) {
        if self.first_page != PAGE_NONE {
            let (color, page) = unpack_page(self.first_page);
            f(color, page);
            if let Some(extra) = self.extra_pages.as_deref() {
                for &(color, page) in extra {
                    f(color, page);
                }
            }
        }
    }
}

/// The sprites of one shaped text at one origin and scale.
pub(super) struct PlacedText {
    /// Held so the pointer this entry is keyed by is not reused.
    pub(super) text: Arc<ShapedText>,
    inline: InlinePlacedText,
}

impl TextGlyphCache {
    /// The sprites of `text`'s inked glyphs, its ink origin at `origin_x`
    /// logical pixels, drawn at `scale_factor` with an em of `device_font_size`
    /// device pixels: each glyph rasterized at the subpixel offset its pen
    /// position falls on, on first use.
    pub fn sprites(
        &mut self,
        text: &Arc<ShapedText>,
        origin_x: f32,
        device_font_size: f32,
        scale_factor: f32,
    ) -> Result<&[GlyphSprite], TextError> {
        let key = Arc::as_ptr(text) as usize;
        let current = self.placed.get(&key).is_some_and(|placed| {
            placed.inline.matches(
                origin_x,
                device_font_size,
                scale_factor,
                self.glyph_generation,
            )
        });
        if current {
            let placed = &self.placed[&key];
            let frame = self.frame;
            let atlas = &mut self.atlas;
            let color_atlas = &mut self.color_atlas;
            placed.inline.for_each_page(|color, page| {
                if color {
                    color_atlas.touch(page, frame);
                } else {
                    atlas.touch(page, frame);
                }
            });
            self.glyph_hits += text.glyphs.len();
            return Ok(&placed.inline.sprites);
        }

        // A text drawn at more than one x is placed again each time; its
        // buffers are reused.
        let mut placed = self.placed.remove(&key).unwrap_or_else(|| PlacedText {
            text: Arc::clone(text),
            inline: InlinePlacedText::with_capacity(text.glyphs.len()),
        });
        self.place_inline_text(
            &placed.text,
            &mut placed.inline,
            origin_x,
            device_font_size,
            scale_factor,
        )?;
        Ok(&self.placed.entry(key).or_insert(placed).inline.sprites)
    }

    pub(super) fn place_inline_text(
        &mut self,
        text: &ShapedText,
        placed: &mut InlinePlacedText,
        origin_x: f32,
        device_font_size: f32,
        scale_factor: f32,
    ) -> Result<(), TextError> {
        let variants = f32::from(SUBPIXEL_VARIANTS);
        placed.sprites.clear();
        placed.first_page = PAGE_NONE;
        if let Some(extra) = placed.extra_pages.as_deref_mut() {
            extra.clear();
        }
        for glyph in &text.glyphs {
            let pen_x = ((origin_x + glyph.x) * scale_factor * variants).round() / variants;
            let whole_x = pen_x.floor();
            let subpixel = ((pen_x - whole_x) * variants).round() as u8;
            let Some(atlas_glyph) = self.glyph(glyph, device_font_size, subpixel)? else {
                continue;
            };
            let (slot, color) = (atlas_glyph.slot, atlas_glyph.color);
            let atlas = if color {
                &self.color_atlas
            } else {
                &self.atlas
            };
            let (page_width, page_height) = atlas.page_extent(slot.page).ok_or_else(|| {
                RendererResourceError::missing(RendererResourceKind::Glyph, slot.page as u32)
            })?;
            placed.record_page(color, slot.page);
            let rect = slot.rect;
            placed.sprites.push(GlyphSprite {
                x: (whole_x + atlas_glyph.left as f32) / scale_factor,
                width: rect.width as f32 / scale_factor,
                height: rect.height as f32 / scale_factor,
                baseline_y: glyph.baseline_y,
                top: atlas_glyph.top,
                uv: [
                    rect.x as f32 / page_width as f32,
                    rect.y as f32 / page_height as f32,
                    rect.width as f32 / page_width as f32,
                    rect.height as f32 / page_height as f32,
                ],
                color,
                page: slot.page as u32,
            });
        }
        if placed.extra_pages.as_deref().is_some_and(Vec::is_empty) {
            placed.extra_pages = None;
        }
        placed.origin_x = origin_x.to_bits();
        placed.device_font_size = device_font_size.to_bits();
        placed.scale_factor = scale_factor.to_bits();
        placed.generation = self.glyph_generation;
        Ok(())
    }
}
