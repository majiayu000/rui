//! Glyph sprites and the atlas page textures they sample.

use super::batch::{InstanceBuffer, InstancePool};
use super::capture::new_texture;
use super::{CommandBuffer, Device, Texture};
use crate::renderer::text::{GlyphAtlas, GlyphUpload};
use objc2::rc::Retained;
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBlitOption, MTLBuffer, MTLCommandBuffer, MTLCommandEncoder,
    MTLOrigin, MTLPixelFormat, MTLSize, MTLStorageMode, MTLTextureUsage,
};

/// Rows in the staging buffer start on this many bytes.
const ROW_ALIGNMENT: usize = 4;
/// Rows of zeros a page is cleared from, band by band, so clearing a page
/// stages a sixteenth of it rather than all of it.
const CLEAR_ROWS: u32 = 64;

/// One texture per atlas page, kept in step with one of the text cache's
/// atlases: R8 coverage, or sRGB RGBA color glyphs.
pub(super) struct GlyphPages {
    format: MTLPixelFormat,
    bytes_per_pixel: usize,
    epoch: u64,
    textures: Vec<Retained<Texture>>,
}

impl GlyphPages {
    pub(super) fn coverage() -> Self {
        Self::new(MTLPixelFormat::R8Unorm, 1)
    }

    pub(super) fn color() -> Self {
        Self::new(MTLPixelFormat::RGBA8Unorm_sRGB, 4)
    }

    fn new(format: MTLPixelFormat, bytes_per_pixel: usize) -> Self {
        Self {
            format,
            bytes_per_pixel,
            epoch: 0,
            textures: Vec::new(),
        }
    }

    /// Creates textures for new pages, clears new and evicted pages, and copies
    /// newly rasterized glyphs in, all through a staging buffer and a blit in
    /// `command_buffer`. The blit runs on the GPU before this frame's drawing and
    /// after earlier frames' (the page textures are hazard tracked), so a page a
    /// frame in flight still samples is never written under it. Returns the
    /// staging buffer, to retire with the command buffer, if there was anything
    /// to copy.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync(
        &mut self,
        device: &Device,
        epoch: u64,
        atlas: &GlyphAtlas,
        mut cleared: Vec<usize>,
        uploads: Vec<GlyphUpload>,
        command_buffer: &CommandBuffer,
        staging: &mut InstancePool,
    ) -> Option<InstanceBuffer> {
        if epoch != self.epoch {
            self.textures.clear();
            self.epoch = epoch;
        }
        for page in self.textures.len()..atlas.page_count() {
            let Some((width, height)) = atlas.page_extent(page) else {
                break;
            };
            self.textures.push(new_texture(
                device,
                self.format,
                (width as usize, height as usize),
                Some(MTLStorageMode::Private),
                MTLTextureUsage::ShaderRead,
            ));
            // A private texture starts undefined. Sprites sample their texels at
            // the centers, but rounding in the filter may weigh in a neighbour,
            // and the padding between glyphs is meant to read 0.
            cleared.push(page);
        }
        cleared.sort_unstable();
        cleared.dedup();
        if cleared.is_empty() && uploads.is_empty() {
            return None;
        }

        // Staging layout: one zeroed band for every clear to copy from, then
        // each upload's rows.
        let bytes_per_pixel = self.bytes_per_pixel;
        let row_bytes =
            |width: u32| (width as usize * bytes_per_pixel).next_multiple_of(ROW_ALIGNMENT);
        let zero_bytes = cleared
            .iter()
            .filter_map(|&page| atlas.page_extent(page))
            .map(|(width, height)| row_bytes(width) * height.min(CLEAR_ROWS) as usize)
            .max()
            .unwrap_or(0);
        let upload_bytes: usize = uploads
            .iter()
            .map(|upload| row_bytes(upload.slot.rect.width) * upload.slot.rect.height as usize)
            .sum();
        let mut entry = staging.acquire(device, zero_bytes + upload_bytes);
        let buffer = entry.staging();
        let contents = buffer.contents().cast::<u8>().as_ptr();
        // SAFETY: `acquire` returned a buffer of at least `zero_bytes +
        // upload_bytes`, no command buffer the GPU has not finished reads it,
        // and every write below stays within those bytes.
        unsafe {
            std::ptr::write_bytes(contents, 0, zero_bytes);
            let mut offset = zero_bytes;
            for upload in &uploads {
                let width = upload.slot.rect.width as usize * bytes_per_pixel;
                for row in upload.pixels.chunks_exact(width) {
                    std::ptr::copy_nonoverlapping(row.as_ptr(), contents.add(offset), width);
                    offset += row_bytes(upload.slot.rect.width);
                }
            }
        }

        let blit = command_buffer
            .blitCommandEncoder()
            .expect("Metal could not create a blit encoder");
        // SAFETY: every copy reads within the staging buffer, laid out above,
        // and writes within its page, which the atlas placed the glyph in.
        let copy = |offset: usize, row: usize, size: MTLSize, page: usize, origin: MTLOrigin| unsafe {
            blit.copyFromBuffer_sourceOffset_sourceBytesPerRow_sourceBytesPerImage_sourceSize_toTexture_destinationSlice_destinationLevel_destinationOrigin_options(
                buffer,
                offset,
                row,
                0,
                size,
                &self.textures[page],
                0,
                0,
                origin,
                MTLBlitOption::empty(),
            );
        };
        for &page in &cleared {
            let Some((width, height)) = atlas.page_extent(page) else {
                continue;
            };
            for y in (0..height).step_by(CLEAR_ROWS as usize) {
                copy(
                    0,
                    row_bytes(width),
                    MTLSize {
                        width: width as usize,
                        height: CLEAR_ROWS.min(height - y) as usize,
                        depth: 1,
                    },
                    page,
                    MTLOrigin {
                        x: 0,
                        y: y as usize,
                        z: 0,
                    },
                );
            }
        }
        let mut offset = zero_bytes;
        for upload in &uploads {
            let rect = upload.slot.rect;
            copy(
                offset,
                row_bytes(rect.width),
                MTLSize {
                    width: rect.width as usize,
                    height: rect.height as usize,
                    depth: 1,
                },
                upload.slot.page,
                MTLOrigin {
                    x: rect.x as usize,
                    y: rect.y as usize,
                    z: 0,
                },
            );
            offset += row_bytes(rect.width) * rect.height as usize;
        }
        blit.endEncoding();
        Some(entry)
    }

    pub(super) fn page(&self, page: usize) -> Option<&Texture> {
        self.textures.get(page).map(|texture| &**texture)
    }
}
