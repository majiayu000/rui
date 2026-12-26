//! What a kept shaping result was shaped from, and trimming the kept results.

use super::super::hash::FastHasher;
use super::super::{BaseDirection, FontFeature, TextRequest};
use super::{MAX_RETAINED_SHAPE_GLYPHS, MAX_RETAINED_SHAPES, ShapedText, TextGlyphCache};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

pub(super) struct ShapedEntry {
    pub(super) content: String,
    pub(super) font_size: f32,
    pub(super) font_weight: u16,
    pub(super) font_family: Option<String>,
    pub(super) line_height: f32,
    pub(super) direction: BaseDirection,
    pub(super) font_features: Vec<FontFeature>,
    pub(super) text: Option<Arc<ShapedText>>,
    pub(super) last_used: u64,
}

impl ShapedEntry {
    pub(super) fn glyphs(&self) -> usize {
        self.text.as_ref().map_or(0, |text| text.glyphs.len())
    }

    pub(super) fn matches(&self, request: &TextRequest<'_>) -> bool {
        self.content == request.content
            && self.font_size.to_bits() == request.font_size.to_bits()
            && self.font_weight == request.font_weight
            && self.font_family.as_deref() == request.font_family
            && self.line_height.to_bits() == request.line_height.to_bits()
            && self.direction == request.direction
            && self.font_features == request.font_features
    }
}

/// Hashes a request without copying its text, so a hit allocates nothing.
pub(super) fn shape_hash(request: &TextRequest<'_>) -> u64 {
    let mut hasher = FastHasher::default();
    request.content.hash(&mut hasher);
    request.font_size.to_bits().hash(&mut hasher);
    request.font_weight.hash(&mut hasher);
    request.font_family.hash(&mut hasher);
    request.line_height.to_bits().hash(&mut hasher);
    request.direction.hash(&mut hasher);
    request.font_features.hash(&mut hasher);
    hasher.finish()
}

impl TextGlyphCache {
    pub fn begin_frame(&mut self) {
        // Do not keep a batch alive after the stream of new placements stops.
        if self.last_sprite_reuse != self.frame && self.spare_placements.capacity() != 0 {
            self.spare_placements = Vec::new();
        }
        if self.shapes.len() > MAX_RETAINED_SHAPES || self.shape_glyphs > MAX_RETAINED_SHAPE_GLYPHS
        {
            self.trim_shapes(
                MAX_RETAINED_SHAPES * 3 / 4,
                MAX_RETAINED_SHAPE_GLYPHS * 3 / 4,
            );
        }
        self.frame += 1;
    }

    /// Drops the least recently drawn shaped strings until at most `entries`
    /// strings of at most `glyphs` glyphs are kept, never one the previous
    /// frame drew.
    pub(super) fn trim_shapes(&mut self, entries: usize, glyphs: usize) {
        let previous = self.frame;
        let mut old: Vec<(u64, usize)> = self
            .shapes
            .values()
            .filter(|entry| entry.last_used < previous)
            .map(|entry| (entry.last_used, entry.glyphs()))
            .collect();
        old.sort_unstable();
        let (mut kept, mut kept_glyphs) = (self.shapes.len(), self.shape_glyphs);
        let mut newest_evicted = None;
        for &(frame, entry_glyphs) in &old {
            if kept <= entries && kept_glyphs <= glyphs {
                break;
            }
            (kept, kept_glyphs) = (kept - 1, kept_glyphs - entry_glyphs);
            newest_evicted = Some(frame);
        }
        let Some(newest_evicted) = newest_evicted else {
            return;
        };
        let before = self.shapes.len();
        let mut evicted_glyphs = 0;
        self.shapes.retain(|_, entry| {
            let keep = entry.last_used > newest_evicted;
            if !keep {
                evicted_glyphs += entry.glyphs();
            }
            keep
        });
        self.shape_glyphs -= evicted_glyphs;
        self.evicted_shapes += before - self.shapes.len();
        // Keep buffers only from discarded placements and only up to the
        // quarter of the shape budget the trim makes available for new lines.
        self.spare_placements.clear();
        let mut room = (MAX_RETAINED_SHAPE_GLYPHS / 4)
            .min(MAX_RETAINED_SHAPE_GLYPHS.saturating_sub(self.shape_glyphs));
        self.placed.retain(|_, placed| {
            if Arc::strong_count(&placed.text) > 1 {
                return true;
            }
            let capacity = placed.sprites.capacity();
            if capacity <= room && self.spare_placements.len() < MAX_RETAINED_SHAPES / 4 {
                room -= capacity;
                // A weak reference can still exist after the last external
                // strong reference went away. Take only uniquely owned storage.
                let glyphs = Arc::get_mut(&mut placed.text)
                    .filter(|text| text.glyphs.capacity() == capacity)
                    .map(|text| std::mem::take(&mut text.glyphs))
                    .unwrap_or_default();
                self.spare_placements
                    .push((std::mem::take(&mut placed.sprites), glyphs));
            }
            false
        });
    }
}
