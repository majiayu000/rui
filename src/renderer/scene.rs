//! Scene graph - collects primitives for rendering

use crate::core::ElementId;
use crate::core::geometry::{Bounds, Point, Size};
use crate::renderer::primitives::{Primitive, Reach};
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

mod accessibility_regions;
mod damage;
mod overlay;
pub use overlay::{OVERLAY_Z, Overlay};
mod hit_index;
pub use hit_index::{HitRegion, Layer, LayerId, ZIndex};
use hit_index::{HIT_INDEX_EARLY_QUERIES, HIT_INDEX_MIN_QUERIES, HIT_INDEX_MIN_REGIONS, HitIndex, topmost};

/// Source of [`Scene::frame`] ids, unique across scenes so a range recorded in
/// one scene is never replayed from another.
static NEXT_SCENE_FRAME: AtomicU64 = AtomicU64::new(1);

/// A scene collects all primitives to be rendered in a frame
pub struct Scene {
    /// All primitives in draw order
    pub(crate) primitives: Vec<Primitive>,

    /// Primitives of the frame before, which [`Scene::replay`] moves ranges out of.
    previous_primitives: Vec<Primitive>,

    /// What memoizable subtrees painted this frame and the one before, kept
    /// here rather than in each element so elements stay small and painting
    /// allocates nothing per element.
    records: Vec<PaintRecord>,
    previous_records: Vec<PaintRecord>,

    /// Id of the frame being painted, and of the one in `previous_primitives`.
    frame: u64,
    previous_frame: u64,
    /// Frame id under which `records` / `previous_records` were stored. Differs
    /// from `frame` after `replay_whole_frame_in_place`, which advances `frame`
    /// while leaving elements' `PaintSlot` ids pointing at `records_frame`.
    records_frame: u64,
    previous_records_frame: u64,

    /// Primitives this frame took from the previous one by [`Scene::replay`].
    replayed: usize,

    /// Ranges of this frame replayed in place and in order, which drew exactly
    /// what they drew in the previous frame.
    unchanged: Vec<Range<usize>>,
    /// Each range replayed in place, with where it came from.
    in_place_sources: Vec<damage::InPlaceSource>,
    /// End of the last range replayed from the previous frame, to notice a
    /// replay that changed order.
    replayed_from: usize,
    /// Where moved or reordered replays drew, before and after.
    moved: Reach,

    /// Layer stack for nested clipping
    layer_stack: SmallVec<[Bounds; 8]>,

    /// Render layers for future z-order and event targeting.
    layers: Vec<Layer>,

    /// Root layer hit regions from the previous frame, for in-place/translated replay.
    previous_root_hits: Vec<HitRegion>,

    /// Focus element passed to paint in this frame and the previous frame.
    painted_focused: Option<ElementId>,
    previous_focused: Option<ElementId>,

    /// Active render-layer stack.
    active_layers: SmallVec<[LayerId; 8]>,

    accessibility_regions: accessibility_regions::AccessibilityRegions,

    next_hit_order: usize,

    /// Hit tests since the last `clear`, which decide when to build `hit_index`.
    hit_queries: Cell<usize>,

    hit_index: RefCell<HitIndex>,

    overlays: overlay::OverlayLayers,

    /// The texts painted into a scene a selection scope collects them with,
    /// in paint order. `None` in every other scene.
    pub(crate) selection: Option<Vec<crate::elements::selection::SelectableLeaf>>,
}

impl Scene {
    pub fn new() -> Self {
        let root_id = LayerId(0);
        let frame = NEXT_SCENE_FRAME.fetch_add(1, Ordering::Relaxed);
        Self {
            primitives: Vec::new(),
            previous_primitives: Vec::new(),
            records: Vec::new(),
            previous_records: Vec::new(),
            frame,
            previous_frame: 0,
            records_frame: frame,
            previous_records_frame: 0,
            replayed: 0,
            unchanged: Vec::new(),
            in_place_sources: Vec::new(),
            replayed_from: 0,
            moved: Reach::Nothing,
            layer_stack: SmallVec::new(),
            layers: vec![Layer::new(root_id, 0, ZIndex::ROOT, None)],
            previous_root_hits: Vec::new(),
            painted_focused: None,
            previous_focused: None,
            active_layers: smallvec::smallvec![root_id],
            accessibility_regions: Default::default(),
            next_hit_order: 0,
            hit_queries: Cell::new(0),
            hit_index: RefCell::default(),
            overlays: overlay::OverlayLayers::default(),
            selection: None,
        }
    }

    /// Clear the scene for a new frame
    pub fn clear(&mut self) {
        // The frame just painted becomes the one later paints replay from.
        std::mem::swap(&mut self.primitives, &mut self.previous_primitives);
        self.primitives.clear();
        std::mem::swap(&mut self.records, &mut self.previous_records);
        self.records.clear();
        self.previous_frame = self.frame;
        self.previous_records_frame = self.records_frame;
        self.frame = NEXT_SCENE_FRAME.fetch_add(1, Ordering::Relaxed);
        self.records_frame = self.frame;
        self.previous_focused = self.painted_focused;
        self.painted_focused = None;
        self.replayed = 0;
        self.unchanged.clear();
        self.in_place_sources.clear();
        self.replayed_from = 0;
        self.moved = Reach::Nothing;
        self.layer_stack.clear();
        self.layers.truncate(1);
        if let Some(root) = self.layers.first_mut() {
            std::mem::swap(&mut root.hit_regions, &mut self.previous_root_hits);
            root.reset_root();
        } else {
            self.previous_root_hits.clear();
            self.layers.push(Layer::new(LayerId(0), 0, ZIndex::ROOT, None));
        }
        self.active_layers.clear();
        self.accessibility_regions.clear();
        self.active_layers.push(LayerId(0));
        self.next_hit_order = 0;
        self.hit_queries.set(0);
        self.hit_index.get_mut().clear();
        self.overlays.clear();
    }

    /// Insert a primitive into the scene
    pub fn insert(&mut self, primitive: Primitive) {
        if let Some(overlay) = self.overlays.target() {
            overlay.push(primitive);
            return;
        }
        let primitive_index = self.primitives.len();
        self.primitives.push(primitive);
        if let Some(layer) = self.active_layer_mut() {
            layer.primitive_indices.push(primitive_index);
        }
    }

    /// Keep `record` for the next frame and return its index in this one.
    pub(crate) fn record(&mut self, record: PaintRecord) -> u32 {
        self.records.push(record);
        (self.records.len() - 1) as u32
    }

    /// Record `index` of this frame, or of the previous one.
    pub(crate) fn paint_record(&self, frame: u64, index: u32) -> Option<PaintRecord> {
        let records = if frame == self.records_frame {
            &self.records
        } else if frame == self.previous_records_frame {
            &self.previous_records
        } else {
            return None;
        };
        records.get(index as usize).copied()
    }

    /// Frame id stamped into `PaintSlot`s for records stored in this scene.
    #[inline]
    pub(crate) fn records_frame(&self) -> u64 {
        self.records_frame
    }

    /// Frame id stamped into `PaintSlot`s for records replayable from the previous frame.
    #[inline]
    pub(crate) fn previous_records_frame(&self) -> u64 {
        self.previous_records_frame
    }

    /// Id of the frame being painted. Ranges recorded now can be replayed in
    /// the next frame, while [`Self::previous_frame`] returns this id.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Id of the frame [`Self::replay`] reads from.
    pub fn previous_frame(&self) -> u64 {
        self.previous_frame
    }

    /// Paint `range` of the previous frame's primitives again, moved by
    /// `(dx, dy)`, and return where they landed in this frame.
    ///
    /// The primitives are moved out of the previous frame, so each range can be
    /// replayed once. Fails, painting nothing, when the range is not in the
    /// previous frame or moving it would not give exactly the coordinates a
    /// repaint computes (see [`Primitive::translates_exactly`]).
    pub fn replay(&mut self, range: Range<usize>, dx: f32, dy: f32) -> Option<Range<usize>> {
        if range.end > self.previous_primitives.len() || range.start > range.end {
            return None;
        }
        let moved = dx != 0.0 || dy != 0.0;
        if moved
            && !self.previous_primitives[range.clone()]
                .iter()
                .all(|primitive| primitive.translates_exactly(dx, dy))
        {
            return None;
        }
        let start = self.primitives.len();
        // Drawn over something painted in between, or moved: its old and new
        // places change. In place and in order, nothing it covers does.
        let in_place = !moved && range.start >= self.replayed_from;
        let (range_start, range_end) = (range.start, range.end);
        self.replayed_from = range.end;
        if self.overlays.target().is_none() {
            let count = range.len();
            if in_place
                && start == 0
                && range_start == 0
                && range_end == self.previous_primitives.len()
                && self.layers.len() == 1
            {
                std::mem::swap(&mut self.primitives, &mut self.previous_primitives);
                self.previous_primitives.clear();
                if let Some(layer) = self.active_layer_mut() {
                    layer.primitive_indices.extend(0..count);
                }
            } else {
                self.primitives.reserve(count);
                if in_place {
                    for slot in &mut self.previous_primitives[range] {
                        let primitive = std::mem::replace(slot, Primitive::PopClip);
                        self.primitives.push(primitive);
                    }
                } else {
                    for slot in &mut self.previous_primitives[range] {
                        self.moved = union(self.moved, damage_reach(slot));
                        let mut primitive = std::mem::replace(slot, Primitive::PopClip);
                        if moved {
                            primitive.translate(dx, dy);
                        }
                        self.primitives.push(primitive);
                    }
                }
                let end = self.primitives.len();
                if let Some(layer) = self.active_layer_mut() {
                    layer.primitive_indices.extend(start..end);
                }
            }
        } else {
            for index in range {
                if !in_place {
                    self.moved = union(self.moved, damage_reach(&self.previous_primitives[index]));
                }
                let mut primitive =
                    std::mem::replace(&mut self.previous_primitives[index], Primitive::PopClip);
                if moved {
                    primitive.translate(dx, dy);
                }
                self.insert(primitive);
            }
        }
        self.replayed += self.primitives.len() - start;
        let end = self.primitives.len();
        if in_place {
            self.in_place_sources.push(damage::InPlaceSource {
                start,
                previous_start: range_start,
                previous_end: range_end,
            });
            match self.unchanged.last_mut() {
                Some(last) if last.end == start => last.end = end,
                _ => self.unchanged.push(start..end),
            }
        } else {
            for primitive in &self.primitives[start..end] {
                self.moved = union(self.moved, damage_reach(primitive));
            }
        }
        Some(start..end)
    }

    /// Where this frame can differ from the previous one: everything painted
    /// rather than replayed in place, everything of the previous frame that was
    /// not replayed, and both places of what moved.
    ///
    /// Only meaningful for a target that shows the previous frame
    /// ([`Self::previous_frame`]); anything else needs a full redraw.
    ///
    /// Only what can be seen in `visible` counts, so content that left the
    /// view or was not painted for being out of it does not.
    pub fn damage(&self, visible: Bounds) -> Reach {
        self.damage_before_previous(visible, self.previous_primitives.len())
    }

    /// Bounds of everything the primitives in `range` can draw on; covering
    /// everything when that has no bound.
    pub(crate) fn reach_of(&self, range: Range<usize>) -> Bounds {
        let mut reach: Option<Bounds> = None;
        for primitive in &self.primitives[range] {
            match primitive.reach() {
                Reach::Nothing => {}
                Reach::Within(bounds) => {
                    reach = Some(reach.map_or(bounds, |reach| reach.union(&bounds)));
                }
                Reach::Unbounded => {
                    // Finite, so moving it and testing it stay well defined.
                    return Bounds::from_xywh(
                        f32::MIN / 4.0,
                        f32::MIN / 4.0,
                        f32::MAX / 2.0,
                        f32::MAX / 2.0,
                    );
                }
            }
        }
        reach.unwrap_or(Bounds::from_xywh(0.0, 0.0, 0.0, 0.0))
    }

    /// What the memoizable subtrees painted so far this frame painted.
    pub(crate) fn paint_records(&self) -> &[PaintRecord] {
        &self.records
    }

    /// Primitives this frame replayed from the previous one instead of painting.
    pub fn replayed_len(&self) -> usize {
        self.replayed
    }

    /// Hit regions registered so far this frame.
    pub(crate) fn hit_region_count(&self) -> usize {
        self.next_hit_order
    }

    /// Accessibility regions registered so far this frame.
    pub(crate) fn accessibility_region_count(&self) -> usize {
        self.accessibility_regions.len()
    }

    pub(crate) fn accessibility_regions(&self) -> &HashMap<ElementId, Bounds> {
        self.accessibility_regions.by_id()
    }

    pub(crate) fn register_accessibility_region(&mut self, id: ElementId, bounds: Bounds) {
        self.accessibility_regions.register(id, bounds);
    }

    /// Advance the frame id while keeping the entire painted scene intact as an
    /// in-place replay of the previous frame (zero damage, zero copies).
    pub(crate) fn replay_whole_frame_in_place(&mut self) {
        self.previous_frame = self.frame;
        self.frame = NEXT_SCENE_FRAME.fetch_add(1, Ordering::Relaxed);
        self.previous_records_frame = 0;
        self.previous_focused = self.painted_focused;
        self.previous_primitives.clear();
        self.previous_records.clear();
        self.previous_root_hits.clear();
        let len = self.primitives.len();
        self.replayed = len;
        self.unchanged.clear();
        if len > 0 {
            self.unchanged.push(0..len);
        }
        self.in_place_sources.clear();
        self.replayed_from = len;
        self.moved = Reach::Nothing;
    }

    pub(crate) fn set_painted_focused(&mut self, focused: Option<ElementId>) {
        self.painted_focused = focused;
    }

    pub(crate) fn previous_focused(&self) -> Option<ElementId> {
        self.previous_focused
    }

    /// Replay root-layer unclipped hit regions `range` from the previous frame,
    /// shifted by `(dx, dy)`. Returns the new hit-region range on success.
    pub(crate) fn replay_root_hit_regions(
        &mut self,
        range: Range<usize>,
        dx: f32,
        dy: f32,
    ) -> Option<Range<usize>> {
        if self.layers.len() != 1
            || self.active_layers.len() != 1
            || self.current_clip().is_some()
            || self.overlays.target().is_some()
            || range.start > range.end
            || range.end > self.previous_root_hits.len()
        {
            return None;
        }
        let layer = self.layers.first_mut()?;
        if layer.has_custom_z {
            return None;
        }
        let start = layer.hit_regions.len();
        if range.is_empty() {
            return Some(start..start);
        }
        let moved = dx != 0.0 || dy != 0.0;
        let count = range.len();
        layer.hit_regions.reserve(count);
        for prev in &self.previous_root_hits[range] {
            if prev.z_index != layer.z_index {
                layer.has_custom_z = true;
            }
            let mut region = prev.clone();
            if moved {
                region.bounds.origin.x += dx;
                region.bounds.origin.y += dy;
                region.visible_bounds.origin.x += dx;
                region.visible_bounds.origin.y += dy;
            }
            region.order = self.next_hit_order;
            self.next_hit_order += 1;
            layer.push_hit_region(region);
        }
        let end = layer.hit_regions.len();
        let hit_index = self.hit_index.get_mut();
        hit_index.built = false;
        hit_index.grid_ready = false;
        Some(start..end)
    }

    /// Bring the previous frame's accessibility regions in `range` into this
    /// frame, moved by `dx, dy`, for a subtree whose paint is replayed.
    pub(crate) fn replay_accessibility_regions(
        &mut self,
        range: Range<usize>,
        dx: f32,
        dy: f32,
    ) -> Range<usize> {
        self.accessibility_regions.replay(range, dx, dy)
    }

    /// Push a render layer for future z-ordered painting and hit testing.
    pub fn push_render_layer(
        &mut self,
        z_index: impl Into<ZIndex>,
        clip_bounds: Option<Bounds>,
    ) -> LayerId {
        let id = LayerId(self.layers.len());
        let order = self.layers.len();
        let layer = Layer::new(id, order, z_index.into(), clip_bounds);
        self.layers.push(layer);
        self.active_layers.push(id);
        id
    }

    /// Pop the current render layer.
    pub fn pop_render_layer(&mut self) -> Option<LayerId> {
        if self.active_layers.len() <= 1 {
            return None;
        }
        self.active_layers.pop()
    }

    /// Get the current render layer ID.
    pub fn current_render_layer(&self) -> LayerId {
        self.active_layers.last().copied().unwrap_or(LayerId(0))
    }

    /// Get a layer by ID.
    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.get(id.index())
    }

    /// Iterate layers in creation order.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Return layers sorted by z-index, preserving creation order for ties.
    pub fn layers_in_z_order(&self) -> Vec<&Layer> {
        let mut layers: Vec<&Layer> = self.layers.iter().collect();
        layers.sort_by_key(|layer| (layer.z_index, layer.order));
        layers
    }

    /// Register a pointer hit region on the active layer.
    ///
    /// Returns false when the region is fully clipped.
    #[inline]
    pub fn register_hit_region(&mut self, id: ElementId, bounds: Bounds) -> bool {
        let layer_idx = self.current_render_layer().index();
        let z_index = self
            .layers
            .get(layer_idx)
            .map_or(ZIndex::ROOT, |layer| layer.z_index);
        self.register_hit_region_in_layer(layer_idx, id, bounds, z_index)
    }

    /// Register a pointer hit region with an explicit z-index override.
    ///
    /// Returns false when the region is fully clipped.
    #[inline]
    pub fn register_hit_region_at(
        &mut self,
        id: ElementId,
        bounds: Bounds,
        z_index: impl Into<ZIndex>,
    ) -> bool {
        let layer_idx = self.current_render_layer().index();
        self.register_hit_region_in_layer(layer_idx, id, bounds, z_index.into())
    }

    #[inline]
    fn register_hit_region_in_layer(
        &mut self,
        layer_idx: usize,
        id: ElementId,
        bounds: Bounds,
        z_index: ZIndex,
    ) -> bool {
        self.accessibility_regions.register(id, bounds);
        let layer = self.layers.get_mut(layer_idx);
        let mut visible = bounds;
        if let Some(render_clip) = layer.as_ref().and_then(|layer| layer.clip_bounds) {
            let Some(clipped) = visible.intersection(&render_clip) else {
                return false;
            };
            visible = clipped;
        }
        if !self.layer_stack.is_empty() {
            for clip in &self.layer_stack {
                let Some(clipped) = visible.intersection(clip) else {
                    return false;
                };
                visible = clipped;
            }
        }

        let order = self.next_hit_order;
        self.next_hit_order = order + 1;
        if let Some(layer) = layer {
            if z_index != layer.z_index {
                layer.has_custom_z = true;
            }
            layer.push_hit_region(HitRegion {
                id,
                bounds,
                visible_bounds: visible,
                z_index,
                order,
            });
        }
        let hit_index = self.hit_index.get_mut();
        hit_index.built = false;
        hit_index.grid_ready = false;
        true
    }

    /// Hit test a point, returning the topmost registered element.
    ///
    /// Single-z scenes query an incremental 2-level bounding-box hierarchy from
    /// the very first hit test without building a grid. Multi-layer or custom-z
    /// scenes scan initially and build a flat CSR grid once repeated queries
    /// justify indexing.
    pub fn hit_test(&self, point: Point) -> Option<ElementId> {
        if self.next_hit_order == 0 || !point.x.is_finite() && point.x.is_nan() || point.y.is_nan()
        {
            return None;
        }
        let queries = self.hit_queries.get() + 1;
        self.hit_queries.set(queries);
        let should_index = self.next_hit_order >= HIT_INDEX_MIN_REGIONS
            && (queries >= HIT_INDEX_MIN_QUERIES
                || (queries >= HIT_INDEX_EARLY_QUERIES && self.next_hit_order >= 1_024));
        if self.layers.len() == 1 && !self.layers[0].has_custom_z {
            if should_index && !self.hit_index.borrow().built {
                self.hit_index.borrow_mut().built = true;
            }
            return self.layers[0].hit_test_single_z(point);
        }
        if !should_index {
            let regions = self
                .layers
                .iter()
                .flat_map(|layer| layer.hit_regions.iter());
            return topmost(regions, point);
        }

        let mut index = self.hit_index.borrow_mut();
        if !index.grid_ready {
            index.build(&self.layers);
        }
        if index.single_z {
            let regions = &self.layers[0].hit_regions;
            let cell_hit = index
                .cell_entries(point)
                .iter()
                .map(|&(_, slot)| &regions[slot as usize])
                .find(|region| region.contains(point));
            let over_hit = index
                .oversized
                .iter()
                .map(|&(_, slot)| &regions[slot as usize])
                .find(|region| region.contains(point));
            return match (cell_hit, over_hit) {
                (Some(a), Some(b)) => Some(if a.order >= b.order { a.id } else { b.id }),
                (Some(hit), None) | (None, Some(hit)) => Some(hit.id),
                (None, None) => None,
            };
        }
        let regions = index
            .candidates(point)
            .map(|(layer, slot)| &self.layers[layer].hit_regions[slot]);
        topmost(regions, point)
    }

    /// Push a clipping layer
    pub fn push_layer(&mut self, bounds: Bounds) {
        let effective = match self.layer_stack.last() {
            Some(parent) => parent
                .intersection(&bounds)
                .unwrap_or_else(|| Bounds::from_xywh(0.0, 0.0, 0.0, 0.0)),
            None => bounds,
        };
        self.layer_stack.push(effective);
        self.insert(Primitive::PushClip {
            bounds,
            corner_radii: Default::default(),
        });
    }

    /// Pop the current clipping layer
    pub fn pop_layer(&mut self) {
        self.layer_stack.pop();
        self.insert(Primitive::PopClip);
    }

    /// Get the current clipping bounds
    pub fn current_clip(&self) -> Option<Bounds> {
        self.layer_stack.last().copied()
    }

    /// Get number of primitives
    pub fn len(&self) -> usize {
        self.primitives.len()
    }

    /// Check if scene is empty
    pub fn is_empty(&self) -> bool {
        self.primitives.is_empty()
    }

    /// End the frame's painting: overlays are appended over the rest.
    pub fn finish(&mut self) {
        self.flush_overlays();
    }

    /// Iterate over primitives
    pub fn primitives(&self) -> &[Primitive] {
        &self.primitives
    }

    fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        let id = self.current_render_layer();
        self.layers.get_mut(id.index())
    }

    pub(crate) fn visible_bounds_for(&self, bounds: Bounds) -> Option<Bounds> {
        let mut visible = bounds;

        if let Some(render_clip) = self
            .layer(self.current_render_layer())
            .and_then(|layer| layer.clip_bounds())
        {
            visible = visible.intersection(&render_clip)?;
        }

        for clip in &self.layer_stack {
            visible = visible.intersection(clip)?;
        }

        Some(visible)
    }
}

/// What a memoizable subtree painted in a frame, for the next one to replay
/// moved by its change of origin, or to leave out while it cannot be seen.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PaintRecord {
    /// The primitives are in the frame's range `start..end`; false when the
    /// subtree was left out.
    pub(crate) painted: bool,
    /// The primitives were replayed from the previous frame, not painted.
    pub(crate) replayed: bool,
    pub(crate) start: u32,
    pub(crate) end: u32,
    /// The accessibility regions the subtree registered are the frame's
    /// `regions_start..regions_end`, in paint order.
    pub(crate) regions_start: u32,
    pub(crate) regions_end: u32,
    pub(crate) origin: Point,
    /// Unrounded layout, with its origin summed from the root as taffy sums it.
    pub(crate) unrounded_origin: Point,
    pub(crate) unrounded_size: Size,
    /// What the primitives can draw on at `origin`; everything when that has
    /// no bound.
    pub(crate) reach: Bounds,
}

/// What a primitive's appearing or going away can change on screen.
fn damage_reach(primitive: &Primitive) -> Reach {
    match primitive {
        // A clip changes only what is drawn inside it.
        Primitive::PushClip { bounds, .. } => Reach::Within(*bounds),
        Primitive::PopClip => Reach::Nothing,
        primitive => primitive.reach(),
    }
}

fn union(a: Reach, b: Reach) -> Reach {
    match (a, b) {
        (Reach::Unbounded, _) | (_, Reach::Unbounded) => Reach::Unbounded,
        (Reach::Nothing, other) | (other, Reach::Nothing) => other,
        (Reach::Within(a), Reach::Within(b)) => Reach::Within(a.union(&b)),
    }
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
