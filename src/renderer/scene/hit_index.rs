//! Spatial pruning for exact scene hit testing.

use super::{HitRegion, Layer};
use crate::core::{Bounds, ElementId, Point};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

pub(super) const HIT_BLOCK_SIZE: usize = 32;

/// Conservative edges of consecutive hit regions. Store the ends directly
/// so that rebuilding a width cannot round an inclusive hit boundary inward.
#[derive(Debug, Clone, Copy)]
pub(super) struct HitBlock([f32; 4]);

impl HitBlock {
    pub(super) fn from_bounds(bounds: Bounds) -> Self {
        Self([
            bounds.x(),
            bounds.y(),
            bounds.x() + bounds.width(),
            bounds.y() + bounds.height(),
        ])
    }

    pub(super) fn extend(&mut self, other: Self) {
        self.0[0] = self.0[0].min(other.0[0]);
        self.0[1] = self.0[1].min(other.0[1]);
        self.0[2] = self.0[2].max(other.0[2]);
        self.0[3] = self.0[3].max(other.0[3]);
    }

    pub(super) fn contains(self, point: Point) -> bool {
        let [x0, y0, x1, y1] = self.0;
        point.x >= x0 && point.x <= x1 && point.y >= y0 && point.y <= y1
    }
}

/// Size of a hit-index cell, in logical pixels. Wider than tall because rows, lines
/// and buttons are; powers of two keep the division that maps a point to its cell
/// exact.
const HIT_CELL_WIDTH: f32 = 256.0;
const HIT_CELL_HEIGHT: f32 = 64.0;

/// Regions spanning more cells than this are scanned on every query instead.
const HIT_MAX_CELLS_PER_REGION: i64 = 256;

/// Multiplicative hash for cell coordinates. SipHash made registering a long list
/// several times slower than painting it.
#[derive(Debug, Default)]
struct CellHasher(u64);

impl Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u32(u32::from(*byte));
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(value)).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    fn write_i32(&mut self, value: i32) {
        self.write_u32(value as u32);
    }
}

/// Scanning this many whole-scene equivalents pays for building the grid.
pub(super) const HIT_INDEX_FULL_SCANS: usize = 32;

/// Scenes with fewer regions always scan: a grid lookup costs about as much as
/// scanning a few dozen regions.
pub(super) const HIT_INDEX_MIN_REGIONS: usize = 64;

/// `(layer index, slot in layer)` of a hit region.
type RegionSlot = (usize, usize);

/// Sparse uniform grid over hit regions, built on demand from the layers.
#[derive(Debug, Default)]
pub(super) struct HitIndex {
    pub(super) built: bool,
    /// The regions overlapping each cell.
    cells: HashMap<(i32, i32), Vec<RegionSlot>, BuildHasherDefault<CellHasher>>,
    /// Regions too large (or not finite) for the grid.
    oversized: Vec<RegionSlot>,
}

impl HitIndex {
    pub(super) fn clear(&mut self) {
        self.built = false;
        // Keep the last build's cells and their buffers; drop cells it left empty.
        self.cells.retain(|_, regions| {
            let used = !regions.is_empty();
            regions.clear();
            used
        });
        self.oversized.clear();
    }

    /// The cell holding `(x, y)`, or `None` outside the grid's `i32` range.
    fn cell_of(x: f32, y: f32) -> Option<(i32, i32)> {
        let cell = |value: f32, size: f32| {
            let cell = (value / size).floor();
            (cell >= i32::MIN as f32 && cell < i32::MAX as f32).then_some(cell as i32)
        };
        Some((cell(x, HIT_CELL_WIDTH)?, cell(y, HIT_CELL_HEIGHT)?))
    }

    pub(super) fn build(&mut self, layers: &[Layer]) {
        // Empty the cells in place: their buffers are what makes a rebuild cheap.
        self.cells.values_mut().for_each(Vec::clear);
        self.oversized.clear();
        for (layer_index, layer) in layers.iter().enumerate() {
            for (slot, region) in layer.hit_regions.iter().enumerate() {
                self.insert((layer_index, slot), region.visible_bounds);
            }
        }
        self.built = true;
    }

    fn insert(&mut self, location: RegionSlot, bounds: Bounds) {
        // Same edges `Bounds::contains` tests against, so every contained point maps
        // to a cell this region is filed under.
        let x1 = bounds.origin.x;
        let y1 = bounds.origin.y;
        let x2 = x1 + bounds.size.width;
        let y2 = y1 + bounds.size.height;
        // A reversed horizontal span would leave a tall grid of empty rows.
        if x2 < x1 {
            return;
        }
        let (Some((cx1, cy1)), Some((cx2, cy2))) = (Self::cell_of(x1, y1), Self::cell_of(x2, y2))
        else {
            self.oversized.push(location);
            return;
        };
        // Each span fits in i64, but their product may not. Bound the
        // positive column count before multiplying by the number of rows.
        let span = |from: i32, to: i32| i64::from(to) - i64::from(from) + 1;
        let columns = span(cx1, cx2);
        if columns > HIT_MAX_CELLS_PER_REGION || columns * span(cy1, cy2) > HIT_MAX_CELLS_PER_REGION
        {
            self.oversized.push(location);
            return;
        }
        for dy in 0..span(cy1, cy2) {
            for dx in 0..columns {
                let cell = (cx1 + dx as i32, cy1 + dy as i32);
                self.cells.entry(cell).or_default().push(location);
            }
        }
    }

    /// Regions that may contain `point`; a superset of the true hits.
    pub(super) fn candidates(&self, point: Point) -> impl Iterator<Item = RegionSlot> + '_ {
        Self::cell_of(point.x, point.y)
            .and_then(|cell| self.cells.get(&cell))
            .into_iter()
            .flatten()
            .chain(self.oversized.iter())
            .copied()
    }
}

/// The region containing `point` with the highest `(z_index, order)`.
pub(super) fn topmost<'a>(
    regions: impl Iterator<Item = &'a HitRegion>,
    point: Point,
) -> Option<ElementId> {
    regions
        .filter(|region| region.contains(point))
        .max_by_key(|region| (region.z_index, region.order))
        .map(|region| region.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::Scene;

    #[test]
    fn grid_limit_counts_inclusive_edges_and_skips_inverted_boxes() {
        let mut index = HitIndex::default();
        let row = |width| Bounds::from_xywh(0.0, 0.0, width, 0.0);
        let limit = HIT_MAX_CELLS_PER_REGION as f32;
        index.insert((0, 0), row((limit - 1.0) * HIT_CELL_WIDTH));
        index.insert((0, 1), row(limit * HIT_CELL_WIDTH));
        index.insert((0, 2), Bounds::from_xywh(1.0, 0.0, -1.0, 10.0));
        assert_eq!(index.cells.len(), HIT_MAX_CELLS_PER_REGION as usize);
        assert_eq!(index.oversized, [(0, 1)]);
        assert_eq!(index.candidates(Point::ZERO).count(), 2);
    }

    #[test]
    fn huge_in_grid_region_keeps_inclusive_edges_and_overlay_order() {
        // Both corners fit the grid, but the cell count exceeds i64::MAX.
        let x = 1_600_000_000.0 * HIT_CELL_WIDTH;
        let y = 1_600_000_000.0 * HIT_CELL_HEIGHT;
        let background = ElementId::from(1);
        let overlay = ElementId::from(2);
        let mut scene = Scene::new();
        scene.register_hit_region(background, Bounds::from_xywh(-x, -y, 2.0 * x, 2.0 * y));
        scene.register_hit_region(overlay, Bounds::from_xywh(0.0, 0.0, 10.0, 10.0));

        let mut index = HitIndex::default();
        index.build(scene.layers());
        assert_eq!(index.oversized, [(0, 0)]);
        assert_eq!(index.cells.len(), 1);
        for point in [
            Point::ZERO,
            Point::new(-x, -y),
            Point::new(x, y),
            Point::new(1.1 * x, y),
        ] {
            let candidates = index
                .candidates(point)
                .map(|(layer, slot)| &scene.layers()[layer].hit_regions()[slot]);
            assert_eq!(topmost(candidates, point), scene.hit_test(point));
        }
    }
}
