//! Staging memory kept for frames that each upload megabytes of paths.
//!
//! The queue makes a staging buffer for every write and drops it when the write
//! is done, so an animation of large paths pays for fresh memory each frame.
//! Once a second frame in a row is that large, chunks that each hold a frame's
//! path data are kept, until frames are small again.
//!
//! Unlike `wgpu::util::StagingBelt`, which panics when the device cannot give it
//! memory, this then leaves the upload to the queue.

use std::sync::{Arc, Mutex, PoisonError};

/// Most bytes a kept chunk holds; the queue takes larger uploads.
const MOST_BYTES: usize = 32 * 1024 * 1024;

/// Frames without a large upload after which the chunks are given back.
const UNUSED_FRAMES: u32 = 30;

/// Chunks mapped again, which the device's callbacks add to.
type Free = Arc<Mutex<Vec<wgpu::Buffer>>>;

#[derive(Default)]
pub(super) struct PathStaging {
    /// Chunks of the present size; replaced along with it, so that others still
    /// in use are dropped once they come back.
    free: Free,
    /// The chunk this frame's commands copy from.
    used: Option<wgpu::Buffer>,
    /// The size of the chunks, 0 while none are kept.
    chunk: usize,
    /// The last frame uploaded this much too.
    again: bool,
    /// Frames since a chunk was used.
    unused: u32,
}

impl PathStaging {
    /// Whether a chunk is to take `bytes` of path data in this frame, or the
    /// queue should. `large` says whether they are more than the frame's own
    /// chunk takes.
    pub(super) fn prepare(&mut self, bytes: usize, large: bool) -> bool {
        let again = std::mem::replace(&mut self.again, large);
        // A chunk much too large counts as unused, so it is replaced in time.
        if large && bytes > self.chunk / 4 {
            self.unused = 0;
        } else {
            self.unused += 1;
            if self.unused > UNUSED_FRAMES {
                self.resize(0);
            }
        }
        if !large || !again || bytes > MOST_BYTES {
            return false;
        }
        if self.chunk < bytes {
            self.resize(bytes.next_power_of_two());
        }
        true
    }

    fn resize(&mut self, chunk: usize) {
        self.free = Free::default();
        self.chunk = chunk;
    }

    /// Copies `parts` to their offsets in `to` with `encoder`'s commands. Returns
    /// false, having done nothing, when the device has no memory for them.
    pub(super) fn write(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        to: &wgpu::Buffer,
        parts: [(u64, &[u8]); 2],
    ) -> bool {
        let free = self
            .free
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let chunk = free.unwrap_or_else(|| mapped(device, self.chunk));
        let Ok(mut view) = chunk.get_mapped_range_mut(..) else {
            return false;
        };
        let mut start = 0;
        for (_, bytes) in parts {
            view.slice(start..start + bytes.len())
                .copy_from_slice(bytes);
            start += bytes.len();
        }
        drop(view);
        chunk.unmap();
        let mut start = 0;
        for (offset, bytes) in parts {
            let size = bytes.len() as u64;
            if size != 0 {
                encoder.copy_buffer_to_buffer(&chunk, start, to, offset, size);
            }
            start += size;
        }
        self.used = Some(chunk);
        true
    }

    /// Once the commands that copy from the chunk are submitted.
    pub(super) fn recall(&mut self) {
        if let Some(chunk) = self.used.take() {
            let free = Arc::clone(&self.free);
            let again = chunk.clone();
            chunk.map_async(wgpu::MapMode::Write, .., move |mapped| {
                if mapped.is_ok() {
                    free.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(again);
                }
            });
        }
    }

    /// The size of the chunks kept, for tests.
    #[cfg(test)]
    pub(super) fn chunk(&self) -> usize {
        self.chunk
    }
}

/// A mapped buffer of `size` bytes, or one that cannot be written when the device
/// is lost or out of memory. The application is not told: the queue tells it if
/// the same becomes of the write it does instead.
fn mapped(device: &wgpu::Device, size: usize) -> wgpu::Buffer {
    let _untold = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rui path staging"),
        size: size as u64,
        usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: true,
    })
}

/// Whether `buffer`, just created, is known to be there: the device had memory
/// for it, its limits allow it, and the device is not lost.
pub(super) fn is_made(device: &wgpu::Device, queue: &wgpu::Queue, buffer: &wgpu::Buffer) -> bool {
    // An empty write is checked like any other and does nothing.
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    queue.write_buffer(buffer, 0, &[]);
    let error = std::pin::pin!(scope.pop());
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    // In a browser the answer comes later, and the queue goes on taking the paths.
    let std::task::Poll::Ready(None) = error.poll(&mut context) else {
        return false;
    };
    // A lost device reports nothing, but maps no new memory either.
    let probe = mapped(device, wgpu::MAP_ALIGNMENT as usize);
    probe.get_mapped_range_mut(..).is_ok()
}
