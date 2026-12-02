//! Metal rendering backend for macOS

mod batch;
mod capture;
mod glyph;
mod renderer;
mod retained;
mod shader_cache;
mod shader_hash;
mod shaders;
#[cfg(test)]
pub(crate) mod tests;

use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLBuffer, MTLCommandBuffer, MTLDevice, MTLLibrary, MTLRenderPipelineState, MTLTexture,
};

pub(crate) use renderer::TARGET_PIXEL_FORMAT;
pub use renderer::{MetalFrameStats, MetalRenderer, PendingMetalRenderer};
pub use retained::RetainedTarget;

/// A Metal device.
pub type Device = ProtocolObject<dyn MTLDevice>;
/// A Core Animation Metal drawable, which the renderer draws a window's frames into.
pub type Drawable = ProtocolObject<dyn objc2_quartz_core::CAMetalDrawable>;

type Texture = ProtocolObject<dyn MTLTexture>;
type Buffer = ProtocolObject<dyn MTLBuffer>;
type CommandBuffer = ProtocolObject<dyn MTLCommandBuffer>;
type PipelineState = ProtocolObject<dyn MTLRenderPipelineState>;
type Library = ProtocolObject<dyn MTLLibrary>;
