//! Paths drawn with analytic coverage, without an intermediate texture.
//!
//! A path's edges are kept in device pixels. A fill covers what its closed
//! polygon winds around (nonzero rule); a stroke covers each segment's
//! rectangle, `stroke_width` wide with butt ends, and a miter join at each
//! vertex (see [`super::stroke`]), all wound the same way, so a stroke is a
//! polygon too and joints are not covered twice. Coverage is the
//! exact share of the pixel square inside: each edge adds the signed area of
//! the square to its left, which sums to the integral of the winding number
//! over the square, and that is clamped to one, as font rasterizers do.
//!
//! On the GPU a path is drawn as tiles of 16 by 16 device pixels. A tile lists
//! only the edges that cross it; the edges wholly to its right add the same to
//! every pixel of a row, so the tile carries their sum per row, its backdrop.
//! A pixel then tests a handful of edges however large or long the path is, and
//! runs of tiles inside the path with no edge become one instance. On the CPU
//! the same coverage calculation rasterizes small paths into the atlas.

use super::sprites::MAX_SPRITE_SIZE;
use super::stroke::stroke_edges;
use crate::core::color::Rgba;
use crate::renderer::RendererError;
use crate::renderer::primitives::PathVertex;
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Tile side in device pixels; also the rows of a backdrop.
const TILE: usize = 16;

/// Largest path, in device pixels on either side and in edges, drawn as one
/// instance rather than tiles.
const SMALL_PATH: f32 = 64.0;
const SMALL_PATH_EDGES: usize = 32;

/// Maps keyed by a hash already computed.
pub(super) type HashKeyed<V> = HashMap<u64, V, BuildHasherDefault<KeyHasher>>;

/// Passes a `u64` key through as its own hash.
#[derive(Default)]
pub(super) struct KeyHasher(u64);

impl Hasher for KeyHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 << 8) | u64::from(byte);
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

/// How far past an edge a pixel square can reach, in device pixels.
const MARGIN: f32 = 1.0;

/// A tile of a path, or a run of tiles, as the sprite shader reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct GpuPathTile {
    /// x, y, width, height in logical pixels.
    pub bounds: [f32; 4],
    pub color: [f32; 4],
    /// First edge and edge count in the frame's edge buffer.
    pub edges: [u32; 2],
    /// Device y of the tile's first row.
    pub top: f32,
    pub _padding: f32,
    /// Per row, the winding area the edges right of the tile add to each pixel.
    pub backdrop: [f32; TILE],
}

/// A path in device pixels: polygon edges, and the rectangle `[x0, y0, x1, y1]`
/// coverage can reach.
#[derive(Debug, Default)]
pub(super) struct PathGeometry {
    /// `[x0, y0, x1, y1]` per edge.
    pub edges: Vec<[f32; 4]>,
    pub bounds: [f32; 4],
}

impl PathGeometry {
    /// Replaces this geometry with `vertices` moved by `offset`, at
    /// `scale_factor` device pixels per logical pixel. Fails for paths that
    /// cannot cover anything.
    pub(super) fn set(
        &mut self,
        vertices: &[PathVertex],
        offset: [f32; 2],
        stroke_width: Option<f32>,
        scale_factor: [f32; 2],
    ) -> Result<(), RendererError> {
        self.edges.clear();
        // On a non-uniform target the stroke is outlined in logical pixels,
        // then projected like a fill, so its joins follow the same transform.
        let project_stroke = stroke_width.is_some() && scale_factor[0] != scale_factor[1];
        let [sx, sy] = if project_stroke {
            [1.; 2]
        } else {
            scale_factor
        };
        let device = |vertex: &PathVertex| {
            [
                (vertex.position[0] + offset[0]) * sx,
                (vertex.position[1] + offset[1]) * sy,
            ]
        };
        match stroke_width {
            None => {
                if vertices.len() < 3 {
                    return Err(RendererError::render_failed(
                        "filled path primitive requires at least three vertices",
                    ));
                }
                for (index, vertex) in vertices.iter().enumerate() {
                    let [x0, y0] = device(vertex);
                    let [x1, y1] = device(&vertices[(index + 1) % vertices.len()]);
                    if x0 != x1 || y0 != y1 {
                        self.edges.push([x0, y0, x1, y1]);
                    }
                }
            }
            Some(width) => {
                if width <= 0.0 || !width.is_finite() {
                    return Err(RendererError::render_failed(
                        "stroked path primitive requires a positive finite stroke width",
                    ));
                }
                if vertices.len() < 2 {
                    return Err(RendererError::render_failed(
                        "stroked path primitive requires at least two vertices",
                    ));
                }
                let half_width = width * 0.5 * sx;
                stroke_edges(vertices.iter().map(device), half_width, &mut self.edges);
                if project_stroke {
                    for [ax, ay, bx, by] in &mut self.edges {
                        *ax *= scale_factor[0];
                        *bx *= scale_factor[0];
                        *ay *= scale_factor[1];
                        *by *= scale_factor[1];
                    }
                }
                if self.edges.is_empty() {
                    return Err(RendererError::render_failed(
                        "stroked path primitive contains only degenerate segments",
                    ));
                }
            }
        }
        let margin = MARGIN;
        // With no edges, all fill vertices projected to the same point.
        let mut finite =
            !self.edges.is_empty() || device(&vertices[0]).into_iter().all(f32::is_finite);
        // Reduce validity with the bounds so the loop need not branch per edge.
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &[x0, y0, x1, y1] in &self.edges {
            finite &= x0.is_finite() & x1.is_finite() & y0.is_finite() & y1.is_finite();
            bounds = [
                bounds[0].min(x0.min(x1)),
                bounds[1].min(y0.min(y1)),
                bounds[2].max(x0.max(x1)),
                bounds[3].max(y0.max(y1)),
            ];
        }
        if !finite {
            return Err(RendererError::render_failed(
                "path primitive has a vertex that is not finite",
            ));
        }
        self.bounds = [
            bounds[0] - margin,
            bounds[1] - margin,
            bounds[2] + margin,
            bounds[3] + margin,
        ];
        Ok(())
    }

    /// Appends tiles covering this path within `visible`, device pixels, to
    /// `tiles`, and the edges each reads to `edges`. Returns the logical
    /// rectangle the tiles cover, or `None` when none is visible.
    pub(super) fn push_tiles(
        &self,
        color: Rgba,
        scale_factor: [f32; 2],
        visible: [f32; 4],
        scratch: &mut TileScratch,
        tiles: &mut Vec<GpuPathTile>,
        edges: &mut Vec<[f32; 4]>,
    ) -> Option<[f32; 4]> {
        let area = [
            self.bounds[0].max(visible[0]),
            self.bounds[1].max(visible[1]),
            self.bounds[2].min(visible[2]),
            self.bounds[3].min(visible[3]),
        ];
        if area[0] >= area[2] || area[1] >= area[3] {
            return None;
        }
        // A small path is one instance listing every edge: cheaper to build than
        // tiles, and its pixels test few edges anyway.
        if area[2] - area[0] <= SMALL_PATH
            && area[3] - area[1] <= SMALL_PATH
            && self.edges.len() <= SMALL_PATH_EDGES
        {
            let first = edges.len() as u32;
            edges.extend_from_slice(&self.edges);
            let [sx, sy] = scale_factor;
            let logical = [area[0] / sx, area[1] / sy, area[2] / sx, area[3] / sy];
            tiles.push(GpuPathTile {
                bounds: [
                    logical[0],
                    logical[1],
                    logical[2] - logical[0],
                    logical[3] - logical[1],
                ],
                color: color.to_array(),
                edges: [first, self.edges.len() as u32],
                top: area[1],
                _padding: 0.0,
                backdrop: [0.0; TILE],
            });
            return Some(logical);
        }
        scratch.idle_frames = 0;
        let size = TILE as f32;
        let column = |x: f32| (x / size).floor() as i64;
        // Tiles are cut to the visible area; columns are whole tiles.
        // An area narrower than the tolerance still has the column it starts in.
        let first = column(area[0]);
        let last = column(area[2] - 1e-3).max(first);
        let count = (last - first + 1) as usize;
        // One more than the columns, for edges wholly right of them.
        scratch
            .columns
            .resize(scratch.columns.len().max(count + 1), ColumnEdges::default());

        let band = Band {
            first,
            last,
            color: color.to_array(),
            scale_factor,
            area,
        };
        let first_tile = tiles.len();
        let first_band = (area[1] / size).floor();
        let band_count = ((area[3] / size).ceil() - first_band) as usize;
        let first_top = first_band * size;
        // Each edge is linked to the first visible band it reaches, last first.
        // Once that band visits the edge its slot is free for the column lists.
        scratch.bands.resize(scratch.bands.len().max(band_count), 0);
        let heads = &mut scratch.bands[..band_count];
        scratch.crossings.resize(
            scratch.crossings.len().max(self.edges.len()),
            Crossing::default(),
        );
        for (index, (&[_, ay, _, by], slot)) in
            self.edges.iter().zip(&mut scratch.crossings).enumerate()
        {
            let mut next = 0;
            if ay != by && ay.max(by) > first_top {
                // The unsigned cast maps edges starting above the clip to band zero.
                let row = ((ay.min(by) / size).floor() - first_band) as usize;
                if let Some(head) = heads.get_mut(row) {
                    next = std::mem::replace(head, index as u32 + 1);
                }
            }
            slot.next = next;
        }
        scratch.reaching.clear();
        for row in 0..band_count {
            let top = first_top + row as f32 * size;
            self.push_band(&band, row, top, scratch, tiles, edges);
        }
        tiles[first_tile..]
            .iter()
            .map(|tile| {
                let [x, y, width, height] = tile.bounds;
                [x, y, x + width, y + height]
            })
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    }

    /// The tiles of the band of rows from device y `top`, right to left.
    fn push_band(
        &self,
        band: &Band,
        row: usize,
        top: f32,
        scratch: &mut TileScratch,
        tiles: &mut Vec<GpuPathTile>,
        edges: &mut Vec<[f32; 4]>,
    ) {
        let TileScratch {
            bands,
            reaching,
            continuing,
            crossings,
            columns,
            active,
            ..
        } = scratch;
        let size = TILE as f32;
        let bottom = top + size;
        let (first, last) = (band.first, band.last);
        let count = (last - first + 1) as usize;

        // The extra column holds edges wholly right of the clip.
        let (columns, extra) = columns.split_at_mut(count);
        let outside = &mut extra[0].leaving;

        // Link each edge once, at its rightmost visible column. The tile
        // that lists it last also adds it to the backdrop for columns to the
        // left. Only edges that cross no visible column need a separate list.
        continuing.clear();
        let mut leftmost = i64::MAX;
        let mut end = 0;
        let crossings = &mut crossings[..self.edges.len()];
        let mut starting = std::mem::take(&mut bands[row]);
        let mut from_above = reaching.iter();
        loop {
            let index = if starting != 0 {
                starting - 1
            } else if let Some(&index) = from_above.next() {
                index
            } else {
                break;
            };
            let slot = &mut crossings[index as usize];
            if starting != 0 {
                starting = slot.next;
            }
            let id = index + 1;
            let edge = self.edges[index as usize];
            let [ax, ay, bx, by] = edge;
            if ay > bottom || by > bottom {
                continuing.push(index);
            }
            let (from, to) = if ay < by {
                (top, bottom)
            } else {
                (bottom, top)
            };
            let t0 = ((from - ay) / (by - ay)).max(0.0);
            let t1 = ((to - ay) / (by - ay)).min(1.0);
            let (xa, xb) = (ax + (bx - ax) * t0, ax + (bx - ax) * t1);
            let (xa, xb) = if xa < xb { (xa, xb) } else { (xb, xa) };
            // An edge adds to a pixel only if the pixel's left side is left of
            // it, so an edge on a column's left side crosses no pixel there.
            let left = (xa / size).floor() as i64;
            let stop = (xb / size).ceil() as i64;
            // A nonempty span wholly inside the clip enters at its last
            // column. Unsigned offsets exclude left-clipped coordinates.
            let leave = left.wrapping_sub(first) as u64;
            let through = stop.wrapping_sub(first) as u64;
            if leave < through && through <= count as u64 {
                let through = through as usize;
                end = end.max(through);
                leftmost = leftmost.min(left);
                *slot = Crossing {
                    leave: leave as u32,
                    next: std::mem::replace(&mut columns[through - 1].entering, id),
                };
                continue;
            }
            // A finite offscreen coordinate can already cast to i64::MIN.
            let right = stop.saturating_sub(1);
            if left > last {
                *slot = Crossing {
                    leave: count as u32,
                    next: std::mem::replace(outside, id),
                };
                continue;
            }
            leftmost = leftmost.min(left);
            if right < first && left < first {
                // Left of the area, it adds to none of its pixels, but what lies
                // right of it may be inside up to the area's left side.
                continue;
            }
            let leave = if left < first {
                u32::MAX
            } else {
                (left - first) as u32
            };
            // A vertical edge on a column boundary only leaves. Its event
            // still sets the right limit of the sweep, even at the clip.
            let enter = (right.max(left).min(last) - first) as usize;
            end = end.max(enter + 1);
            let head = if right < left {
                &mut columns[enter].leaving
            } else {
                &mut columns[enter].entering
            };
            *slot = Crossing {
                leave,
                next: std::mem::replace(head, id),
            };
        }
        std::mem::swap(reaching, continuing);

        let outside = std::mem::take(outside);
        // With every edge to the right, nothing in the band is inside.
        if leftmost == i64::MAX {
            return;
        }
        let mut backdrop = Backdrop::default();
        // Skip the empty columns to the right of this band's edges. Edges
        // beyond the clip can already cover the rightmost visible column.
        if outside != 0 {
            backdrop.add_list(outside, crossings, &self.edges, top);
            end = count;
        }

        let (y0, y1) = (top.max(band.area[1]), bottom.min(band.area[3]));
        let [sx, sy] = band.scale_factor;
        let (y, height) = (y0 / sy, (y1 - y0) / sy);
        let tile = |x0: f32, x1: f32, edges: [u32; 2], backdrop: [f32; TILE]| GpuPathTile {
            bounds: [x0 / sx, y, (x1 - x0) / sx, height],
            color: band.color,
            edges,
            top,
            _padding: 0.0,
            backdrop,
        };
        active.clear();
        // A run of tiles crossed by no edge, all with one backdrop: `x0..x1`.
        let mut solid: Option<(f32, f32, [f32; TILE])> = None;
        let leftmost = (leftmost.max(first) - first) as usize;
        let mut offset = end;
        while offset > leftmost {
            offset -= 1;
            let x = (first + offset as i64) as f32 * size;
            let (x0, x1) = (x.max(band.area[0]), (x + size).min(band.area[2]));
            let ColumnEdges {
                mut entering,
                leaving,
            } = std::mem::take(&mut columns[offset]);
            if !active.is_empty() || entering != 0 {
                if let Some((run_x0, run_x1, rows)) = solid.take() {
                    tiles.push(tile(run_x0, run_x1, [0, 0], rows));
                }
                // Save this column's backdrop before folding in the edges
                // that finish here. Keep only those crossing the next column.
                let rows = *backdrop.rows();
                let listed = edges.len();
                // In the last column the list order is unchanged, but no
                // edges or coverage need to carry over to another column.
                if offset == leftmost {
                    for &index in active.iter() {
                        edges.push(self.edges[index as usize]);
                    }
                    while entering != 0 {
                        let index = (entering - 1) as usize;
                        edges.push(self.edges[index]);
                        entering = crossings[index].next;
                    }
                    let crossing = (edges.len() - listed) as u32;
                    tiles.push(tile(x0, x1, [listed as u32, crossing], rows));
                    return;
                }
                let mut kept = 0;
                for at in 0..active.len() {
                    let index = active[at];
                    let crossing = &crossings[index as usize];
                    edges.push(self.edges[index as usize]);
                    if crossing.leave != offset as u32 {
                        active[kept] = index;
                        kept += 1;
                    } else {
                        backdrop.add(self.edges[index as usize], top);
                    }
                }
                active.truncate(kept);
                while entering != 0 {
                    let crossing = &crossings[entering as usize - 1];
                    edges.push(self.edges[entering as usize - 1]);
                    if crossing.leave != offset as u32 {
                        active.push(entering - 1);
                    } else {
                        backdrop.add(self.edges[entering as usize - 1], top);
                    }
                    entering = crossing.next;
                }
                let crossing = (edges.len() - listed) as u32;
                tiles.push(tile(x0, x1, [listed as u32, crossing], rows));
            } else {
                // No entering or leaving edges means the backdrop stays unchanged.
                while leaving == 0
                    && offset > leftmost
                    && columns[offset - 1] == ColumnEdges::default()
                {
                    offset -= 1;
                }
                let x0 = ((first + offset as i64) as f32 * size).max(band.area[0]);
                let rows = backdrop.rows();
                if let Some(run) = solid.as_mut().filter(|run| run.2 == *rows) {
                    run.0 = x0;
                } else {
                    if let Some((run_x0, run_x1, run_rows)) = solid.take() {
                        tiles.push(tile(run_x0, run_x1, [0, 0], run_rows));
                    }
                    // Inside throughout, or outside, which draws nothing.
                    if rows.iter().any(|value| *value != 0.0) {
                        solid = Some((x0, x1, *rows));
                    }
                }
            }
            // A vertical edge on the boundary covers only columns to its left.
            if offset > leftmost && leaving != 0 {
                backdrop.add_list(leaving, crossings, &self.edges, top);
            }
        }
        if let Some((run_x0, run_x1, rows)) = solid {
            tiles.push(tile(run_x0, run_x1, [0, 0], rows));
        }
    }

    /// One byte per pixel for a cell that fits in the sprite atlas.
    pub(super) fn rasterize(&self, origin: [f32; 2], width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width * height) as usize);
        let mut areas = [0.0f32; MAX_SPRITE_SIZE as usize];
        let areas = &mut areas[..width as usize];
        for row in 0..height {
            let y = origin[1] + row as f32 + 0.5;
            areas.fill(0.0);
            // Clip each edge once per row. Each pixel still sums its edges in
            // path order, with the same half-pixel rounding as the shader.
            for &[ax, ay, bx, by] in &self.edges {
                if ay == by {
                    continue;
                }
                let (sign, x0, y0, x1, y1) = if ay < by {
                    (1.0, ax, ay, bx, by)
                } else {
                    (-1.0, bx, by, ax, ay)
                };
                let (low, high) = (y0.max(y - 0.5), y1.min(y + 0.5));
                if low >= high {
                    continue;
                }
                let slope = (x1 - x0) / (y1 - y0);
                let a = x0 + (low - y0) * slope;
                let b = x0 + (high - y0) * slope;
                let span = sign * (high - low);
                for (column, area) in areas.iter_mut().enumerate() {
                    let left = (origin[0] + column as f32 + 0.5) - 0.5;
                    *area += span * mean_clamped(a - left, b - left);
                }
            }
            pixels.extend(
                areas
                    .iter()
                    .map(|area| (area.abs().min(1.0) * 255.0).round() as u8),
            );
        }
        pixels
    }
}

/// The mean of `clamp(u, 0, 1)` as `u` runs linearly from `u0` to `u1`.
fn mean_clamped(u0: f32, u1: f32) -> f32 {
    // An antiderivative of clamp(u, 0, 1).
    let integral = |u: f32| {
        if u <= 0.0 {
            0.0
        } else if u <= 1.0 {
            u * u * 0.5
        } else {
            u - 0.5
        }
    };
    if (u1 - u0).abs() < 1e-4 {
        ((u0 + u1) * 0.5).clamp(0.0, 1.0)
    } else {
        (integral(u1) - integral(u0)) / (u1 - u0)
    }
}

/// Differences of signed coverage in adjacent rows. Each endpoint changes
/// at most two rows. Sum in double precision so thin spans survive large
/// cancelling windings, including at a band boundary.
#[derive(Default)]
struct Backdrop {
    // Reserve both writes for an endpoint below the last visible row.
    steps: [f64; TILE + 2],
    rows: [f32; TILE],
    stale: bool,
}

impl Backdrop {
    /// Adds the edges that cross no visible column, from `id` on.
    fn add_list(&mut self, mut id: u32, crossings: &[Crossing], edges: &[[f32; 4]], top: f32) {
        while id != 0 {
            let crossing = &crossings[id as usize - 1];
            self.add(edges[id as usize - 1], top);
            id = crossing.next;
        }
    }

    /// An edge adds coverage beginning at its first point and subtracts it
    /// from its second. At each end, the fraction below the point applies in
    /// its row. The remainder takes effect from the following row.
    fn add(&mut self, [_, ay, _, by]: [f32; 4], top: f32) {
        let mut endpoint = |y: f32, sign: f64| {
            let y = (y - top).max(0.0);
            // At or below the band, both writes land beyond the visible rows.
            let row = (y as usize).min(TILE);
            let fraction = f64::from(y - y.floor());
            self.steps[row] += sign * (1.0 - fraction);
            self.steps[row + 1] += sign * fraction;
        };
        endpoint(ay, 1.0);
        endpoint(by, -1.0);
        self.stale = true;
    }

    fn rows(&mut self) -> &[f32; TILE] {
        if self.stale {
            let mut coverage = 0.0;
            for row in 0..TILE {
                coverage += self.steps[row];
                self.rows[row] = coverage as f32;
            }
            self.stale = false;
        }
        &self.rows
    }
}

/// What every tile of one path shares.
struct Band {
    // Inclusive range of visible tile columns.
    first: i64,
    last: i64,
    color: [f32; 4],
    scale_factor: [f32; 2],
    /// The device rectangle tiles are cut to.
    area: [f32; 4],
}

/// A short pause between changes to a clip should not rebuild the workspace.
const SCRATCH_IDLE_FRAMES: u8 = 60;

/// Storage `push_tiles` reuses. Lists are linked by one more than the index of
/// their next item, zero at the end. `bands` and `columns` hold list heads and
/// are all zero between uses: reading a list empties it.
#[derive(Default)]
pub(super) struct TileScratch {
    idle_frames: u8,
    /// Heads of lists of edges starting in each band.
    bands: Vec<u32>,
    /// The edges from above reaching the current band, and those of it reaching
    /// the next one, last first.
    reaching: Vec<u32>,
    continuing: Vec<u32>,
    /// One slot per source edge, reused from one band to the next.
    crossings: Vec<Crossing>,
    columns: Vec<ColumnEdges>,
    /// The crossings going on into the column being swept.
    active: Vec<u32>,
}

impl TileScratch {
    pub(super) fn begin_frame(&mut self) {
        if self.crossings.is_empty() {
            return;
        }
        if self.idle_frames == SCRATCH_IDLE_FRAMES {
            *self = Self::default();
        } else {
            self.idle_frames += 1;
        }
    }
}

/// The links for one edge crossing a band.
#[derive(Clone, Copy, Default)]
struct Crossing {
    /// The column of its left end, `u32::MAX` left of the area.
    leave: u32,
    /// Next in the starting band, then in one column list for each band.
    next: u32,
}

/// Edges first listed in a column, and those that only update the backdrop.
#[derive(Clone, Copy, Default, PartialEq)]
struct ColumnEdges {
    entering: u32,
    leaving: u32,
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
