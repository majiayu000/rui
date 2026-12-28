//! Scene graph - collects primitives for rendering

use crate::core::ElementId;
use crate::core::geometry::{Bounds, Point, Size};
use crate::renderer::primitives::{Primitive, Reach};
use crate::renderer::text::FastMap;
use smallvec::SmallVec;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

mod accessibility_regions;
mod damage;
mod hit_index;
use hit_index::{
    HIT_BLOCK_SIZE, HIT_INDEX_FULL_SCANS, HIT_INDEX_MIN_REGIONS, HitBlock, HitIndex, topmost,
};
mod overlay;
pub use overlay::{OVERLAY_Z, Overlay};

/// Source of [`Scene::frame`] ids, unique across scenes so a range recorded in
/// one scene is never replayed from another.
static NEXT_SCENE_FRAME: AtomicU64 = AtomicU64::new(1);

/// Draw order for scene layers and hit regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct ZIndex(pub i32);

impl ZIndex {
    pub const ROOT: Self = Self(0);

    pub const fn new(value: i32) -> Self {
        Self(value)
    }
}

impl From<i32> for ZIndex {
    fn from(value: i32) -> Self {
        Self(value)
    }
}

/// Identifier for a scene layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayerId(usize);

impl LayerId {
    pub const fn index(self) -> usize {
        self.0
    }
}

/// A pointer-hit region registered during painting.
#[derive(Debug, Clone, PartialEq)]
pub struct HitRegion {
    pub id: ElementId,
    pub bounds: Bounds,
    pub visible_bounds: Bounds,
    pub z_index: ZIndex,
    order: usize,
}

impl HitRegion {
    fn contains(&self, point: Point) -> bool {
        self.visible_bounds.contains(point)
    }
}

/// A render layer groups primitives and hit regions at a z-index.
#[derive(Debug, Clone)]
pub struct Layer {
    id: LayerId,
    order: usize,
    z_index: ZIndex,
    clip_bounds: Option<Bounds>,
    primitive_indices: Vec<usize>,
    hit_regions: Vec<HitRegion>,
    hit_blocks: SmallVec<[HitBlock; 1]>,
}

impl Layer {
    fn new(id: LayerId, order: usize, z_index: ZIndex, clip_bounds: Option<Bounds>) -> Self {
        Self {
            id,
            order,
            z_index,
            clip_bounds,
            primitive_indices: Vec::new(),
            hit_regions: Vec::new(),
            hit_blocks: SmallVec::new(),
        }
    }

    fn register_hit(&mut self, region: HitRegion) {
        let block = HitBlock::from_bounds(region.visible_bounds);
        if self.hit_regions.len().is_multiple_of(HIT_BLOCK_SIZE) {
            self.hit_blocks.push(block);
        } else {
            self.hit_blocks
                .last_mut()
                .expect("open hit block")
                .extend(block);
        }
        self.hit_regions.push(region);
    }

    fn hit_candidates(&self, point: Point) -> impl Iterator<Item = &[HitRegion]> {
        self.hit_blocks
            .iter()
            .zip(self.hit_regions.chunks(HIT_BLOCK_SIZE))
            .filter_map(move |(block, regions)| block.contains(point).then_some(regions))
    }

    pub fn id(&self) -> LayerId {
        self.id
    }

    pub fn z_index(&self) -> ZIndex {
        self.z_index
    }

    pub fn clip_bounds(&self) -> Option<Bounds> {
        self.clip_bounds
    }

    pub fn primitive_indices(&self) -> &[usize] {
        &self.primitive_indices
    }

    pub fn hit_regions(&self) -> &[HitRegion] {
        &self.hit_regions
    }
}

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

    /// Primitives this frame took from the previous one by [`Scene::replay`].
    replayed: usize,

    /// A frame without clips needs no clip-scope comparison.
    has_clips: bool,
    previous_has_clips: bool,

    /// Ranges of this frame replayed in place and in order, which drew exactly
    /// what they drew in the previous frame.
    unchanged: Vec<Range<usize>>,
    /// Ordered replay sources with unmodified clip commands.
    in_place_sources: Vec<damage::InPlaceSource>,
    /// Furthest end replayed from the previous frame. Every earlier range
    /// crosses at least one replay, even after another jump backwards.
    replayed_from: usize,
    /// Where moved or reordered replays drew, before and after.
    moved: Reach,

    /// Layer stack for nested clipping
    layer_stack: SmallVec<[Bounds; 8]>,

    /// Render layers for future z-order and event targeting.
    layers: Vec<Layer>,

    /// Active render-layer stack.
    active_layers: SmallVec<[LayerId; 8]>,

    accessibility_regions: accessibility_regions::AccessibilityRegions,

    next_hit_order: usize,

    /// Region and block bounds tested during this frame.
    hit_regions_scanned: Cell<usize>,

    hit_index: RefCell<HitIndex>,

    overlays: overlay::OverlayLayers,

    /// A list received a scroll request after layout and still needs new rows.
    pub(crate) pending_scroll_layout: bool,

    /// The texts painted into a scene a selection scope collects them with,
    /// in paint order. `None` in every other scene.
    pub(crate) selection: Option<Vec<crate::elements::selection::SelectableLeaf>>,
}

impl Scene {
    pub fn new() -> Self {
        let root_id = LayerId(0);
        Self {
            primitives: Vec::new(),
            previous_primitives: Vec::new(),
            records: Vec::new(),
            previous_records: Vec::new(),
            frame: NEXT_SCENE_FRAME.fetch_add(1, Ordering::Relaxed),
            previous_frame: 0,
            replayed: 0,
            has_clips: false,
            previous_has_clips: false,
            unchanged: Vec::new(),
            in_place_sources: Vec::new(),
            replayed_from: 0,
            moved: Reach::Nothing,
            layer_stack: SmallVec::new(),
            layers: vec![Layer::new(root_id, 0, ZIndex::ROOT, None)],
            active_layers: smallvec::smallvec![root_id],
            accessibility_regions: Default::default(),
            next_hit_order: 0,
            hit_regions_scanned: Cell::new(0),
            hit_index: RefCell::default(),
            overlays: overlay::OverlayLayers::default(),
            pending_scroll_layout: false,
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
        self.frame = NEXT_SCENE_FRAME.fetch_add(1, Ordering::Relaxed);
        self.replayed = 0;
        self.previous_has_clips = std::mem::take(&mut self.has_clips);
        self.unchanged.clear();
        self.in_place_sources.clear();
        self.replayed_from = 0;
        self.moved = Reach::Nothing;
        self.layer_stack.clear();
        self.layers.truncate(1);
        let root = &mut self.layers[0];
        root.primitive_indices.clear();
        root.hit_regions.clear();
        root.hit_blocks.clear();
        self.active_layers.clear();
        self.active_layers.push(root.id);
        self.accessibility_regions.clear();
        self.next_hit_order = 0;
        self.hit_regions_scanned.set(0);
        self.hit_index.get_mut().clear();
        self.overlays.clear();
        self.pending_scroll_layout = false;
    }

    /// Insert a primitive into the scene
    pub fn insert(&mut self, primitive: Primitive) {
        if matches!(primitive, Primitive::PushClip { .. }) {
            self.has_clips = true;
        }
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
        let records = if frame == self.frame {
            &self.records
        } else if frame == self.previous_frame {
            &self.previous_records
        } else {
            return None;
        };
        records.get(index as usize).copied()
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
        let start = self.primitives.len();
        if range.is_empty() {
            return Some(start..start);
        }
        let moved = dx != 0.0 || dy != 0.0;
        if moved
            && !self.previous_primitives[range.clone()]
                .iter()
                .all(|primitive| primitive.translates_exactly(dx, dy))
        {
            return None;
        }
        // Drawn over something painted in between, or moved: its old and new
        // places change. In place and in order, nothing it covers does.
        let mut same_scope = range.start >= self.replayed_from;
        let in_place = !moved && same_scope;
        let (range_start, range_end) = (range.start, range.end);
        self.replayed_from = self.replayed_from.max(range.end);
        for index in range {
            if !in_place {
                // A translated draw is damage, but leaves the clip stack intact.
                same_scope &=
                    !matches!(self.previous_primitives[index], Primitive::PushClip { .. });
                self.moved =
                    union_moved(self.moved, damage_reach(&self.previous_primitives[index]));
            }
            let mut primitive =
                std::mem::replace(&mut self.previous_primitives[index], Primitive::PopClip);
            if moved {
                primitive.translate(dx, dy);
            }
            self.insert(primitive);
        }
        self.replayed += self.primitives.len() - start;
        let end = self.primitives.len();
        if same_scope {
            self.in_place_sources.push(damage::InPlaceSource {
                start,
                previous_start: range_start,
                previous_end: range_end,
            });
        }
        if in_place {
            match self.unchanged.last_mut() {
                Some(last) if last.end == start => last.end = end,
                _ => self.unchanged.push(start..end),
            }
        } else {
            for primitive in &self.primitives[start..end] {
                self.moved = union_moved(self.moved, damage_reach(primitive));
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

    pub(crate) fn accessibility_regions(&self) -> &FastMap<ElementId, Bounds> {
        self.accessibility_regions.by_id()
    }

    pub(crate) fn register_accessibility_region(&mut self, id: ElementId, bounds: Bounds) {
        self.accessibility_regions.register(id, bounds);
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
    pub fn register_hit_region(&mut self, id: ElementId, bounds: Bounds) -> bool {
        let z_index = self
            .layer(self.current_render_layer())
            .map(|layer| layer.z_index())
            .unwrap_or(ZIndex::ROOT);
        self.register_hit_region_at(id, bounds, z_index)
    }

    /// Register a pointer hit region with an explicit z-index override.
    ///
    /// Returns false when the region is fully clipped.
    pub fn register_hit_region_at(
        &mut self,
        id: ElementId,
        bounds: Bounds,
        z_index: impl Into<ZIndex>,
    ) -> bool {
        let z_index = z_index.into();
        self.register_accessibility_region(id, bounds);
        let visible_bounds = match self.visible_bounds_for(bounds) {
            Some(bounds) => bounds,
            None => return false,
        };

        let region = HitRegion {
            id,
            bounds,
            visible_bounds,
            z_index,
            order: self.next_hit_order,
        };
        self.next_hit_order += 1;

        if let Some(layer) = self.active_layer_mut() {
            layer.register_hit(region);
        }
        self.hit_index.get_mut().built = false;

        true
    }

    /// Hit test a point, returning the topmost registered element.
    ///
    /// A frame's first queries skip blocks of regions outside the point. A
    /// frame with many queries can still use the grid for dense hit testing.
    pub fn hit_test(&self, point: Point) -> Option<ElementId> {
        let work = self.hit_regions_scanned.get();
        if self.next_hit_order < HIT_INDEX_MIN_REGIONS
            || work < self.next_hit_order.saturating_mul(HIT_INDEX_FULL_SCANS)
        {
            // Count the bounds checked too, so repeated misses eventually use the grid.
            let mut scanned = self
                .layers
                .iter()
                .map(|layer| layer.hit_blocks.len())
                .sum::<usize>();
            let regions = self
                .layers
                .iter()
                .flat_map(|layer| layer.hit_candidates(point))
                .inspect(|regions| scanned += regions.len())
                .flatten();
            let hit = topmost(regions, point);
            self.hit_regions_scanned.set(work.saturating_add(scanned));
            return hit;
        }

        let mut index = self.hit_index.borrow_mut();
        if !index.built {
            index.build(&self.layers);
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

/// Unclipped replays may be far offscreen. Converting their right or bottom
/// edge to a width or height must not round a visible edge inward.
fn union_moved(a: Reach, b: Reach) -> Reach {
    let (Reach::Within(left), Reach::Within(right)) = (a, b) else {
        return union(a, b);
    };
    let mut bounds = left.union(&right);
    if !left.is_empty() && !right.is_empty() {
        if bounds.max_x() < left.max_x().max(right.max_x()) {
            bounds.size.width = bounds.width().next_up();
        }
        if bounds.max_y() < left.max_y().max(right.max_y()) {
            bounds.size.height = bounds.height().next_up();
        }
    }
    Reach::Within(bounds)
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
