//! Drawing paths, and paths kept by the identity of their vertices.
//!
//! A [`Primitive::Path`](crate::renderer::Primitive::Path) painted again with
//! the same `Arc` of vertices, offset, stroke width and scale has the same
//! device edges, so what planning worked out for it is kept: the edges, and the
//! atlas sprite or the tiles it is drawn with. A path is kept once it comes back
//! on a later frame; from then on a frame finds it by its key and only places
//! what was kept. Paths whose vertices are new each frame are drawn as before,
//! with the caches keyed by their edges (`PathSprites`, `PathTiles`).

use super::build::bounds_rect;
use super::frame::{ItemKind, Pages};
use super::order::{Rect, overlaps};
use super::path::{GpuPathTile, HashKeyed, PathGeometry};
use super::path_arena::PathArena;
use super::sprites::{SpriteCell, SpriteLookup};
use super::*;
use crate::core::color::Rgba;
use crate::core::geometry::{Bounds, Point};
use crate::renderer::Reach;
use crate::renderer::primitives::{PathVertex, path_reach};
use crate::renderer::text::{AtlasSlot, CoverageMask};
use smallvec::SmallVec;
use std::sync::{Arc, Weak};

/// Kept paths unused for this many frames are dropped.
const UNUSED_FRAMES: u64 = 2;

/// What a kept path is found by: its vertex storage and how it is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PathKey {
    vertices: usize,
    offset: [u32; 2],
    stroke_width: Option<u32>,
    scale_factor: [u32; 2],
}

impl PathKey {
    fn new(
        vertices: &Arc<[PathVertex]>,
        offset: Point,
        stroke_width: Option<f32>,
        scale_factor: [f32; 2],
    ) -> Self {
        Self {
            vertices: Arc::as_ptr(vertices) as *const PathVertex as usize,
            offset: [offset.x.to_bits(), offset.y.to_bits()],
            stroke_width: stroke_width.map(f32::to_bits),
            scale_factor: scale_factor.map(f32::to_bits),
        }
    }

    fn hash(&self) -> u64 {
        let mut hash = (self.vertices as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        for word in [
            u64::from(self.offset[0]) << 32 | u64::from(self.offset[1]),
            u64::from(self.stroke_width.unwrap_or(u32::MAX) ^ self.scale_factor[1]) << 32
                | u64::from(self.scale_factor[0]),
        ] {
            hash = (hash ^ word)
                .wrapping_mul(0xff51_afd7_ed55_8ccd)
                .rotate_left(29);
        }
        hash
    }
}

/// Tiles of a kept path for one visible rectangle.
pub(super) struct KeptTiles {
    visible: [f32; 4],
    covered: Option<[f32; 4]>,
    /// The color it was last drawn in, which tiles in the arena carry.
    pub color: [f32; 4],
    pub stored: StoredTiles,
}

/// Where a kept path's tiles are.
pub(super) enum StoredTiles {
    /// Its own, edges listed from 0; `again` once drawn from them twice.
    Own {
        tiles: Vec<GpuPathTile>,
        listed: Vec<[f32; 4]>,
        again: bool,
    },
    /// In the frame's kept prefix of tiles and of edges, from these indices:
    /// see [`super::path_arena`].
    Arena {
        tiles: u32,
        tile_count: u32,
        edges: u32,
        edge_count: u32,
    },
}

/// How a kept path is drawn from the atlas.
enum KeptSprite {
    /// Not placed yet: ask again next frame.
    Unknown,
    /// Too large for the atlas: always tiles.
    Never,
    /// In this slot of a page of this generation.
    Placed(AtlasSlot, u64, SpriteCell),
}

pub(super) struct KeptPath {
    pub key: PathKey,
    /// Holds the storage the key points at, so no other path can take its address.
    _vertices: Arc<[PathVertex]>,
    geometry: PathGeometry,
    sprite: KeptSprite,
    pub tiles: Option<KeptTiles>,
    last_used: u64,
}

/// A path drawn once: its key, its storage, and the frame it was seen.
type SeenPath = (PathKey, Weak<[PathVertex]>, u64);

/// Paths kept by the identity of their vertices.
#[derive(Default)]
pub(super) struct PathCache {
    frame: u64,
    pub kept: HashKeyed<Vec<KeptPath>>,
    /// Paths drawn once, by key, with their storage, which keeps its address
    /// from being reused, and the frame they were seen.
    /// The first entry fits inline. Only a hash collision needs a separate allocation.
    seen: HashKeyed<SmallVec<[SeenPath; 1]>>,
    pub arena: PathArena,
}

impl PathCache {
    /// Whether `path` was drawn on an earlier frame from the same vertices.
    pub(super) fn knows(&self, path: &PathPrimitive<'_>, scale_factor: [f32; 2]) -> bool {
        let key = PathKey::new(path.vertices, path.offset, path.stroke_width, scale_factor);
        let hash = key.hash();
        let kept = self.kept.get(&hash);
        let seen = self.seen.get(&hash);
        kept.is_some_and(|paths| paths.iter().any(|path| path.key == key))
            || seen.is_some_and(|paths| {
                (paths.iter()).any(|(seen, _, last)| *seen == key && *last < self.frame)
            })
    }

    /// What is noted of paths not kept, for tests.
    #[cfg(test)]
    pub(super) fn noted(&self) -> Vec<(u64, u64)> {
        let seen = self.seen.iter();
        let kept = self.kept.iter();
        let mut noted: Vec<_> = seen
            .flat_map(|(hash, paths)| paths.iter().map(|(_, _, frame)| (*hash, *frame)))
            .chain(kept.map(|(hash, paths)| (*hash, paths.len() as u64)))
            .collect();
        noted.sort_unstable();
        noted
    }

    pub(super) fn begin_frame(&mut self) {
        self.frame += 1;
        let frame = self.frame;
        let arena = &mut self.arena;
        self.kept.retain(|_, paths| {
            paths.retain(|path| {
                let used = path.last_used + UNUSED_FRAMES >= frame;
                if !used {
                    arena.forget(path.tiles.as_ref());
                }
                used
            });
            !paths.is_empty()
        });
        self.seen.retain(|_, paths| {
            paths.retain(|(_, _, last_seen)| *last_seen + UNUSED_FRAMES >= frame);
            !paths.is_empty()
        });
    }
}

/// The path primitive's fields.
#[derive(Clone, Copy)]
pub(super) struct PathPrimitive<'a> {
    pub vertices: &'a Arc<[PathVertex]>,
    pub offset: Point,
    pub color: Rgba,
    pub stroke_width: Option<f32>,
}

impl PathPrimitive<'_> {
    /// Whether it can draw on anything within `visible`, device pixels.
    pub(super) fn is_seen(&self, visible: Option<Rect>, [sx, sy]: [f32; 2]) -> bool {
        let reach = path_reach(self.vertices, self.offset, self.stroke_width);
        match (reach, visible) {
            (Reach::Within(reach), Some(visible)) => {
                let rect = [
                    reach.x() * sx,
                    reach.y() * sy,
                    (reach.x() + reach.width()) * sx,
                    (reach.y() + reach.height()) * sy,
                ];
                overlaps(rect, visible)
            }
            (Reach::Nothing, _) | (_, None) => false,
            (Reach::Unbounded, Some(_)) => true,
        }
    }
}

/// A path's tiles worked out before its turn: see [`super::path_ahead`].
pub(super) struct PlannedPath<'a> {
    /// Its hashes in [`PathSprites`], unless it is too large, and [`PathTiles`].
    pub sprite: Option<u64>,
    pub hash: u64,
    pub tiles: &'a [GpuPathTile],
    /// The edges the tiles list, from 0.
    pub edges: &'a [[f32; 4]],
    pub covered: Option<[f32; 4]>,
}

/// What is known of a path before it is built.
pub(super) enum Ahead<'a> {
    Nothing,
    /// It can be seen, and maybe its tiles.
    Seen(Option<PlannedPath<'a>>),
}

impl<T: Clone> FramePlanner<T> {
    /// Draws `path` within `visible`, logical pixels, from what was kept for it
    /// if it was drawn before with the same vertices. Returns whether what was
    /// worked out `ahead` was used.
    // Out of line, so the loop over every primitive stays small.
    #[inline(never)]
    pub(super) fn build_path_primitive(
        &mut self,
        frame: &mut FrameData<T>,
        path: PathPrimitive<'_>,
        ahead: Ahead<'_>,
        visible: Option<Bounds>,
        clip: u32,
        scale_factor: [f32; 2],
    ) -> Result<bool, RendererError> {
        // A separately rounded clip origin and size can keep a pixel past
        // the logical edge. Test both fresh and kept paths against that clip.
        let visible = visible.map(|_| frame.clip_edges[clip as usize]);
        let key = PathKey::new(path.vertices, path.offset, path.stroke_width, scale_factor);
        let hash = key.hash();
        let cache = &mut self.path_cache;
        let found = cache
            .kept
            .get(&hash)
            .and_then(|paths| paths.iter().position(|kept| kept.key == key));
        let index = match found {
            Some(index) => index,
            None => {
                if matches!(ahead, Ahead::Nothing) && !path.is_seen(visible, scale_factor) {
                    return Ok(false);
                }
                let frame_number = cache.frame;
                let seen = cache.seen.entry(hash).or_default();
                let returning = seen.iter().position(|(seen_key, storage, _)| {
                    *seen_key == key
                        && storage
                            .upgrade()
                            .is_some_and(|storage| Arc::ptr_eq(&storage, path.vertices))
                });
                let returning = match returning {
                    Some(at) => {
                        let (_, _, last_seen) = seen.swap_remove(at);
                        last_seen < frame_number
                    }
                    None => false,
                };
                if !returning {
                    seen.push((key, Arc::downgrade(path.vertices), frame_number));
                    match ahead {
                        Ahead::Nothing => self.path_ahead.missed = true,
                        Ahead::Seen(Some(planned)) => {
                            if self.place_planned(frame, planned, clip, scale_factor) {
                                return Ok(true);
                            }
                        }
                        Ahead::Seen(None) => {}
                    }
                    let mut geometry = std::mem::take(&mut frame.path);
                    let built = geometry
                        .set(
                            path.vertices,
                            [path.offset.x, path.offset.y],
                            path.stroke_width,
                            scale_factor,
                        )
                        .and_then(|()| {
                            self.build_path(frame, &geometry, path.color, clip, scale_factor)
                        });
                    frame.path = geometry;
                    return built.map(|()| false);
                }
                let mut geometry = PathGeometry::default();
                geometry.set(
                    path.vertices,
                    [path.offset.x, path.offset.y],
                    path.stroke_width,
                    scale_factor,
                )?;
                let paths = cache
                    .kept
                    .entry(hash)
                    .or_insert_with(|| Vec::with_capacity(1));
                paths.push(KeptPath {
                    key,
                    _vertices: Arc::clone(path.vertices),
                    geometry,
                    sprite: KeptSprite::Unknown,
                    tiles: None,
                    last_used: frame_number,
                });
                paths.len() - 1
            }
        };
        self.draw_kept(frame, hash, index, path.color, visible, clip, scale_factor)?;
        Ok(false)
    }

    /// Draws a path from tiles worked out ahead, leaving the caches as building it
    /// would. Returns false, having done nothing, when they may know the path.
    fn place_planned(
        &mut self,
        frame: &mut FrameData<T>,
        path: PlannedPath<'_>,
        clip: u32,
        scale_factor: [f32; 2],
    ) -> bool {
        // As `place_path_sprite` does before it looks a path up.
        self.path_sprites.sync_epoch(self.text_cache.epoch());
        let sprite_known = path
            .sprite
            .is_some_and(|hash| self.path_sprites.knows(hash));
        if sprite_known || self.path_tiles.knows(path.hash) {
            return false;
        }
        if let Some(hash) = path.sprite {
            self.path_sprites.note(hash);
        }
        self.path_tiles.note(path.hash);
        let start = frame.path_tiles.len() as u32;
        let base = frame.path_edges.len() as u32;
        frame.path_edges.extend_from_slice(path.edges);
        frame.path_tiles.extend(path.tiles.iter().map(|tile| {
            // A tile without edges lists them from 0.
            let first = if tile.edges[1] == 0 { 0 } else { base };
            GpuPathTile {
                edges: [tile.edges[0] + first, tile.edges[1]],
                ..*tile
            }
        }));
        if let Some(rect) = path.covered {
            let kind = ItemKind::Sprites {
                kind: KIND_PATH,
                start,
                count: path.tiles.len() as u32,
                pages: Pages::default(),
                simple: false,
            };
            frame.push_item(kind, clip, rect, scale_factor[0]);
        }
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_kept(
        &mut self,
        frame: &mut FrameData<T>,
        hash: u64,
        index: usize,
        color: Rgba,
        visible: Option<Rect>,
        clip: u32,
        scale_factor: [f32; 2],
    ) -> Result<(), RendererError> {
        let cache = &mut self.path_cache;
        let kept = &mut cache.kept.get_mut(&hash).expect("kept path")[index];
        kept.last_used = cache.frame;
        let Some(visible_edges) = visible else {
            return Ok(());
        };
        if !overlaps(kept.geometry.bounds, visible_edges) {
            return Ok(());
        }
        if let KeptSprite::Placed(slot, generation, cell) = kept.sprite {
            if self.text_cache.use_sprite(slot, generation) {
                return self.push_path_sprite(frame, slot, cell, color, clip, scale_factor);
            }
            kept.sprite = KeptSprite::Unknown;
        }
        if matches!(kept.sprite, KeptSprite::Unknown) {
            if !self.path_sprites.fits(&kept.geometry) {
                kept.sprite = KeptSprite::Never;
            } else {
                let geometry = std::mem::take(&mut kept.geometry);
                let placed = self.place_path_sprite(&geometry);
                let kept = &mut self.path_cache.kept.get_mut(&hash).expect("kept path")[index];
                kept.geometry = geometry;
                if let Some((slot, generation, cell)) = placed? {
                    kept.sprite = KeptSprite::Placed(slot, generation, cell);
                    return self.push_path_sprite(frame, slot, cell, color, clip, scale_factor);
                }
            }
        }

        let cache = &mut self.path_cache;
        let kept = &mut cache.kept.get_mut(&hash).expect("kept path")[index];
        let start = frame.path_tiles.len() as u32;
        let base = frame.path_edges.len() as u32;
        let fresh = kept
            .tiles
            .as_ref()
            .is_none_or(|tiles| tiles.visible != visible_edges);
        if fresh {
            cache.arena.forget(kept.tiles.as_ref());
            // Tile into the reusable frame buffers. Keep exactly the ranges
            // we emitted, without growing two vectors per returning path.
            let covered = kept.geometry.push_tiles(
                color,
                scale_factor,
                visible_edges,
                &mut self.path_tiles.scratch,
                &mut frame.path_tiles,
                &mut frame.path_edges,
            );
            let tiles = frame.path_tiles[start as usize..]
                .iter_mut()
                .map(|tile| {
                    // A solid run lists no edges, but even an empty list
                    // needs a local index when a picture copies the frame.
                    if tile.edges[1] == 0 {
                        tile.edges[0] = base;
                    }
                    GpuPathTile {
                        edges: [tile.edges[0] - base, tile.edges[1]],
                        ..*tile
                    }
                })
                .collect();
            let listed = frame.path_edges[base as usize..].to_vec();
            kept.tiles = Some(KeptTiles {
                visible: visible_edges,
                covered,
                color: color.to_array(),
                stored: StoredTiles::Own {
                    tiles,
                    listed,
                    again: false,
                },
            });
        }
        let tiles = kept.tiles.as_mut().expect("tiled above");
        let Some(rect) = tiles.covered else {
            return Ok(());
        };
        let color = color.to_array();
        let (start, count) = match &mut tiles.stored {
            // Drawn again as the arena has it: nothing to copy.
            &mut StoredTiles::Arena {
                tiles: at,
                tile_count,
                ..
            } if tiles.color == color && !frame.recording => (at, tile_count),
            &mut StoredTiles::Arena {
                tiles: at,
                tile_count,
                edges,
                edge_count,
            } => {
                let listed = edges as usize..(edges + edge_count) as usize;
                frame.path_edges.extend_from_within(listed);
                for at in at..at + tile_count {
                    let tile = frame.path_tiles[at as usize];
                    frame.path_tiles.push(GpuPathTile {
                        color,
                        edges: [tile.edges[0] - edges + base, tile.edges[1]],
                        ..tile
                    });
                }
                (start, tile_count)
            }
            StoredTiles::Own {
                tiles: own,
                listed,
                again,
            } => {
                if !fresh {
                    frame.path_edges.extend_from_slice(listed);
                    frame.path_tiles.extend(own.iter().map(|tile| GpuPathTile {
                        color,
                        edges: [tile.edges[0] + base, tile.edges[1]],
                        ..*tile
                    }));
                }
                if std::mem::replace(again, true) {
                    cache.arena.promote(hash, kept.key);
                }
                // The color they move into the arena in.
                tiles.color = color;
                (start, own.len() as u32)
            }
        };
        let kind = ItemKind::Sprites {
            kind: KIND_PATH,
            start,
            count,
            pages: Pages::default(),
            simple: false,
        };
        frame.push_item(kind, clip, rect, scale_factor[0]);
        Ok(())
    }

    /// The atlas slot `path` is drawn from, placing it there if it was seen on
    /// an earlier frame; `None` to draw it as tiles.
    fn place_path_sprite(
        &mut self,
        path: &PathGeometry,
    ) -> Result<Option<(AtlasSlot, u64, SpriteCell)>, RendererError> {
        // A font loaded earlier in this frame may have emptied the atlas.
        self.path_sprites.sync_epoch(self.text_cache.epoch());
        let (cell, key) = match self.path_sprites.lookup(path) {
            SpriteLookup::Analytic => return Ok(None),
            SpriteLookup::Placed(slot, generation, cell, key) => {
                if self.text_cache.use_sprite(slot, generation) {
                    return Ok(Some((slot, generation, cell)));
                }
                // Its atlas page was emptied: place it again.
                (cell, key)
            }
            SpriteLookup::Rasterize(cell, key) => (cell, key),
        };
        // Even a tiny mask can have thousands of edges. Keep the smaller
        // representation until the backend reaches this upload.
        let mask = if size_of_val(path.edges.as_slice()) + size_of::<(PathGeometry, SpriteCell)>()
            < (cell.width * cell.height) as usize
        {
            let shape = PathGeometry {
                edges: path.edges.clone(),
                ..*path
            };
            CoverageMask::Deferred(Box::new(move || {
                shape.rasterize(cell.origin, cell.width, cell.height)
            }))
        } else {
            CoverageMask::Pixels(path.rasterize(cell.origin, cell.width, cell.height))
        };
        match self.text_cache.place_sprite(cell.width, cell.height, mask) {
            Ok((slot, generation)) => {
                self.path_sprites.place(key, slot, generation);
                Ok(Some((slot, generation, cell)))
            }
            // Without atlas room the path is still drawn, as tiles.
            Err(RendererResourceError::ResourcePressure { .. }) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn push_path_sprite(
        &mut self,
        frame: &mut FrameData<T>,
        slot: AtlasSlot,
        cell: SpriteCell,
        color: Rgba,
        clip: u32,
        scale_factor: [f32; 2],
    ) -> Result<(), RendererError> {
        let (page_width, page_height) =
            self.text_cache
                .atlas()
                .page_extent(slot.page)
                .ok_or_else(|| {
                    RendererResourceError::missing(RendererResourceKind::Glyph, slot.page as u32)
                })?;
        let rect = slot.rect;
        let sprite = GpuGlyph {
            bounds: [
                cell.origin[0] / scale_factor[0],
                cell.origin[1] / scale_factor[1],
                cell.width as f32 / scale_factor[0],
                cell.height as f32 / scale_factor[1],
            ],
            uv: [
                rect.x as f32 / page_width as f32,
                rect.y as f32 / page_height as f32,
                rect.width as f32 / page_width as f32,
                rect.height as f32 / page_height as f32,
            ],
            color: color.to_array(),
        };
        let kind = ItemKind::Sprites {
            kind: KIND_PATH_SPRITE,
            start: frame.glyphs.len() as u32,
            count: 1,
            pages: Pages::coverage(slot.page as u32),
            simple: false,
        };
        frame.glyphs.push(sprite);
        frame.push_item(kind, clip, bounds_rect(sprite.bounds), scale_factor[0]);
        Ok(())
    }

    /// Draws `path` from the atlas when it is a small shape drawn before, and as
    /// analytic tiles otherwise.
    pub(super) fn build_path(
        &mut self,
        frame: &mut FrameData<T>,
        path: &PathGeometry,
        color: Rgba,
        clip: u32,
        scale_factor: [f32; 2],
    ) -> Result<(), RendererError> {
        // A fill whose vertices all project to one point has no atlas cell or tiles.
        if path.edges.is_empty() {
            return Ok(());
        }
        if let Some((slot, _, cell)) = self.place_path_sprite(path)? {
            return self.push_path_sprite(frame, slot, cell, color, clip, scale_factor);
        }
        let start = frame.path_tiles.len() as u32;
        let visible = frame.clip_edges[clip as usize];
        if let Some(rect) = self.path_tiles.push(
            path,
            color,
            scale_factor,
            visible,
            &mut frame.path_tiles,
            &mut frame.path_edges,
        ) {
            let kind = ItemKind::Sprites {
                kind: KIND_PATH,
                start,
                count: frame.path_tiles.len() as u32 - start,
                pages: Pages::default(),
                simple: false,
            };
            frame.push_item(kind, clip, rect, scale_factor[0]);
        }
        Ok(())
    }
}

#[test]
fn retaining_an_interleaved_solid_path_keeps_local_edges() {
    let mut planner = FramePlanner::<()>::new(&RendererResourceLimits::default());
    let mut frame = FrameData::default();
    let vertices = Arc::from([
        PathVertex::new(3., 3.),
        PathVertex::new(181., 3.),
        PathVertex::new(181., 181.),
        PathVertex::new(3., 181.),
    ]);
    for pass in 0..2 {
        planner.begin_frame(None).unwrap();
        frame.clear();
        planner.path_cache.sync_arena(&mut frame);
        frame.clip_edges.push([0., 0., 300., 300.]);
        for (x, color) in [(10. + pass as f32, Rgba::RED), (32., Rgba::GREEN)] {
            planner
                .build_path_primitive(
                    &mut frame,
                    PathPrimitive {
                        vertices: &vertices,
                        offset: Point::new(x, 0.),
                        color,
                        stroke_width: None,
                    },
                    Ahead::Nothing,
                    Some(Bounds::from_xywh(0., 0., 300., 300.)),
                    0,
                    [1.; 2],
                )
                .unwrap();
        }
    }
    let kept = planner.path_cache.kept.values().flatten().next().unwrap();
    let StoredTiles::Own { tiles, listed, .. } = &kept.tiles.as_ref().unwrap().stored else {
        panic!("the second draw keeps its own tiles");
    };
    assert_eq!(tiles.capacity(), tiles.len());
    assert_eq!(listed.capacity(), listed.len());
    let start = frame
        .path_tiles
        .partition_point(|tile| tile.color == Rgba::RED.to_array());
    let base = frame.path_tiles[start].edges[0] as usize;
    assert_eq!(frame.path_tiles.len() - start, tiles.len());
    assert!(base > 0 && tiles.iter().any(|tile| tile.edges[1] == 0));
    assert_eq!(&frame.path_edges[base..], &listed[..]);
    for (tile, original) in tiles.iter().zip(&frame.path_tiles[start..]) {
        assert_eq!(original.color, Rgba::GREEN.to_array());
        assert_eq!(original.edges, [tile.edges[0] + base as u32, tile.edges[1]]);
    }
}

#[test]
fn fresh_and_kept_paths_reach_the_rounded_clip_edge() {
    use crate::renderer::{Primitive, Scene};

    struct NoImages;
    impl TextureUpload for NoImages {
        type Texture = ();
        fn upload(&self, _: Size, _: &[u8]) {
            unreachable!()
        }
    }

    // The origin and height round separately to 1 and 100. Both fills
    // cover part of row 100 despite starting beyond the logical clip.
    let draws = [
        (Size::new(321.5, 800.), 80, 2., 400., 401.25),
        (Size::new(80., 100.24), 160, 0.25, 50., 50.55),
    ]
    .map(|(size, width, y, end, top)| {
        let mut planner = FramePlanner::new(&RendererResourceLimits::default());
        let mut frame = FrameData::default();
        let mut scene = Scene::new();
        scene.push_layer(Bounds::from_xywh(0., y, 40., end - y));
        scene.insert(Primitive::Path {
            vertices: Arc::from([
                PathVertex::new(8., top),
                PathVertex::new(32., top),
                PathVertex::new(32., top + 8.),
                PathVertex::new(8., top + 8.),
            ]),
            offset: Point::ZERO,
            color: Rgba::WHITE,
            stroke_width: None,
        });
        scene.pop_layer();
        let damage = Bounds::from_xywh(10., end - 1., 12., 3.);
        [None, None, Some(damage)].map(|region| {
            planner.begin_frame(None).unwrap();
            planner
                .build(&mut frame, &scene, (width, 200), size, region, &NoImages)
                .unwrap();
            assert_eq!(frame.clip_edges[1][3], 101.);
            frame.plan.refs.len()
        })
    });
    assert_eq!(draws, [[1; 3]; 2]);
}
