//! Staging memory kept for frames that each upload megabytes of paths.
//!
//! The queue makes a staging buffer for every write and drops it when the write
//! is done, so an animation of large paths pays for fresh memory each frame.
//! Once a second frame in a row is that large, a belt of its own keeps the
//! chunks, until frames are small again.

/// Most bytes a kept chunk holds; the queue takes larger uploads.
const MOST_BYTES: usize = 32 * 1024 * 1024;

/// Frames without a large upload after which the chunks are given back.
const UNUSED_FRAMES: u32 = 30;

#[derive(Default)]
pub(super) struct PathStaging {
    belt: Option<wgpu::util::StagingBelt>,
    /// The size of the belt's chunks.
    chunk: usize,
    /// The last frame uploaded this much too.
    again: bool,
    /// Frames since the belt was used.
    unused: u32,
}

impl PathStaging {
    /// Whether the belt takes `bytes` of path data in this frame, in at most two
    /// parts, or the queue should. `large` says whether they are more than the
    /// frame's own chunk takes.
    pub(super) fn prepare(&mut self, device: &wgpu::Device, bytes: usize, large: bool) -> bool {
        let again = std::mem::replace(&mut self.again, large);
        // The parts start at the alignment mapped memory needs.
        let bytes = bytes + 2 * wgpu::MAP_ALIGNMENT as usize;
        // A chunk much too large counts as unused, so it is replaced in time.
        if large && bytes > self.chunk / 4 {
            self.unused = 0;
        } else {
            self.unused += 1;
            if self.unused > UNUSED_FRAMES {
                (self.belt, self.chunk) = (None, 0);
            }
        }
        if !large || !again || bytes > MOST_BYTES {
            return false;
        }
        if self.belt.is_none() || self.chunk < bytes {
            self.chunk = bytes.next_power_of_two();
            let belt = wgpu::util::StagingBelt::new(device.clone(), self.chunk as u64);
            self.belt = Some(belt);
        }
        true
    }

    pub(super) fn belt(&mut self) -> Option<&mut wgpu::util::StagingBelt> {
        self.belt.as_mut()
    }

    /// Before the commands that copy from the belt are submitted.
    pub(super) fn finish(&mut self) {
        self.belt.iter_mut().for_each(|belt| belt.finish());
    }

    /// Once they are.
    pub(super) fn recall(&mut self) {
        self.belt.iter_mut().for_each(|belt| belt.recall());
    }

    /// The size of the chunks kept, for tests.
    #[cfg(test)]
    pub(super) fn chunk(&self) -> usize {
        self.chunk
    }
}
