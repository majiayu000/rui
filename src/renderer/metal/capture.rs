use super::renderer::TARGET_PIXEL_FORMAT;
use super::{Device, Texture};
use crate::renderer::RendererError;
use objc2::rc::Retained;
use objc2_metal::{
    MTLDevice, MTLOrigin, MTLPixelFormat, MTLRegion, MTLSize, MTLStorageMode, MTLTexture,
    MTLTextureDescriptor, MTLTextureType, MTLTextureUsage,
};
use std::ptr::NonNull;

pub(super) fn texture_extent(value: f32, axis: &str) -> Result<usize, RendererError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(RendererError::render_failed(format!(
            "offscreen capture {axis} must be positive and finite"
        )));
    }
    Ok(value.round().max(1.0) as usize)
}

/// A 2D texture of `format`, `width` by `height`, in `storage` (or Metal's
/// default) for `usage`.
pub(super) fn new_texture(
    device: &Device,
    format: MTLPixelFormat,
    (width, height): (usize, usize),
    storage: Option<MTLStorageMode>,
    usage: MTLTextureUsage,
) -> Retained<Texture> {
    let desc = MTLTextureDescriptor::new();
    desc.setTextureType(MTLTextureType::Type2D);
    desc.setPixelFormat(format);
    // SAFETY: the sizes are at least 1; Metal rejects ones past its limits.
    unsafe {
        desc.setWidth(width);
        desc.setHeight(height);
    }
    if let Some(storage) = storage {
        desc.setStorageMode(storage);
    }
    desc.setUsage(usage);
    device
        .newTextureWithDescriptor(&desc)
        .expect("Metal could not create a texture")
}

pub(super) fn create_capture_texture(
    device: &Device,
    width: usize,
    height: usize,
) -> Retained<Texture> {
    new_texture(
        device,
        TARGET_PIXEL_FORMAT,
        (width, height),
        Some(MTLStorageMode::Shared),
        MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead,
    )
}

pub(super) fn read_texture_rgba(texture: &Texture, width: usize, height: usize) -> Vec<u8> {
    let bytes_per_row = width * 4;
    let mut pixels = vec![0u8; bytes_per_row * height];
    // SAFETY: `pixels` holds `height` rows of `bytes_per_row` bytes, and the
    // region lies within the shared texture.
    unsafe {
        texture.getBytes_bytesPerRow_fromRegion_mipmapLevel(
            NonNull::new_unchecked(pixels.as_mut_ptr()).cast(),
            bytes_per_row,
            MTLRegion {
                origin: MTLOrigin { x: 0, y: 0, z: 0 },
                size: MTLSize {
                    width,
                    height,
                    depth: 1,
                },
            },
            0,
        );
    }

    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    pixels
}
