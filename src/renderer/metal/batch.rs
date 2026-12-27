//! Binding per-draw data without a buffer for each draw.

use super::{Buffer, CommandBuffer, Device};
use crate::renderer::plan::{ArenaMark, FrameData};
use objc2::Message;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLBuffer, MTLCommandBuffer, MTLCommandBufferStatus, MTLDevice, MTLRenderCommandEncoder,
    MTLResourceOptions,
};
use std::mem;
use std::ptr::NonNull;

pub(super) fn bind_vertex_value<T: Copy>(
    encoder: &ProtocolObject<dyn MTLRenderCommandEncoder>,
    index: usize,
    value: &T,
) {
    // SAFETY: `value` is `size_of::<T>()` readable bytes, which Metal copies.
    unsafe {
        encoder.setVertexBytes_length_atIndex(
            NonNull::from(value).cast(),
            mem::size_of::<T>(),
            index,
        );
    }
}

/// Offsets within a buffer are kept to this, which every Metal GPU accepts for
/// constant address space buffers.
const BUFFER_OFFSET_ALIGNMENT: usize = 256;

/// Smallest instance buffer allocated, so small frames reuse one buffer.
const MIN_INSTANCE_BUFFER_BYTES: usize = 64 * 1024;

/// Several command buffers may be in flight. Remember the immutable part
/// of the path data on the particular buffer that received it.
pub(super) struct InstanceBuffer {
    pub buffer: Retained<Buffer>,
    arena: ArenaMark,
    edges_at: usize,
}

impl InstanceBuffer {
    /// The tiles always start at zero. Edges come last, so an old offset
    /// is still usable if it clears the other slices and all edges fit.
    /// Return the offset to bind, which can differ from the packed layout.
    pub(super) fn write_paths<T>(&mut self, frame: &FrameData<T>, first_edge: usize) -> usize {
        let arena = frame.kept_paths();
        let mut kept = self.arena;
        if kept.id != arena.id || kept.tiles > arena.tiles || kept.edges > arena.edges {
            kept = ArenaMark::default();
        }
        if kept.edges == 0
            || self.edges_at < first_edge
            || self.edges_at + mem::size_of_val(&frame.path_edges[..]) > self.buffer.length()
        {
            self.edges_at = first_edge;
            kept.edges = 0;
        }
        write_tail(&self.buffer, 0, &frame.path_tiles, kept.tiles);
        write_tail(&self.buffer, self.edges_at, &frame.path_edges, kept.edges);
        self.arena = arena;
        self.edges_at
    }

    /// Glyph staging reuses the entire buffer and overwrites any paths.
    pub(super) fn staging(&mut self) -> &Buffer {
        self.arena = ArenaMark::default();
        &self.buffer
    }
}

fn write_tail<T: Copy>(buffer: &Buffer, offset: usize, values: &[T], kept: usize) {
    let (prefix, rest) = values.split_at(kept);
    if !rest.is_empty() {
        write_slice(buffer, offset + mem::size_of_val(prefix), rest);
    }
}

/// Instance buffers reused across frames, as GPUI pools them. Each frame writes
/// its instance data into one buffer, which goes back to the pool once the GPU
/// has finished the command buffer that read it. The pool holds as many buffers
/// as frames were ever in flight at once.
#[derive(Default)]
pub(super) struct InstancePool {
    free: Vec<InstanceBuffer>,
    in_flight: Vec<(Retained<CommandBuffer>, InstanceBuffer)>,
}

impl InstancePool {
    /// A buffer of at least `bytes` that no unfinished command buffer reads.
    pub(super) fn acquire(&mut self, device: &Device, bytes: usize) -> InstanceBuffer {
        let mut index = 0;
        while index < self.in_flight.len() {
            if matches!(
                self.in_flight[index].0.status(),
                MTLCommandBufferStatus::Completed | MTLCommandBufferStatus::Error
            ) {
                let (_, buffer) = self.in_flight.swap_remove(index);
                self.free.push(buffer);
            } else {
                index += 1;
            }
        }
        let fit = self
            .free
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.buffer.length() >= bytes)
            .min_by_key(|(_, entry)| entry.buffer.length())
            .map(|(index, _)| index);
        match fit {
            Some(index) => self.free.swap_remove(index),
            None => {
                // Every free buffer is too small for this frame and later ones like it.
                self.free.clear();
                let buffer = device
                    .newBufferWithLength_options(
                        bytes.max(MIN_INSTANCE_BUFFER_BYTES).next_power_of_two(),
                        MTLResourceOptions::CPUCacheModeWriteCombined
                            | MTLResourceOptions::StorageModeShared,
                    )
                    .expect("Metal could not allocate an instance buffer");
                InstanceBuffer {
                    buffer,
                    arena: ArenaMark::default(),
                    edges_at: 0,
                }
            }
        }
    }

    /// Returns `buffer` to the pool once `command_buffer` has completed.
    pub(super) fn retire(&mut self, command_buffer: &CommandBuffer, buffer: InstanceBuffer) {
        self.in_flight.push((command_buffer.retain(), buffer));
    }
}

/// Lays slices out one after another in one buffer.
#[derive(Default)]
pub(super) struct BufferLayout {
    bytes: usize,
}

impl BufferLayout {
    /// Reserves room for `values` and returns its offset.
    pub(super) fn reserve<T>(&mut self, values: &[T]) -> usize {
        let offset = self.bytes.next_multiple_of(BUFFER_OFFSET_ALIGNMENT);
        self.bytes = offset + mem::size_of_val(values).max(1);
        offset
    }

    /// Reserves room for `count` values of `T` and returns its offset.
    pub(super) fn reserve_count<T>(&mut self, count: usize) -> usize {
        let offset = self.bytes.next_multiple_of(BUFFER_OFFSET_ALIGNMENT);
        self.bytes = offset + (count * mem::size_of::<T>()).max(1);
        offset
    }

    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Copies `values` into `buffer` at `offset`, which `BufferLayout` reserved.
pub(super) fn write_slice<T: Copy>(buffer: &Buffer, offset: usize, values: &[T]) {
    let bytes = mem::size_of_val(values);
    assert!(
        offset + bytes <= buffer.length(),
        "instance data overruns its buffer"
    );
    // SAFETY: the range is within the buffer, checked above, and the source is a
    // slice of plain `Copy` data that cannot overlap the buffer's memory.
    unsafe {
        std::ptr::copy_nonoverlapping(
            values.as_ptr() as *const u8,
            buffer.contents().cast::<u8>().as_ptr().add(offset),
            bytes,
        );
    }
}
