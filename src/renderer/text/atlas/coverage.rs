//! Coverage masks of glyphs and sprites sharing the single-channel atlas.

use super::{AtlasSlot, GlyphUpload, TextGlyphCache};
use crate::renderer::text_glyph_box::{PixelRect, draw_glyph};
use crate::renderer::text_shaping::TextShapingFont;
use glam::Vec2;

/// The pixel box of glyph `id` at `size` drawn at `position`, and its coverage
/// row by row, a byte per pixel. `None` for a glyph without an outline.
pub(super) fn coverage(
    font: &TextShapingFont,
    id: u16,
    size: f32,
    position: Vec2,
) -> Option<(PixelRect, Vec<u8>)> {
    let bounds = font.pixel_bounds(id, size, position)?;
    let width = bounds.width() as u32;
    let height = bounds.height() as u32;
    let mut pixels = vec![0u8; width as usize * height as usize];
    draw_glyph(font, id, size, position, bounds, |x, y, coverage| {
        if x < width && y < height {
            pixels[(y * width + x) as usize] = (coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    });
    Some((bounds, pixels))
}

pub(super) struct CoverageUpload {
    pub slot: AtlasSlot,
    pub mask: CoverageMask,
}

/// Glyphs already have pixels. A path sprite can wait until the backend
/// reaches its upload to make them.
pub(crate) enum CoverageMask {
    Pixels(Vec<u8>),
    #[cfg(any(test, all(target_os = "macos", feature = "metal"), feature = "wgpu"))]
    Deferred(Box<dyn FnOnce() -> Vec<u8> + Send + Sync>),
}

impl TextGlyphCache {
    /// Reserve a slot and queue its mask. Evicting its page or changing
    /// fonts discards the pending work along with the slot.
    #[cfg(any(test, all(target_os = "macos", feature = "metal"), feature = "wgpu"))]
    pub(crate) fn place_sprite(
        &mut self,
        width: u32,
        height: u32,
        mask: CoverageMask,
    ) -> Result<(AtlasSlot, u64), super::RendererResourceError> {
        let slot = self.place(false, width, height)?;
        self.uploads.push(CoverageUpload { slot, mask });
        let generation = self.atlas.page_generation(slot.page).unwrap_or_default();
        Ok((slot, generation))
    }

    /// Let the backend upload and drop each mask before building the next.
    pub(crate) fn coverage_uploads(&mut self) -> impl Iterator<Item = GlyphUpload> + use<> {
        std::mem::take(&mut self.uploads)
            .into_iter()
            .map(|upload| GlyphUpload {
                slot: upload.slot,
                pixels: match upload.mask {
                    CoverageMask::Pixels(pixels) => pixels,
                    #[cfg(any(
                        test,
                        all(target_os = "macos", feature = "metal"),
                        feature = "wgpu"
                    ))]
                    CoverageMask::Deferred(rasterize) => rasterize(),
                },
            })
    }
}
