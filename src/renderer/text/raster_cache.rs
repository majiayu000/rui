//! Bounded cache of rasterized text runs.

use super::*;

type RasterBucket = SmallVec<[(GlyphResourceKey, u32, Arc<TextRasterEntry>); 1]>;

pub struct TextRasterCache {
    pub(super) measurer: TextMeasureCache,
    pub(super) font_generation: usize,
    pub(super) resources: RendererResourceCache<u32>,
    pub(super) entries: FastMap<u64, RasterBucket>,
    pub(super) id_to_hash: FastMap<u32, u64>,
    pub(super) next_slot_id: u32,
}

impl TextRasterCache {
    pub fn new() -> Self {
        let measurer = TextMeasureCache::new();
        let font_generation = measurer.font_generation;
        Self {
            measurer,
            font_generation,
            resources: RendererResourceCache::unbounded(RendererResourceKind::Glyph),
            entries: FastMap::default(),
            id_to_hash: FastMap::default(),
            next_slot_id: 1,
        }
    }

    pub fn with_limits(max_entries: usize, max_bytes: usize) -> Self {
        let measurer = TextMeasureCache::new();
        let font_generation = measurer.font_generation;
        Self {
            measurer,
            font_generation,
            resources: RendererResourceCache::new(
                RendererResourceKind::Glyph,
                max_entries,
                max_bytes,
            ),
            entries: FastMap::default(),
            id_to_hash: FastMap::default(),
            next_slot_id: 1,
        }
    }

    pub fn begin_frame(&mut self) {
        self.resources.begin_frame();
    }

    pub fn resource_stats(&self) -> RendererResourceStats {
        self.resources.stats()
    }

    pub fn dispose(
        &mut self,
        key: &GlyphResourceKey,
    ) -> Result<crate::renderer::RendererResourceHandle, TextError> {
        let hash = key.fast_hash();
        let mut removed_slot = None;
        let mut remove_bucket = false;
        if let Some(bucket) = self.entries.get_mut(&hash)
            && let Some(pos) = bucket.iter().position(|(stored, _, _)| stored == key)
        {
            let (_, slot_id, _) = bucket.swap_remove(pos);
            removed_slot = Some(slot_id);
            remove_bucket = bucket.is_empty();
        }
        if remove_bucket {
            self.entries.remove(&hash);
        }
        let Some(slot_id) = removed_slot else {
            return Err(RendererResourceError::missing(RendererResourceKind::Glyph, 0).into());
        };
        self.id_to_hash.remove(&slot_id);
        Ok(self.resources.dispose(&slot_id)?)
    }

    pub fn resolve(
        &mut self,
        request: TextRequest<'_>,
    ) -> Result<Option<Arc<TextRasterEntry>>, TextError> {
        if request.content.is_empty() || request.font_size <= 0.0 || request.line_height <= 0.0 {
            return Ok(None);
        }

        let hash = GlyphResourceKey::hash_request(&request);
        self.measurer.sync_font_snapshot();
        self.invalidate_for_font_generation_change();
        if let Some(error) = self.measurer.font_error.as_ref() {
            return Err(font_io_text_error(error));
        }
        if let Some(bucket) = self.entries.get(&hash)
            && let Some((_, slot_id, entry)) = bucket
                .iter()
                .find(|(stored, _, _)| stored.matches_request(&request))
        {
            let slot_id = *slot_id;
            let entry = Arc::clone(entry);
            let allocation = self.resources.resolve(slot_id, entry.pixels.len())?;
            self.drop_evicted(allocation.evicted);
            return Ok(Some(entry));
        }

        let prepared = self.measurer.prepare_fonts(request.font_family);
        self.invalidate_for_font_generation_change();
        prepared?;
        let primary_index = self
            .measurer
            .primary_font_index_prepared(request.font_family, request.font_weight)?;
        let plan = self.measurer.shape_with_primary(request, primary_index);
        let metrics = plan.metrics();
        if metrics.ink_bounds.is_empty() {
            return Ok(None);
        }

        let pixels = rasterize_with_plan(
            self.measurer.fonts.as_slice(),
            primary_index,
            request,
            metrics,
            &plan,
        );
        let slot_id = self.next_slot_id;
        self.next_slot_id = self.next_slot_id.wrapping_add(1).max(1);
        let allocation = self.resources.resolve(slot_id, pixels.len())?;
        self.drop_evicted(allocation.evicted);

        let key = GlyphResourceKey::new(
            request.content,
            request.font_size,
            request.font_weight,
            request.font_family,
            request.line_height,
        )
        .with_direction(request.direction)
        .with_font_features(request.font_features);
        let entry = Arc::new(TextRasterEntry {
            id: allocation.handle.id.as_u32(),
            metrics,
            pixels,
        });
        self.entries
            .entry(hash)
            .or_default()
            .push((key, slot_id, entry.clone()));
        self.id_to_hash.insert(slot_id, hash);
        Ok(Some(entry))
    }

    fn drop_evicted(&mut self, evicted: Vec<u32>) {
        for slot_id in evicted {
            if let Some(hash) = self.id_to_hash.remove(&slot_id) {
                let mut remove_bucket = false;
                if let Some(bucket) = self.entries.get_mut(&hash) {
                    if let Some(pos) = bucket.iter().position(|(_, id, _)| *id == slot_id) {
                        bucket.swap_remove(pos);
                    }
                    remove_bucket = bucket.is_empty();
                }
                if remove_bucket {
                    self.entries.remove(&hash);
                }
            }
        }
    }

    fn invalidate_for_font_generation_change(&mut self) {
        if self.measurer.font_generation != self.font_generation {
            self.entries.clear();
            self.id_to_hash.clear();
            self.resources.clear();
            self.font_generation = self.measurer.font_generation;
        }
    }
}


impl Default for TextRasterCache {
    fn default() -> Self {
        Self::new()
    }
}

