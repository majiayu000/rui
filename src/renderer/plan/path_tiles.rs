//! Tiles of analytic paths kept across frames by their exact edges, for paths
//! drawn again with new vertex storage that `path_cache` cannot find.

use super::path::{GpuPathTile, HashKeyed, PathGeometry, TileScratch};
use super::sprites::hash_edges;
use crate::core::color::Rgba;

/// Analytic paths unused for this many frames lose their kept tiles.
pub(super) const UNUSED_TILE_FRAMES: u64 = 2;

pub(super) struct TiledPath {
    /// The path's device edges and the visible rectangle it was tiled for.
    edges: Vec<[f32; 4]>,
    visible: [f32; 4],
    scale_factor: [f32; 2],
    tiles: Vec<GpuPathTile>,
    /// The edges the tiles list, from 0.
    listed: Vec<[f32; 4]>,
    covered: Option<[f32; 4]>,
    last_used: u64,
}

/// Tiles of analytic paths from earlier frames, so a path drawn again the same
/// way, as a still chart or a backdrop is, is copied rather than tiled again.
/// The key is the exact edges and visible rectangle; color is set on copy.
#[derive(Default)]
pub(super) struct PathTiles {
    frame: u64,
    pub(super) entries: HashKeyed<Vec<TiledPath>>,
    /// Keys of paths tiled without keeping, and the frame they were last seen:
    /// a path's tiles are kept only once it comes back.
    seen: HashKeyed<u64>,
    /// New geometry and paths kept by vertex identity are tiled in turn.
    pub(super) scratch: TileScratch,
}

impl PathTiles {
    pub(super) fn begin_frame(&mut self) {
        self.scratch.begin_frame();
        self.frame += 1;
        let frame = self.frame;
        self.entries.retain(|_, paths| {
            paths.retain(|path| path.last_used + UNUSED_TILE_FRAMES >= frame);
            !paths.is_empty()
        });
        self.seen
            .retain(|_, last_seen| *last_seen + UNUSED_TILE_FRAMES >= frame);
    }

    /// What is noted of paths not kept, for tests.
    #[cfg(test)]
    pub(super) fn noted(&self) -> Vec<(u64, u64)> {
        let seen = self.seen.iter().map(|(hash, frame)| (*hash, *frame));
        let kept = self.entries.iter();
        let kept = kept.map(|(hash, paths)| (*hash, paths.len() as u64));
        let mut noted: Vec<_> = seen.chain(kept).collect();
        noted.sort_unstable();
        noted
    }

    /// The hash of `geometry` tiled for `visible`.
    pub(super) fn key(geometry: &PathGeometry, visible: [f32; 4], scale_factor: [f32; 2]) -> u64 {
        // Four parallel FNV-style lanes, one per coordinate, seeded by the clip.
        // Fold the high bits down so pairs of sign changes don't cancel.
        let mut lanes = visible.map(f32::to_bits);
        for edge in &geometry.edges {
            for i in 0..4 {
                let bits = edge[i].to_bits();
                lanes[i] = (lanes[i] ^ bits ^ (bits >> 16)).wrapping_mul(0x0100_0193);
            }
        }
        hash_edges([lanes.map(f32::from_bits)])
            ^ u64::from(scale_factor[0].to_bits())
            ^ (u64::from(scale_factor[1].to_bits()) << 32)
    }

    /// Whether a path of this hash was seen on an earlier frame, so its tiles
    /// are kept, or will be.
    pub(super) fn knows(&self, hash: u64) -> bool {
        let earlier = |seen: &u64| *seen < self.frame;
        self.entries.contains_key(&hash) || self.seen.get(&hash).is_some_and(earlier)
    }

    /// Notes a path of a hash not known, as `push` does.
    pub(super) fn note(&mut self, hash: u64) {
        self.seen.insert(hash, self.frame);
    }

    /// `PathGeometry::push_tiles`, from the kept tiles when there are some.
    pub(super) fn push(
        &mut self,
        geometry: &PathGeometry,
        color: Rgba,
        scale_factor: [f32; 2],
        visible: [f32; 4],
        tiles: &mut Vec<GpuPathTile>,
        edges: &mut Vec<[f32; 4]>,
    ) -> Option<[f32; 4]> {
        let hash = Self::key(geometry, visible, scale_factor);
        let frame = self.frame;
        let kept = self.entries.get_mut(&hash).and_then(|paths| {
            paths.iter().position(|path| {
                path.visible == visible
                    && path.scale_factor == scale_factor
                    && path.edges == geometry.edges
            })
        });
        let returning = || matches!(self.seen.get(&hash), Some(&last) if last < frame);
        if kept.is_none() && !returning() {
            // Seen first this frame: tile it and keep nothing yet.
            self.seen.insert(hash, frame);
            return geometry.push_tiles(
                color,
                scale_factor,
                visible,
                &mut self.scratch,
                tiles,
                edges,
            );
        }
        let paths = self.entries.entry(hash).or_default();
        let path = match kept {
            Some(index) => &mut paths[index],
            None => {
                let (mut kept_tiles, mut listed) = (Vec::new(), Vec::new());
                let covered = geometry.push_tiles(
                    color,
                    scale_factor,
                    visible,
                    &mut self.scratch,
                    &mut kept_tiles,
                    &mut listed,
                );
                paths.push(TiledPath {
                    edges: geometry.edges.clone(),
                    visible,
                    scale_factor,
                    tiles: kept_tiles,
                    listed,
                    covered,
                    last_used: frame,
                });
                paths.last_mut().expect("just pushed")
            }
        };
        path.last_used = frame;
        let base = edges.len() as u32;
        edges.extend_from_slice(&path.listed);
        let color = color.to_array();
        tiles.extend(path.tiles.iter().map(|tile| GpuPathTile {
            color,
            edges: [tile.edges[0] + base, tile.edges[1]],
            ..*tile
        }));
        path.covered
    }
}

#[test]
fn only_returning_geometry_is_kept_across_frames() {
    use crate::renderer::primitives::PathVertex;

    let mut cache = PathTiles::default();
    let mut geometry = PathGeometry::default();
    let (mut tiles, mut edges) = (Vec::new(), Vec::new());
    // Two interior points change sign together. The bounds and outer edges
    // stay fixed, and drawing twice in one frame is still a first sighting.
    for (x, kept) in [(8.0, 0), (-8.0, 0), (8.0, 1), (-8.0, 2)] {
        cache.begin_frame();
        let vertices = [
            PathVertex::new(-96.0, 0.0),
            PathVertex::new(96.0, 0.0),
            PathVertex::new(x, 24.0),
            PathVertex::new(x, 48.0),
            PathVertex::new(96.0, 80.0),
            PathVertex::new(-96.0, 80.0),
        ];
        geometry.set(&vertices, [0.0; 2], None, [1.0; 2]).unwrap();
        for _ in 0..2 {
            tiles.clear();
            edges.clear();
            cache.push(
                &geometry,
                Rgba::RED,
                [1.0; 2],
                [-100.0, 0.0, 100.0, 96.0],
                &mut tiles,
                &mut edges,
            );
            assert_eq!(cache.entries.len(), kept);
        }
    }
}
