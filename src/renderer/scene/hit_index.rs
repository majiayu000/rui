//! Scene layers, hit regions, and flat CSR uniform hit-testing grid.

use super::*;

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
pub struct LayerId(pub(super) usize);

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
    pub(super) order: usize,
}

impl HitRegion {
    pub(super) fn contains(&self, point: Point) -> bool {
        self.visible_bounds.contains(point)
    }
}

/// Size of a hit-index cell, in logical pixels. Wider than tall because rows, lines
/// and buttons are; powers of two keep the division that maps a point to its cell
/// exact.
pub(super) const HIT_CELL_WIDTH: f32 = 1024.0;
pub(super) const HIT_CELL_HEIGHT: f32 = 64.0;

/// Regions spanning more cells than this are scanned on every query instead.
pub(super) const HIT_MAX_CELLS_PER_REGION: usize = 256;

/// Bounds on the flat CSR grid dimensions; wider/taller scenes double the
/// power-of-two cell size so the grid stays compact in L2 cache.
pub(super) const HIT_MAX_GRID_COLS: usize = 32;
pub(super) const HIT_MAX_GRID_ROWS: usize = 2_048;

/// Queries in one frame after which `hit_test` builds the grid on any scene
/// with at least [`HIT_INDEX_MIN_REGIONS`] regions.
pub(super) const HIT_INDEX_MIN_QUERIES: usize = 32;

/// Scenes with fewer regions always scan: a grid lookup costs about as much as
/// scanning a few dozen regions.
pub(super) const HIT_INDEX_MIN_REGIONS: usize = 64;

/// Queries after which large scenes (>= 1,024 regions) build the grid early.
pub(super) const HIT_INDEX_EARLY_QUERIES: usize = 16;

/// Regions per level-1 bounding-box chunk (`32`) and chunks per level-2
/// superchunk (`32` chunks = `1,024` regions) for zero-build single-z hit tests.
pub(super) const HIT_CHUNK_SHIFT: usize = 5;
pub(super) const HIT_CHUNK_SIZE: usize = 1 << HIT_CHUNK_SHIFT;
pub(super) const HIT_SUPER_SHIFT: usize = 5;
pub(super) const HIT_SUPER_CHUNKS: usize = 1 << HIT_SUPER_SHIFT;
pub(super) const EMPTY_HIT_AABB: [f32; 4] = [
    f32::INFINITY,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
];

#[inline]
fn hit_aabb_contains(bounds: &[f32; 4], point: Point) -> bool {
    point.x >= bounds[0] && point.x <= bounds[2] && point.y >= bounds[1] && point.y <= bounds[3]
}

/// `(layer index, slot in layer)` of a hit region.
type RegionSlot = (usize, usize);

/// Flat CSR uniform grid over hit regions, built on demand without per-cell
/// heap allocations or hash probes.
#[derive(Debug, Default)]
pub(super) struct HitIndex {
    pub(super) built: bool,
    pub(super) grid_ready: bool,
    pub(super) single_z: bool,
    cell_w: f32,
    cell_h: f32,
    min_cx: i32,
    min_cy: i32,
    cols: usize,
    rows: usize,
    /// CSR row pointers of length `cols * rows + 1` into `entries`.
    offsets: Vec<u32>,
    /// Scratch write cursors reused across builds.
    cursors: Vec<u32>,
    /// Scratch packed cell ranges `(ux1, uy1, ux2, uy2)` reused across builds.
    packed_ranges: Vec<u64>,
    /// Flat packed region slots for all cells.
    entries: Vec<(u32, u32)>,
    /// Regions too large (or not finite) for the grid.
    pub(super) oversized: Vec<(u32, u32)>,
}

impl HitIndex {
    pub(super) fn clear(&mut self) {
        self.built = false;
        self.grid_ready = false;
        self.cols = 0;
        self.rows = 0;
        self.entries.clear();
        self.oversized.clear();
    }

    #[inline]
    fn axis_cell_inv(value: f32, inv_size: f32) -> Option<i32> {
        let cell = (value * inv_size).floor();
        (cell >= (i32::MIN / 2) as f32 && cell <= (i32::MAX / 2) as f32).then_some(cell as i32)
    }

    #[inline]
    fn cell_range(
        &self,
        bounds: Bounds,
        inv_w: f32,
        inv_h: f32,
    ) -> Option<(usize, usize, usize, usize)> {
        if self.cols == 0 || self.rows == 0 {
            return None;
        }
        let x1 = bounds.origin.x;
        let y1 = bounds.origin.y;
        let x2 = x1 + bounds.size.width;
        let y2 = y1 + bounds.size.height;
        let cx1 = Self::axis_cell_inv(x1, inv_w)?;
        let cy1 = Self::axis_cell_inv(y1, inv_h)?;
        let cx2 = Self::axis_cell_inv(x2, inv_w)?;
        let cy2 = Self::axis_cell_inv(y2, inv_h)?;
        if cx2 < cx1
            || cy2 < cy1
            || cx1 < self.min_cx
            || cx2 >= self.min_cx + self.cols as i32
            || cy1 < self.min_cy
            || cy2 >= self.min_cy + self.rows as i32
        {
            return None;
        }
        let span_x = (cx2 - cx1 + 1) as usize;
        let span_y = (cy2 - cy1 + 1) as usize;
        if span_x.saturating_mul(span_y) > HIT_MAX_CELLS_PER_REGION {
            return None;
        }
        Some((
            (cx1 - self.min_cx) as usize,
            (cy1 - self.min_cy) as usize,
            (cx2 - self.min_cx) as usize,
            (cy2 - self.min_cy) as usize,
        ))
    }

    #[inline]
    fn point_cell(&self, point: Point) -> Option<usize> {
        if self.cols == 0 || self.rows == 0 {
            return None;
        }
        let cx = Self::axis_cell_inv(point.x, 1.0 / self.cell_w)?;
        let cy = Self::axis_cell_inv(point.y, 1.0 / self.cell_h)?;
        if cx < self.min_cx
            || cx >= self.min_cx + self.cols as i32
            || cy < self.min_cy
            || cy >= self.min_cy + self.rows as i32
        {
            return None;
        }
        Some((cy - self.min_cy) as usize * self.cols + (cx - self.min_cx) as usize)
    }

    pub(super) fn build(&mut self, layers: &[Layer]) {
        self.entries.clear();
        self.oversized.clear();
        self.packed_ranges.clear();
        self.single_z = layers.len() == 1 && !layers[0].has_custom_z;

        const MAX_COORD: f32 = 1.0e12;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut total_regions = 0usize;

        for layer in layers {
            total_regions += layer.hit_regions.len();
            for region in &layer.hit_regions {
                let b = region.visible_bounds;
                let (x1, y1) = (b.origin.x, b.origin.y);
                let (x2, y2) = (x1 + b.size.width, y1 + b.size.height);
                if x1 <= x2
                    && y1 <= y2
                    && x1.abs() <= MAX_COORD
                    && y1.abs() <= MAX_COORD
                    && x2.abs() <= MAX_COORD
                    && y2.abs() <= MAX_COORD
                    && (b.size.width * (1.0 / HIT_CELL_WIDTH) + 1.0)
                        * (b.size.height * (1.0 / HIT_CELL_HEIGHT) + 1.0)
                        <= (HIT_MAX_CELLS_PER_REGION * 4) as f32
                {
                    min_x = min_x.min(x1);
                    min_y = min_y.min(y1);
                    max_x = max_x.max(x2);
                    max_y = max_y.max(y2);
                }
            }
        }

        if min_x <= max_x && min_y <= max_y {
            let mut cell_w = HIT_CELL_WIDTH;
            while ((max_x / cell_w).floor() - (min_x / cell_w).floor() + 1.0)
                > HIT_MAX_GRID_COLS as f32
                && cell_w < MAX_COORD
            {
                cell_w *= 2.0;
            }
            let mut cell_h = HIT_CELL_HEIGHT;
            while ((max_y / cell_h).floor() - (min_y / cell_h).floor() + 1.0)
                > HIT_MAX_GRID_ROWS as f32
                && cell_h < MAX_COORD
            {
                cell_h *= 2.0;
            }
            let min_cx = (min_x / cell_w).floor() as i32;
            let max_cx = (max_x / cell_w).floor() as i32;
            let min_cy = (min_y / cell_h).floor() as i32;
            let max_cy = (max_y / cell_h).floor() as i32;
            self.cell_w = cell_w;
            self.cell_h = cell_h;
            self.min_cx = min_cx;
            self.min_cy = min_cy;
            self.cols = (max_cx - min_cx + 1).max(1) as usize;
            self.rows = (max_cy - min_cy + 1).max(1) as usize;
        } else {
            self.cols = 0;
            self.rows = 0;
        }

        let num_cells = self.cols * self.rows;
        self.offsets.clear();
        self.offsets.resize(num_cells + 1, 0);
        self.packed_ranges.reserve(total_regions);
        let inv_w = if self.cols > 0 { 1.0 / self.cell_w } else { 0.0 };
        let inv_h = if self.rows > 0 { 1.0 / self.cell_h } else { 0.0 };

        // Pass 1: count entries per cell, cache packed cell ranges, and collect oversized.
        for (layer_index, layer) in layers.iter().enumerate().rev() {
            let l_idx = layer_index as u32;
            for (slot, region) in layer.hit_regions.iter().enumerate().rev() {
                if let Some((ux1, uy1, ux2, uy2)) =
                    self.cell_range(region.visible_bounds, inv_w, inv_h)
                {
                    let packed = (ux1 as u64)
                        | ((uy1 as u64) << 16)
                        | ((ux2 as u64) << 32)
                        | ((uy2 as u64) << 48);
                    self.packed_ranges.push(packed);
                    for uy in uy1..=uy2 {
                        let row_base = uy * self.cols;
                        for ux in ux1..=ux2 {
                            self.offsets[row_base + ux + 1] += 1;
                        }
                    }
                } else {
                    self.packed_ranges.push(u64::MAX);
                    self.oversized.push((l_idx, slot as u32));
                }
            }
        }

        // Prefix sum over cell counts.
        let mut total = 0u32;
        for count in &mut self.offsets[1..] {
            total += *count;
            *count = total;
        }

        if total > 0 {
            self.cursors.clear();
            self.cursors.extend_from_slice(&self.offsets[..num_cells]);
            self.entries.resize(total as usize, (0, 0));

            // Pass 2: scatter region slots using cached packed integer ranges.
            let mut range_idx = 0usize;
            for (layer_index, layer) in layers.iter().enumerate().rev() {
                let l_idx = layer_index as u32;
                for slot in (0..layer.hit_regions.len()).rev() {
                    let range = self.packed_ranges[range_idx];
                    range_idx += 1;
                    if range != u64::MAX {
                        let ux1 = (range & 0xffff) as usize;
                        let uy1 = ((range >> 16) & 0xffff) as usize;
                        let ux2 = ((range >> 32) & 0xffff) as usize;
                        let uy2 = ((range >> 48) & 0xffff) as usize;
                        let packed = (l_idx, slot as u32);
                        for uy in uy1..=uy2 {
                            let row_base = uy * self.cols;
                            for ux in ux1..=ux2 {
                                let cell = row_base + ux;
                                let pos = self.cursors[cell] as usize;
                                self.entries[pos] = packed;
                                self.cursors[cell] = (pos + 1) as u32;
                            }
                        }
                    }
                }
            }
        }

        self.built = true;
        self.grid_ready = true;
    }

    #[inline]
    pub(super) fn cell_entries(&self, point: Point) -> &[(u32, u32)] {
        let Some(cell) = self.point_cell(point) else {
            return &[];
        };
        let start = self.offsets[cell] as usize;
        let end = self.offsets[cell + 1] as usize;
        &self.entries[start..end]
    }

    /// Regions that may contain `point`; a superset of the true hits.
    pub(super) fn candidates(&self, point: Point) -> impl Iterator<Item = RegionSlot> + '_ {
        self.cell_entries(point)
            .iter()
            .chain(self.oversized.iter())
            .map(|&(layer, slot)| (layer as usize, slot as usize))
    }
}

/// The region containing `point` with the highest `(z_index, order)`.
pub(super) fn topmost<'a>(regions: impl Iterator<Item = &'a HitRegion>, point: Point) -> Option<ElementId> {
    regions
        .filter(|region| region.contains(point))
        .max_by_key(|region| (region.z_index, region.order))
        .map(|region| region.id)
}

/// A render layer groups primitives and hit regions at a z-index.
#[derive(Debug, Clone)]
pub struct Layer {
    id: LayerId,
    pub(super) order: usize,
    pub(super) z_index: ZIndex,
    pub(super) clip_bounds: Option<Bounds>,
    pub(super) primitive_indices: Vec<usize>,
    pub(super) hit_regions: Vec<HitRegion>,
    chunk_bounds: Vec<[f32; 4]>,
    super_bounds: Vec<[f32; 4]>,
    current_chunk: [f32; 4],
    pub(super) has_custom_z: bool,
}

impl Layer {
    pub(super) fn new(id: LayerId, order: usize, z_index: ZIndex, clip_bounds: Option<Bounds>) -> Self {
        Self {
            id,
            order,
            z_index,
            clip_bounds,
            primitive_indices: Vec::new(),
            hit_regions: Vec::new(),
            chunk_bounds: Vec::new(),
            super_bounds: Vec::new(),
            current_chunk: EMPTY_HIT_AABB,
            has_custom_z: false,
        }
    }

    pub(super) fn reset_root(&mut self) {
        self.id = LayerId(0);
        self.order = 0;
        self.z_index = ZIndex::ROOT;
        self.clip_bounds = None;
        self.primitive_indices.clear();
        self.hit_regions.clear();
        self.chunk_bounds.clear();
        self.super_bounds.clear();
        self.current_chunk = EMPTY_HIT_AABB;
        self.has_custom_z = false;
    }

    #[inline]
    pub(super) fn push_hit_region(&mut self, region: HitRegion) {
        let idx = self.hit_regions.len();
        let b = region.visible_bounds;
        let x1 = b.origin.x;
        let y1 = b.origin.y;
        let x2 = x1 + b.size.width;
        let y2 = y1 + b.size.height;
        if x1 <= x2 && y1 <= y2 {
            self.current_chunk[0] = self.current_chunk[0].min(x1);
            self.current_chunk[1] = self.current_chunk[1].min(y1);
            self.current_chunk[2] = self.current_chunk[2].max(x2);
            self.current_chunk[3] = self.current_chunk[3].max(y2);
        }
        if (idx & (HIT_CHUNK_SIZE - 1)) == HIT_CHUNK_SIZE - 1 {
            self.chunk_bounds.push(self.current_chunk);
            self.current_chunk = EMPTY_HIT_AABB;
            if (idx & ((HIT_CHUNK_SIZE * HIT_SUPER_CHUNKS) - 1))
                == (HIT_CHUNK_SIZE * HIT_SUPER_CHUNKS) - 1
            {
                let end_chunk = self.chunk_bounds.len();
                let start_chunk = end_chunk - HIT_SUPER_CHUNKS;
                let mut sb = EMPTY_HIT_AABB;
                for cb in &self.chunk_bounds[start_chunk..end_chunk] {
                    if cb[0] <= cb[2] {
                        sb[0] = sb[0].min(cb[0]);
                        sb[1] = sb[1].min(cb[1]);
                        sb[2] = sb[2].max(cb[2]);
                        sb[3] = sb[3].max(cb[3]);
                    }
                }
                self.super_bounds.push(sb);
            }
        }
        self.hit_regions.push(region);
    }

    #[inline]
    pub(super) fn hit_test_single_z(&self, point: Point) -> Option<ElementId> {
        let len = self.hit_regions.len();
        if len <= HIT_CHUNK_SIZE {
            return self
                .hit_regions
                .iter()
                .rev()
                .find(|region| region.contains(point))
                .map(|region| region.id);
        }
        let full_len = self.chunk_bounds.len() << HIT_CHUNK_SHIFT;
        if full_len < len
            && hit_aabb_contains(&self.current_chunk, point)
            && let Some(region) = self.hit_regions[full_len..len]
                .iter()
                .rev()
                .find(|region| region.contains(point))
        {
            return Some(region.id);
        }
        let num_chunks = self.chunk_bounds.len();
        let complete_chunks = self.super_bounds.len() << HIT_SUPER_SHIFT;
        for c_idx in (complete_chunks..num_chunks).rev() {
            if !hit_aabb_contains(&self.chunk_bounds[c_idx], point) {
                continue;
            }
            let r_start = c_idx << HIT_CHUNK_SHIFT;
            let r_end = r_start + HIT_CHUNK_SIZE;
            if let Some(region) = self.hit_regions[r_start..r_end]
                .iter()
                .rev()
                .find(|region| region.contains(point))
            {
                return Some(region.id);
            }
        }
        for (s_idx, sb) in self.super_bounds.iter().enumerate().rev() {
            if !hit_aabb_contains(sb, point) {
                continue;
            }
            let c_start = s_idx << HIT_SUPER_SHIFT;
            let c_end = c_start + HIT_SUPER_CHUNKS;
            for c_idx in (c_start..c_end).rev() {
                if !hit_aabb_contains(&self.chunk_bounds[c_idx], point) {
                    continue;
                }
                let r_start = c_idx << HIT_CHUNK_SHIFT;
                let r_end = r_start + HIT_CHUNK_SIZE;
                if let Some(region) = self.hit_regions[r_start..r_end]
                    .iter()
                    .rev()
                    .find(|region| region.contains(point))
                {
                    return Some(region.id);
                }
            }
        }
        None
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

