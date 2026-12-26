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
//! runs of tiles inside the path with no edge become one instance. [`coverage`]
//! is the same function on the CPU; it rasterizes paths into the atlas and is
//! what the GPU output is checked against.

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
        scale_factor: f32,
    ) -> Result<(), RendererError> {
        self.edges.clear();
        let device = |vertex: &PathVertex| {
            [
                (vertex.position[0] + offset[0]) * scale_factor,
                (vertex.position[1] + offset[1]) * scale_factor,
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
                let half_width = width * 0.5 * scale_factor;
                stroke_edges(vertices.iter().map(device), half_width, &mut self.edges);
                if self.edges.is_empty() {
                    return Err(RendererError::render_failed(
                        "stroked path primitive contains only degenerate segments",
                    ));
                }
            }
        }
        let margin = MARGIN;
        let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &[x0, y0, x1, y1] in &self.edges {
            if !(x0.is_finite() & x1.is_finite() & y0.is_finite() & y1.is_finite()) {
                return Err(RendererError::render_failed(
                    "path primitive has a vertex that is not finite",
                ));
            }
            bounds = [
                bounds[0].min(x0.min(x1)),
                bounds[1].min(y0.min(y1)),
                bounds[2].max(x0.max(x1)),
                bounds[3].max(y0.max(y1)),
            ];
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
        scale_factor: f32,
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
            let logical = area.map(|value| value / scale_factor);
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
        let band = Band {
            color: color.to_array(),
            scale_factor,
            area,
        };
        let first = tiles.len();
        let size = TILE as f32;
        let first_band = (area[1] / size).floor();
        let band_count = ((area[3] / size).ceil() - first_band) as usize;
        let first_top = first_band * size;
        // Each edge is linked to the first visible band it reaches. A band's
        // list holds its edges last first.
        scratch.bands.resize(scratch.bands.len().max(band_count), 0);
        scratch.next.clear();
        for (index, &[_, ay, _, by]) in self.edges.iter().enumerate() {
            let mut next = 0;
            if ay != by && ay.max(by) > first_top {
                let row = ((ay.min(by) / size).floor() - first_band).max(0.0) as usize;
                if let Some(head) = scratch.bands[..band_count].get_mut(row) {
                    next = std::mem::replace(head, index as u32 + 1);
                }
            }
            scratch.next.push(next);
        }
        scratch.reaching.clear();
        for row in 0..band_count {
            let top = first_top + row as f32 * size;
            self.push_band(&band, row, top, scratch, tiles, edges);
        }
        tiles[first..]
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
            next,
            reaching,
            continuing,
            crossings,
            columns,
            active,
        } = scratch;
        let size = TILE as f32;
        let bottom = top + size;
        let column = |x: f32| (x / size).floor() as i64;
        // Tiles are cut to the visible area; columns are whole tiles.
        // An area narrower than the tolerance still has the column it starts in.
        let first = column(band.area[0]);
        let last = column(band.area[2] - 1e-3).max(first);
        let count = (last - first + 1) as usize;
        // One more than the columns, for edges wholly right of them.
        columns.resize(columns.len().max(count + 1), ColumnEdges::default());

        // Each edge crossing the band's rows enters the sweep at the column of
        // its right end and is wholly right of every column left of its left
        // end. Edges are visited last first and put at the front of the lists
        // of those two columns, which so keep the path's order.
        crossings.clear();
        continuing.clear();
        let mut leftmost = i64::MAX;
        let mut starting = std::mem::take(&mut bands[row]);
        let mut from_above = reaching.iter();
        loop {
            let index = if starting != 0 {
                let index = starting - 1;
                starting = next[index as usize];
                index
            } else if let Some(&index) = from_above.next() {
                index
            } else {
                break;
            };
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
            let (t0, t1) = ((from - ay) / (by - ay), (to - ay) / (by - ay));
            let t0 = if t0 > 0.0 { t0 } else { 0.0 };
            let t1 = if t1 < 1.0 { t1 } else { 1.0 };
            let (xa, xb) = (ax + (bx - ax) * t0, ax + (bx - ax) * t1);
            let (xa, xb) = if xa < xb { (xa, xb) } else { (xb, xa) };
            // An edge adds to a pixel only if the pixel's left side is left of
            // it, so an edge on a column's left side crosses no pixel there.
            let left = column(xa);
            // A finite offscreen coordinate can already cast to i64::MIN.
            let right = ((xb / size).ceil() as i64).saturating_sub(1);
            if left > last {
                let id = crossings.len() as u32 + 1;
                crossings.push(Crossing {
                    edge,
                    leave: count as u32,
                    next_entering: 0,
                    next_leaving: std::mem::replace(&mut columns[count].leaving, id),
                });
                continue;
            }
            leftmost = leftmost.min(left);
            if right < first && left < first {
                // Left of the area, it adds to none of its pixels, but what lies
                // right of it may be inside up to the area's left side.
                continue;
            }
            let id = crossings.len() as u32 + 1;
            let mut crossing = Crossing {
                edge,
                leave: u32::MAX,
                next_entering: 0,
                next_leaving: 0,
            };
            // An edge crossing no column only leaves, into the backdrop.
            if right >= left {
                let entering = &mut columns[(right.min(last) - first) as usize].entering;
                crossing.next_entering = std::mem::replace(entering, id);
            }
            if left >= first {
                crossing.leave = (left - first) as u32;
                let leaving = &mut columns[crossing.leave as usize].leaving;
                crossing.next_leaving = std::mem::replace(leaving, id);
            }
            crossings.push(crossing);
        }
        std::mem::swap(reaching, continuing);

        let outside = std::mem::take(&mut columns[count].leaving);
        // With every edge to the right, nothing in the band is inside.
        if leftmost == i64::MAX {
            return;
        }
        let mut backdrop = Backdrop::default();
        // Skip the empty columns to the right of this band's edges. Edges
        // beyond the clip can already cover the rightmost visible column.
        let end = if outside != 0 {
            backdrop.add_list(outside, crossings, top);
            count
        } else {
            columns[..count]
                .iter()
                .rposition(|c| c.entering != 0 || c.leaving != 0)
                .map_or(0, |i| i + 1)
        };

        let (y0, y1) = (top.max(band.area[1]), bottom.min(band.area[3]));
        let scale = band.scale_factor;
        let (y, height) = (y0 / scale, (y1 - y0) / scale);
        let tile = |x0: f32, x1: f32, edges: [u32; 2], backdrop: [f32; TILE]| GpuPathTile {
            bounds: [x0 / scale, y, (x1 - x0) / scale, height],
            color: band.color,
            edges,
            top,
            _padding: 0.0,
            backdrop,
        };
        active.clear();
        // A run of tiles crossed by no edge, all with one backdrop: `x0..x1`.
        let mut solid: Option<(f32, f32, [f32; TILE])> = None;
        // The column to the right had no crossings and the same backdrop.
        let mut uncrossed = false;
        let leftmost = (leftmost.max(first) - first) as usize;
        for offset in (leftmost..end).rev() {
            let x = (first + offset as i64) as f32 * size;
            let (x0, x1) = (x.max(band.area[0]), (x + size).min(band.area[2]));
            let ColumnEdges {
                mut entering,
                leaving,
            } = std::mem::take(&mut columns[offset]);
            if !active.is_empty() || entering != 0 {
                uncrossed = false;
                if let Some((run_x0, run_x1, rows)) = solid.take() {
                    tiles.push(tile(run_x0, run_x1, [0, 0], rows));
                }
                // List the edges crossing the column, and keep those that
                // cross the next one too.
                let listed = edges.len();
                let mut kept = 0;
                for at in 0..active.len() {
                    let index = active[at];
                    let crossing = &crossings[index as usize];
                    edges.push(crossing.edge);
                    active[kept] = index;
                    kept += usize::from(crossing.leave != offset as u32);
                }
                active.truncate(kept);
                while entering != 0 {
                    let crossing = &crossings[entering as usize - 1];
                    edges.push(crossing.edge);
                    if crossing.leave != offset as u32 {
                        active.push(entering - 1);
                    }
                    entering = crossing.next_entering;
                }
                let crossing = (edges.len() - listed) as u32;
                tiles.push(tile(x0, x1, [listed as u32, crossing], *backdrop.rows()));
            } else if uncrossed {
                // Crossed by nothing, with the backdrop of the column to its
                // right: the same as that column.
                if let Some(run) = solid.as_mut() {
                    run.0 = x0;
                }
            } else {
                uncrossed = true;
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
            // Edges starting in this column are wholly right of the next one.
            if offset > leftmost && leaving != 0 {
                backdrop.add_list(leaving, crossings, top);
                uncrossed = false;
            }
        }
        if let Some((run_x0, run_x1, rows)) = solid {
            tiles.push(tile(run_x0, run_x1, [0, 0], rows));
        }
    }

    /// Coverage of the pixel grid starting at device pixel `origin`, `width` by
    /// `height`, one byte per pixel.
    pub(super) fn rasterize(&self, origin: [f32; 2], width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for row in 0..height {
            for column in 0..width {
                let point = [
                    origin[0] + column as f32 + 0.5,
                    origin[1] + row as f32 + 0.5,
                ];
                let value = coverage(&self.edges, point);
                pixels.push((value * 255.0).round() as u8);
            }
        }
        pixels
    }
}

/// Coverage of the pixel square centered on `point`, as the sprite shader
/// computes it.
pub(super) fn coverage(edges: &[[f32; 4]], point: [f32; 2]) -> f32 {
    signed_area(edges, point).abs().min(1.0)
}

/// The winding number of `edges` integrated over the pixel square centered on
/// `point`: what each edge adds for the part of the square to its left.
fn signed_area(edges: &[[f32; 4]], point: [f32; 2]) -> f32 {
    let (left, top, bottom) = (point[0] - 0.5, point[1] - 0.5, point[1] + 0.5);
    let mut area = 0.0f32;
    for &[ax, ay, bx, by] in edges {
        if ay == by {
            continue;
        }
        // Downward edges add, upward ones subtract.
        let (sign, x0, y0, x1, y1) = if ay < by {
            (1.0, ax, ay, bx, by)
        } else {
            (-1.0, bx, by, ax, ay)
        };
        let (low, high) = (y0.max(top), y1.min(bottom));
        if low >= high {
            continue;
        }
        let slope = (x1 - x0) / (y1 - y0);
        let u0 = x0 + (low - y0) * slope - left;
        let u1 = x0 + (high - y0) * slope - left;
        area += sign * (high - low) * mean_clamped(u0, u1);
    }
    area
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

/// The winding area per row that edges wholly right of a tile add, kept as
/// each row's share of partly covered rows plus the steps of whole ones, so
/// adding an edge is constant work and rows are summed only when read.
/// Keeping those parts separate also preserves small spans until large
/// whole windings to their left and right have cancelled.
#[derive(Default)]
struct Backdrop {
    // With room past the last row for edges reaching the bottom.
    partial: [f32; TILE + 1],
    steps: [f32; TILE + 2],
    rows: [f32; TILE],
    stale: bool,
}

impl Backdrop {
    /// Adds the list of crossings leaving a column, from `id` on.
    fn add_list(&mut self, mut id: u32, crossings: &[Crossing], top: f32) {
        while id != 0 {
            let crossing = &crossings[id as usize - 1];
            self.add(crossing.edge, top);
            id = crossing.next_leaving;
        }
    }

    /// Adds the edge's span of the rows from device y `top`. The rows edges
    /// end in are hard to predict, so it adds zeros rather than branch on them.
    fn add(&mut self, [_, ay, _, by]: [f32; 4], top: f32) {
        let size = TILE as f32;
        let (sign, low, high) = if ay < by {
            (1.0, ay - top, by - top)
        } else {
            (-1.0, by - top, ay - top)
        };
        let (low, high) = (low.clamp(0.0, size), high.clamp(0.0, size));
        let first = (low as usize).min(TILE);
        let last = (high as usize).min(TILE);
        // The edge's share of its first row, the whole rows after it, and its
        // share of its last row if that is another one.
        let (start, whole, end) = if first == last {
            (high - low, 0.0, 0.0)
        } else {
            (first as f32 + 1.0 - low, sign, high - last as f32)
        };
        self.partial[first] += sign * start;
        self.steps[first + 1] += whole;
        self.steps[last] -= whole;
        self.partial[last] += sign * end;
        self.stale = true;
    }

    fn rows(&mut self) -> &[f32; TILE] {
        if self.stale {
            let mut whole = 0.0;
            for row in 0..TILE {
                whole += self.steps[row];
                self.rows[row] = self.partial[row] + whole;
            }
            self.stale = false;
        }
        &self.rows
    }
}

/// What every tile of one path shares.
struct Band {
    color: [f32; 4],
    scale_factor: f32,
    /// The device rectangle tiles are cut to.
    area: [f32; 4],
}

/// Storage `push_tiles` reuses. Lists are linked by one more than the index of
/// their next item, zero at the end. `bands` and `columns` hold list heads and
/// are all zero between uses: reading a list empties it.
#[derive(Default)]
pub(super) struct TileScratch {
    /// The edges whose first band each is, and the edge after each edge there.
    bands: Vec<u32>,
    next: Vec<u32>,
    /// The edges from above reaching the current band, and those of it reaching
    /// the next one, last first.
    reaching: Vec<u32>,
    continuing: Vec<u32>,
    crossings: Vec<Crossing>,
    columns: Vec<ColumnEdges>,
    /// The crossings going on into the column being swept.
    active: Vec<u32>,
}

/// An edge crossing a band.
struct Crossing {
    edge: [f32; 4],
    /// The column of its left end, `u32::MAX` left of the area.
    leave: u32,
    next_entering: u32,
    next_leaving: u32,
}

/// The crossings whose right end is in a column, and those whose left end is.
#[derive(Clone, Copy, Default)]
struct ColumnEdges {
    entering: u32,
    leaving: u32,
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
