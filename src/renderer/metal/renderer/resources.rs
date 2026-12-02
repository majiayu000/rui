//! Textures the renderer keeps: uploaded images and the offscreen target.

use super::*;
use crate::renderer::plan::TextureUpload;

impl MetalRenderer {
    /// The kept offscreen texture, at least `width` by `height`. The first is
    /// exactly that size; after it, it only grows, in steps of
    /// [`OFFSCREEN_GROWTH`] pixels, and frames draw into its top left, so
    /// resizing back and forth reuses one texture.
    pub(super) fn offscreen_texture(&mut self, width: usize, height: usize) -> Retained<Texture> {
        match &self.offscreen_target {
            Some(texture) if texture.width() >= width && texture.height() >= height => {
                texture.clone()
            }
            kept => {
                // Rounded up, a first 2880x1800 texture would be a fifth larger.
                let (width, height) = match kept {
                    None => (width, height),
                    Some(texture) => (
                        width
                            .max(texture.width())
                            .next_multiple_of(OFFSCREEN_GROWTH),
                        height
                            .max(texture.height())
                            .next_multiple_of(OFFSCREEN_GROWTH),
                    ),
                };
                let texture = create_capture_texture(&self.device, width, height);
                self.offscreen_target = Some(texture.clone());
                texture
            }
        }
    }
}

impl TextureUpload for Device {
    type Texture = Retained<Texture>;

    fn upload(&self, size: Size, pixels: &[u8]) -> Retained<Texture> {
        let width = size.width.max(1.0).round() as usize;
        let height = size.height.max(1.0).round() as usize;

        let texture = new_texture(
            self,
            MTLPixelFormat::RGBA8Unorm_sRGB,
            (width, height),
            None,
            MTLTextureUsage::ShaderRead,
        );

        let bytes_per_row = width * 4;
        let region = MTLRegion {
            origin: MTLOrigin { x: 0, y: 0, z: 0 },
            size: MTLSize {
                width,
                height,
                depth: 1,
            },
        };

        assert!(
            pixels.len() >= bytes_per_row * height,
            "image pixels are short of the texture"
        );
        // SAFETY: `pixels` holds `height` rows of `bytes_per_row` bytes (checked
        // above), and the region is the whole texture.
        unsafe {
            texture.replaceRegion_mipmapLevel_withBytes_bytesPerRow(
                region,
                0,
                std::ptr::NonNull::from(pixels).cast(),
                bytes_per_row,
            );
        }
        texture
    }
}
