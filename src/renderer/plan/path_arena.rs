//! Tiles of kept paths, kept in the frame's buffers from one frame to the next.
//!
//! Keep returning paths in the frame buffers where they were tiled when
//! possible. Others move there when drawn from the same tiles twice.
//! The arena is the prefix of `path_tiles` and `path_edges` that
//! [`FrameData::clear`] leaves in place. Later frames draw it by index there,
//! copying nothing, as Vello appends a scene encoded once: only the sprite
//! references are written. A path drawn in another color, or into a picture
//! being planned, copies its tiles out as before. Pack the arena once
//! unused ranges take more space than the live ones.

use super::path::GpuPathTile;
use super::path_cache::{KeptTiles, PathCache, PathKey, StoredTiles};
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

/// Tells apart the arenas of different caches, so a cache never reads one it
/// did not fill, and an arena before and after packing.
static NEXT_ARENA: AtomicU64 = AtomicU64::new(1);

/// The kept prefix of a frame's tile and edge buffers. Under one `id` the
/// prefix only grows: what it held stays as it was, so a backend that keeps
/// the buffers on the GPU uploads only what follows.
#[derive(Clone, Copy, Default)]
pub(crate) struct ArenaMark {
    pub id: u64,
    pub tiles: usize,
    pub edges: usize,
}

/// What a [`PathCache`] keeps in the arena.
#[derive(Default)]
pub(super) struct PathArena {
    id: u64,
    /// Bytes in the arena still drawn from, and those no longer needed.
    live: usize,
    garbage: usize,
    /// Kept paths to move into the arena when the next frame starts.
    promote: Vec<(u64, PathKey)>,
}

impl PathArena {
    pub(super) fn promote(&mut self, hash: u64, key: PathKey) {
        self.promote.push((hash, key));
    }

    fn bytes(tiles: usize, edges: usize) -> usize {
        tiles * size_of::<GpuPathTile>() + edges * size_of::<[f32; 4]>()
    }

    /// Keep the just-tiled path where it was written. An intervening
    /// one-off path becomes unused space in the prefix. Never retain a
    /// gap that would force the existing arena to be packed.
    pub(super) fn keep_in_place<T>(
        &mut self,
        frame: &mut FrameData<T>,
        tiles: u32,
        edges: u32,
    ) -> Option<StoredTiles> {
        let gap = Self::bytes(
            tiles as usize - frame.arena.tiles,
            edges as usize - frame.arena.edges,
        );
        if self.garbage + gap > self.live {
            return None;
        }
        let tile_count = frame.path_tiles.len() - tiles as usize;
        let edge_count = frame.path_edges.len() - edges as usize;
        self.garbage += gap;
        self.live += Self::bytes(tile_count, edge_count);
        frame.arena.tiles = frame.path_tiles.len();
        frame.arena.edges = frame.path_edges.len();
        Some(StoredTiles::Arena {
            tiles,
            tile_count: tile_count as u32,
            edges,
            edge_count: edge_count as u32,
        })
    }

    /// Notes that `tiles` are drawn from no longer.
    pub(super) fn forget(&mut self, tiles: Option<&KeptTiles>) {
        if let Some(KeptTiles {
            stored:
                StoredTiles::Arena {
                    tile_count,
                    edge_count,
                    ..
                },
            ..
        }) = tiles
        {
            let bytes = Self::bytes(*tile_count as usize, *edge_count as usize);
            self.live -= bytes;
            self.garbage += bytes;
        }
    }
}

impl PathCache {
    /// Fits the arena to `frame`, just cleared down to it: moves the paths
    /// waiting into it, and packs it when it is mostly garbage.
    pub(super) fn sync_arena<T>(&mut self, frame: &mut FrameData<T>) {
        if self.arena.id == 0 || frame.arena.id != self.arena.id {
            for tiles in self.kept.values_mut().flatten().map(|path| &mut path.tiles) {
                if matches!(
                    tiles,
                    Some(KeptTiles {
                        stored: StoredTiles::Arena { .. },
                        ..
                    })
                ) {
                    *tiles = None;
                }
            }
            frame.path_tiles.clear();
            frame.path_edges.clear();
            self.arena.id = NEXT_ARENA.fetch_add(1, Ordering::Relaxed);
            self.arena.live = 0;
            self.arena.garbage = 0;
        }
        if self.arena.garbage > self.arena.live {
            self.pack_arena(frame);
        }
        for (hash, key) in std::mem::take(&mut self.arena.promote) {
            let Some(path) = self
                .kept
                .get_mut(&hash)
                .and_then(|paths| paths.iter_mut().find(|path| path.key == key))
            else {
                continue;
            };
            let Some(kept) = &mut path.tiles else {
                continue;
            };
            let StoredTiles::Own { tiles, listed, .. } = &kept.stored else {
                continue;
            };
            let at = frame.path_tiles.len() as u32;
            let edges = frame.path_edges.len() as u32;
            frame.path_edges.extend_from_slice(listed);
            frame
                .path_tiles
                .extend(tiles.iter().map(|tile| GpuPathTile {
                    color: kept.color,
                    edges: [tile.edges[0] + edges, tile.edges[1]],
                    ..*tile
                }));
            self.arena.live += PathArena::bytes(tiles.len(), listed.len());
            kept.stored = StoredTiles::Arena {
                tiles: at,
                tile_count: tiles.len() as u32,
                edges,
                edge_count: listed.len() as u32,
            };
        }
        frame.arena = ArenaMark {
            id: self.arena.id,
            tiles: frame.path_tiles.len(),
            edges: frame.path_edges.len(),
        };
    }

    /// Copies the arena's tiles still drawn from into a new one.
    fn pack_arena<T>(&mut self, frame: &mut FrameData<T>) {
        let (mut packed_tiles, mut packed_edges) = (Vec::new(), Vec::new());
        for kept in self
            .kept
            .values_mut()
            .flatten()
            .filter_map(|path| path.tiles.as_mut())
        {
            let StoredTiles::Arena {
                tiles,
                tile_count,
                edges,
                edge_count,
            } = &mut kept.stored
            else {
                continue;
            };
            let at = packed_tiles.len() as u32;
            let moved = packed_edges.len() as u32;
            packed_edges.extend_from_slice(
                &frame.path_edges[*edges as usize..(*edges + *edge_count) as usize],
            );
            packed_tiles.extend(
                frame.path_tiles[*tiles as usize..(*tiles + *tile_count) as usize]
                    .iter()
                    .map(|tile| GpuPathTile {
                        edges: [tile.edges[0] - *edges + moved, tile.edges[1]],
                        ..*tile
                    }),
            );
            *tiles = at;
            *edges = moved;
        }
        frame.path_tiles = packed_tiles;
        frame.path_edges = packed_edges;
        self.arena.garbage = 0;
        // Tiles moved, so the packed arena is a new one.
        self.arena.id = NEXT_ARENA.fetch_add(1, Ordering::Relaxed);
    }
}
