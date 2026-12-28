//! Tests of `path`: coverage, tiles, and the kept tiles.

use super::super::path_tiles::{PathTiles, UNUSED_TILE_FRAMES};
use super::*;

fn geometry(points: &[(f32, f32)], stroke_width: Option<f32>) -> PathGeometry {
    let vertices: Vec<PathVertex> = points.iter().map(|&(x, y)| PathVertex::new(x, y)).collect();
    let mut geometry = PathGeometry::default();
    geometry
        .set(&vertices, [0.0; 2], stroke_width, [1.0; 2])
        .expect("valid path");
    geometry
}

/// Per-pixel reference for both the atlas masks and the tiled shader.
fn coverage(edges: &[[f32; 4]], point: [f32; 2]) -> f32 {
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

#[test]
fn atlas_rows_match_individual_pixels() {
    let points = [
        (-5.25, -1.0),
        (87.0, 1.25),
        (2.5, 9.75),
        (2.50001, -2.0),
        (-4.0, 4.0),
    ];
    for stroke in [None, Some(1.25)] {
        let path = geometry(&points, stroke);
        let origin = [-8.0, -4.0];
        for width in [1, 37, MAX_SPRITE_SIZE as u32] {
            let mask = path.rasterize(origin, width, 17);
            assert_eq!(mask.len(), width as usize * 17);
            for (i, &pixel) in mask.iter().enumerate() {
                let x = origin[0] + (i as u32 % width) as f32 + 0.5;
                let y = origin[1] + (i as u32 / width) as f32 + 0.5;
                let expected = (coverage(&path.edges, [x, y]) * 255.0).round() as u8;
                assert_eq!(pixel, expected, "{stroke:?} {x} {y}");
            }
        }
    }
}

#[test]
fn fill_coverage_is_the_area_inside_and_follows_nonzero() {
    let square = geometry(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)], None);
    let at = |x, y| coverage(&square.edges, [x, y]);
    assert_eq!(at(5.5, 5.5), 1.0);
    assert_eq!(at(20.5, 5.5), 0.0);
    assert!((at(10.0, 5.5) - 0.5).abs() < 1e-6, "half the square inside");
    assert!((at(10.25, 5.5) - 0.25).abs() < 1e-6);
    assert!((at(10.0, 10.0) - 0.25).abs() < 1e-6, "a corner");

    // A concave arrow: the notch is outside, which a triangle fan gets wrong.
    let arrow = geometry(&[(0.0, 0.0), (20.0, 10.0), (0.0, 20.0), (8.0, 10.0)], None);
    let at = |x, y| coverage(&arrow.edges, [x, y]);
    assert_eq!(at(2.5, 10.5), 0.0, "in the notch");
    assert_eq!(at(12.5, 10.5), 1.0, "in the body");

    // Wound twice (a square traced two times) still covers once, and the
    // other direction covers the same.
    let twice = geometry(
        &[
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
        ],
        None,
    );
    assert_eq!(coverage(&twice.edges, [5.5, 5.5]), 1.0);
    let reversed = geometry(&[(0.0, 10.0), (10.0, 10.0), (10.0, 0.0), (0.0, 0.0)], None);
    assert!((coverage(&reversed.edges, [10.25, 5.5]) - 0.25).abs() < 1e-6);
}

#[test]
fn stroke_covers_segments_once_with_butt_ends() {
    let corner = geometry(&[(0.0, 10.0), (20.0, 10.0), (20.0, 30.0)], Some(4.0));
    let at = |x, y| coverage(&corner.edges, [x, y]);
    assert_eq!(at(10.5, 10.0), 1.0);
    assert_eq!(at(10.5, 13.0), 0.0, "past half the width");
    assert!((at(10.5, 12.0) - 0.5).abs() < 1e-6);
    assert_eq!(at(20.5, 11.5), 1.0, "the joint, covered once");
    assert_eq!(at(-1.0, 10.0), 0.0, "past the butt end");
    // Either direction draws the same stroke.
    let back = geometry(&[(20.0, 30.0), (20.0, 10.0), (0.0, 10.0)], Some(4.0));
    for point in [[10.5, 12.0], [20.5, 11.5], [21.75, 20.5]] {
        assert!((coverage(&back.edges, point) - at(point[0], point[1])).abs() < 1e-5);
    }
}

fn tiled(geometry: &PathGeometry, visible: [f32; 4]) -> (Vec<GpuPathTile>, Vec<[f32; 4]>) {
    tiled_with(geometry, visible, &mut TileScratch::default())
}

fn tiled_with(
    geometry: &PathGeometry,
    visible: [f32; 4],
    scratch: &mut TileScratch,
) -> (Vec<GpuPathTile>, Vec<[f32; 4]>) {
    let (mut tiles, mut edges) = (Vec::new(), Vec::new());
    geometry.push_tiles(
        Rgba::WHITE,
        [1.0; 2],
        visible,
        scratch,
        &mut tiles,
        &mut edges,
    );
    (tiles, edges)
}

/// Coverage of a pixel center as the shader takes it from a tile.
fn tile_coverage(tiles: &[GpuPathTile], edges: &[[f32; 4]], point: [f32; 2]) -> f32 {
    let Some(tile) = tiles.iter().find(|tile| {
        let [x, y, width, height] = tile.bounds;
        point[0] >= x && point[0] < x + width && point[1] >= y && point[1] < y + height
    }) else {
        return 0.0;
    };
    let row = ((point[1] - tile.top) as usize).min(TILE - 1);
    let [first, count] = tile.edges;
    let listed = &edges[first as usize..(first + count) as usize];
    let area = tile.backdrop[row] + signed_area(listed, point);
    area.abs().min(1.0)
}

#[test]
fn tiles_cover_what_the_whole_path_covers() {
    let chart: Vec<(f32, f32)> = (0..60)
        .map(|i| (i as f32 * 4.0 + 0.3, 100.0 + (i as f32 * 0.7).sin() * 40.0))
        .collect();
    let star: Vec<(f32, f32)> = (0..10)
        .map(|point| {
            let angle = point as f32 * std::f32::consts::PI / 5.0;
            let radius = if point % 2 == 0 { 70.0 } else { 30.0 };
            (100.0 + angle.sin() * radius, 90.0 - angle.cos() * radius)
        })
        .collect();
    let comb: Vec<(f32, f32)> = (0..6)
        .flat_map(|tooth| {
            let x = 10.0 + tooth as f32 * 30.0;
            [
                (x, 10.0),
                (x + 15.0, 10.0),
                (x + 15.0, 150.0),
                (x + 30.0, 150.0),
            ]
        })
        .chain([(190.0, 170.0), (10.0, 170.0)])
        .collect();
    for (name, points, stroke) in [
        ("chart", chart, Some(2.0)),
        ("star", star, None),
        ("comb", comb, None),
    ] {
        let path = geometry(&points, stroke);
        let (tiles, edges) = tiled(&path, [0.0, 0.0, 1000.0, 1000.0]);
        for y in 0..200 {
            for x in 0..250 {
                let point = [x as f32 + 0.5, y as f32 + 0.5];
                let whole = coverage(&path.edges, point);
                let tiled = tile_coverage(&tiles, &edges, point);
                assert!(
                    (whole - tiled).abs() < 1e-3,
                    "{name} at {point:?}: {whole} vs {tiled}"
                );
            }
        }
        // Each pixel tests far fewer edges than the path has.
        let most = tiles.iter().map(|tile| tile.edges[1]).max().unwrap_or(0);
        assert!(
            (most as usize) * 4 < path.edges.len(),
            "{name}: a tile lists {most} of {} edges",
            path.edges.len()
        );
    }
}

#[test]
fn tiles_inside_merge_and_only_visible_ones_are_made() {
    let square = geometry(
        &[(0.0, 0.0), (160.0, 0.0), (160.0, 160.0), (0.0, 160.0)],
        None,
    );
    let (tiles, _) = tiled(&square, [0.0, 0.0, 1000.0, 1000.0]);
    // Both sides lie on tile edges, so no tile is crossed: per band of 16
    // rows, one run of inside tiles, the right side in their backdrop.
    assert_eq!(tiles.len(), 10, "{tiles:#?}");
    assert!(tiles.iter().all(|tile| tile.edges[1] == 0));
    let (visible, _) = tiled(&square, [0.0, 0.0, 1000.0, 40.0]);
    assert_eq!(visible.len(), 3);
    // Moved off the tile edges, each band has the two crossed tiles too.
    let moved = geometry(
        &[(4.0, 0.0), (164.0, 0.0), (164.0, 160.0), (4.0, 160.0)],
        None,
    );
    let (tiles, _) = tiled(&moved, [0.0, 0.0, 1000.0, 1000.0]);
    assert_eq!(tiles.len(), 10 * 3);
}

#[test]
fn clipped_tile_bands_keep_edges_from_above_and_on_boundaries() {
    let path = geometry(
        &[
            (4.5, -48.0),
            (53.25, -48.0),
            (52.0, -16.0),
            (62.75, 0.0),
            (41.0, 16.0),
            (60.25, 32.0),
            (29.0, 64.0),
            (2.5, 32.0),
        ],
        None,
    );
    let visible = [9.0, -31.0, 59.0, 48.0];
    let (tiles, edges) = tiled(&path, visible);
    for y in -31..48 {
        for x in 9..59 {
            let point = [x as f32 + 0.5, y as f32 + 0.5];
            let whole = coverage(&path.edges, point);
            let tiled = tile_coverage(&tiles, &edges, point);
            assert!(
                (whole - tiled).abs() < 1e-3,
                "{point:?}: {whole} vs {tiled}"
            );
        }
    }
}

#[test]
fn unused_tiling_storage_expires_even_while_small_paths_draw() {
    let large = geometry(&[(1.0, 2.0), (160.0, 3.0), (4.0, 120.0)], None);
    let small = geometry(&[(1.0, 2.0), (10.0, 3.0), (4.0, 12.0)], None);
    let visible = [0.0, 0.0, 200.0, 200.0];
    let mut cache = PathTiles::default();
    cache.begin_frame();
    let (_, expected) = tiled_with(&large, visible, &mut cache.scratch);
    let capacity = cache.scratch.crossings.capacity();
    assert!(capacity > 0);

    for _ in 0..SCRATCH_IDLE_FRAMES {
        cache.begin_frame();
        tiled_with(&small, visible, &mut cache.scratch);
    }
    assert_eq!(cache.scratch.crossings.capacity(), capacity);
    tiled_with(&large, visible, &mut cache.scratch);
    cache.begin_frame();
    assert_eq!(cache.scratch.crossings.capacity(), capacity);

    for _ in 0..SCRATCH_IDLE_FRAMES {
        cache.begin_frame();
        tiled_with(&small, visible, &mut cache.scratch);
    }
    assert_eq!(cache.scratch.crossings.capacity(), 0);
    assert_eq!(tiled_with(&large, visible, &mut cache.scratch).1, expected);
}

#[test]
fn kept_tiles_match_new_ones_in_the_new_color() {
    let star: Vec<(f32, f32)> = (0..10)
        .map(|point| {
            let angle = point as f32 * std::f32::consts::PI / 5.0;
            let radius = if point % 2 == 0 { 70.0 } else { 30.0 };
            (100.0 + angle.sin() * radius, 90.0 - angle.cos() * radius)
        })
        .collect();
    let path = geometry(&star, None);
    let visible = [0.0, 0.0, 300.0, 300.0];
    let (fresh, fresh_edges) = tiled(&path, visible);
    let mut kept = PathTiles::default();
    let red = Rgba::new(1.0, 0.0, 0.0, 1.0);
    for frame in 0..3 {
        kept.begin_frame();
        // Something drawn first, so edge offsets must move.
        let (mut tiles, mut edges) = (Vec::new(), vec![[0.0; 4]; frame]);
        kept.push(&path, red, [1.0; 2], visible, &mut tiles, &mut edges);
        assert_eq!(tiles.len(), fresh.len());
        assert_eq!(&edges[frame..], &fresh_edges[..]);
        for (tile, new) in tiles.iter().zip(&fresh) {
            assert_eq!(tile.color, red.to_array());
            assert_eq!(tile.edges, [new.edges[0] + frame as u32, new.edges[1]]);
            assert_eq!((tile.bounds, tile.backdrop), (new.bounds, new.backdrop));
        }
    }
    // Unused for long enough, it is dropped.
    for _ in 0..=UNUSED_TILE_FRAMES {
        kept.begin_frame();
    }
    assert!(kept.entries.is_empty());
}

#[test]
fn coincident_fill_keeps_the_background_across_frames() {
    use super::super::{FrameData, FramePlanner, RendererResourceLimits, TextureUpload};
    use crate::core::geometry::{Bounds, Edges, Point, Size};
    use crate::core::style::Corners;
    use crate::renderer::{Primitive, Scene};
    use std::sync::Arc;

    struct NoImages;
    impl TextureUpload for NoImages {
        type Texture = ();
        fn upload(&self, _: Size, _: &[u8]) {
            unreachable!()
        }
    }

    let viewport = Size::new(80., 80.);
    let vertices: Arc<[PathVertex]> = Arc::from([PathVertex::new(5., 5.); 3]);
    for reuse in [true, false] {
        let mut planner = FramePlanner::<()>::new(&RendererResourceLimits::default());
        let mut frame = FrameData::default();
        for background in [Rgba::RED, Rgba::GREEN] {
            let mut scene = Scene::new();
            scene.insert(Primitive::Quad {
                bounds: Bounds::from_xywh(0., 0., 80., 80.),
                background,
                border_color: Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::ZERO,
            });
            scene.insert(Primitive::Path {
                vertices: if reuse {
                    vertices.clone()
                } else {
                    Arc::from(&vertices[..])
                },
                offset: Point::ZERO,
                color: Rgba::WHITE,
                stroke_width: None,
            });
            scene.finish();
            planner.begin_frame(None).unwrap();
            planner
                .build(&mut frame, &scene, (80, 80), viewport, None, &NoImages)
                .unwrap_or_else(|err| panic!("reuse={reuse}, background={background:?}: {err}"));
            assert_eq!(frame.plan.refs.len(), 1);
            assert_eq!(frame.quads.len(), 1);
            assert_eq!(frame.quads[0].background, background.to_array());
            assert!(frame.path_tiles.is_empty());
            assert!(frame.glyphs.is_empty());
        }
    }
}

#[test]
fn collapsed_fills_validate_the_projected_point() {
    let mut geometry = PathGeometry::default();
    for point in [
        PathVertex::new(f32::INFINITY, 5.),
        PathVertex::new(5., -f32::MAX),
    ] {
        let scale = [1., 2.];
        assert_eq!(
            geometry.set(&[point; 3], [0.; 2], None, scale),
            Err(RendererError::render_failed(
                "path primitive has a vertex that is not finite"
            ))
        );
        let valid = [PathVertex::new(5., 5.); 3];
        geometry.set(&valid, [0.; 2], None, scale).unwrap();
        assert!(geometry.edges.is_empty());
    }
}

#[test]
fn invalid_paths_fail_explicitly() {
    let mut geometry = PathGeometry::default();
    let point = [PathVertex::new(0.0, 0.0)];
    assert!(geometry.set(&point, [0.0; 2], None, [1.0; 2]).is_err());
    assert!(geometry.set(&point, [0.0; 2], Some(1.0), [1.0; 2]).is_err());
    let line = [PathVertex::new(0.0, 0.0), PathVertex::new(1.0, 1.0)];
    assert!(geometry.set(&line, [0.0; 2], Some(0.0), [1.0; 2]).is_err());
    let same = [PathVertex::new(1.0, 1.0), PathVertex::new(1.0, 1.0)];
    assert!(geometry.set(&same, [0.0; 2], Some(1.0), [1.0; 2]).is_err());
    let nan = [
        PathVertex::new(0.0, 0.0),
        PathVertex::new(f32::NAN, 1.0),
        PathVertex::new(1.0, 0.0),
    ];
    assert!(geometry.set(&nan, [0.0; 2], None, [1.0; 2]).is_err());
}

#[test]
fn tiles_cut_by_the_visible_area_keep_what_is_inside() {
    let star = |x: f32| -> Vec<(f32, f32)> {
        (0..10)
            .map(|point| {
                let angle = point as f32 * std::f32::consts::PI / 5.0;
                let radius = if point % 2 == 0 { 70.0 } else { 30.0 };
                (x + angle.sin() * radius, 90.0 - angle.cos() * radius)
            })
            .collect()
    };
    let square = vec![
        (-100.0, -100.0),
        (100.0, -100.0),
        (100.0, 100.0),
        (-100.0, 100.0),
    ];
    // Stars across the left side of the area, and a square around all of it,
    // whose edges are all outside.
    let mut cases: Vec<_> = [-90.0, -70.0, -33.3, -5.5, 6.0]
        .map(|x| (star(x), [0.0, 0.0, 1000.0, 1000.0]))
        .into();
    cases.push((square, [20.0, 10.0, 60.0, 40.0]));
    for (points, visible) in cases {
        let path = geometry(&points, None);
        let (tiles, edges) = tiled(&path, visible);
        for y in visible[1] as usize..200.min(visible[3] as usize) {
            for x in visible[0] as usize..120.min(visible[2] as usize) {
                let point = [x as f32 + 0.5, y as f32 + 0.5];
                let whole = coverage(&path.edges, point);
                let tiled = tile_coverage(&tiles, &edges, point);
                assert!(
                    (whole - tiled).abs() < 1e-3,
                    "{:?} at {point:?}: {whole} vs {tiled}",
                    points[0]
                );
            }
        }
    }
}

/// The shader adds signed edge areas in list order. A new band's edges
/// follow the ones from above, even when all enter and leave the same column.
#[test]
fn one_column_keeps_the_order_of_starting_and_continuing_edges() {
    let path = geometry(
        &[
            (3.25, 0.0),
            (4.5, 95.5),
            (8.5, 17.25),
            (12.5, 67.5),
            (12.0, 0.0),
        ],
        None,
    );
    let mut scratch = TileScratch::default();
    let mut check = |clip_top: f32, band: f32, indices: &[usize]| {
        let (tiles, edges) = tiled_with(&path, [0.0, clip_top, 16.0, 96.0], &mut scratch);
        let tile = tiles.iter().find(|tile| tile.top == band).unwrap();
        let [first, count] = tile.edges;
        let expected: Vec<_> = indices.iter().map(|&i| path.edges[i]).collect();
        assert_eq!(&edges[first as usize..(first + count) as usize], expected);
    };
    check(0.0, 0.0, &[0, 3]);
    check(0.0, 16.0, &[0, 3, 1, 2]);
    check(0.0, 80.0, &[0, 1]);
    // When clipped, all four start in the first visible band.
    check(17.5, 16.0, &[0, 1, 2, 3]);
}

#[test]
fn a_vertical_edge_rounding_to_a_column_boundary_only_leaves() {
    let x = f32::from_bits(1);
    let path = geometry(&[(x, 1.0), (x, 14.0), (106.5, 14.0), (106.5, 1.0)], None);
    let (tiles, edges) = tiled(&path, [-16.0, 0.0, 112.0, 16.0]);
    assert_eq!(edges, [path.edges[2]]);
    assert_eq!(tile_coverage(&tiles, &edges, [0.5, 8.5]), 1.0);
}

/// Tiling leaves nothing behind in its scratch: any path after any other, cut
/// on any side, gets the tiles it gets alone, and they cover what it covers.
#[test]
fn scratch_used_again_gives_the_same_tiles() {
    let mut state = 0x5eed_0388_u64;
    let mut random = |low: f32, high: f32| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        low + (state >> 40) as f32 / (1u64 << 24) as f32 * (high - low)
    };
    let mut scratch = TileScratch::default();
    for case in 0..300 {
        // Few edges over many bands, and many over a few.
        let count = if case % 2 == 0 { 3 } else { 40 };
        let (width, height) = (random(1.0, 260.0), random(1.0, 260.0));
        let snap = case % 3 == 0;
        let points: Vec<(f32, f32)> = (0..count)
            .map(|_| (random(-60.0, width), random(-60.0, height)))
            // On tile corners, where edges cross no column or row.
            .map(|(x, y)| match snap {
                true => ((x / 16.0).round() * 16.0, (y / 16.0).round() * 16.0),
                false => (x, y),
            })
            .collect();
        let path = geometry(&points, None);
        if path.edges.is_empty() {
            continue;
        }
        let (x, y) = (random(-40.0, 60.0), random(-40.0, 60.0));
        let visible = [x, y, x + random(70.0, 200.0), y + random(1.0, 200.0)].map(f32::round);
        let (fresh, fresh_edges) = tiled(&path, visible);
        let (tiles, edges) = tiled_with(&path, visible, &mut scratch);
        assert_eq!(
            bytemuck::cast_slice::<_, u8>(&tiles),
            bytemuck::cast_slice::<_, u8>(&fresh),
            "case {case}"
        );
        assert_eq!(edges, fresh_edges, "case {case}");
        for row in (visible[1] as i32..visible[3] as i32).step_by(3) {
            for column in (visible[0] as i32..visible[2] as i32).step_by(3) {
                let point = [column as f32 + 0.5, row as f32 + 0.5];
                let whole = coverage(&path.edges, point);
                let tiled = tile_coverage(&tiles, &edges, point);
                assert!(
                    (whole - tiled).abs() < 2e-3,
                    "case {case} at {point:?}: {whole} vs {tiled}"
                );
            }
        }
    }
}

/// A visible area starting at a tile's side and narrower than the tolerance
/// for its right side still has a column for the edges passing over it.
#[test]
fn a_sliver_at_a_tile_side_is_tiled() {
    let path = geometry(&[(0.0, 0.0), (100.0, 0.0), (0.0, 100.0)], None);
    let (tiles, edges) = tiled(&path, [16.0, 0.0, 16.0005, 90.0]);
    assert!(!tiles.is_empty());
    for tile in &tiles {
        assert_eq!(tile.bounds[0], 16.0);
        assert!(tile.bounds[2] > 0.0);
        let [first, count] = tile.edges;
        assert!((first + count) as usize <= edges.len());
    }
}

#[test]
fn fractional_stroke_join_keeps_the_area_of_both_rectangles_and_the_wedge() {
    // The inside corner overlaps. Its winding counts both rectangles until
    // coverage is clamped, even where only part of a pixel is inside.
    let mut points = [
        (-4.25, 16.625),
        (31.375, 16.625),
        (31.375, 16.625),
        (31.375, 83.125),
    ];
    let rectangles = [
        [-4.25, 15.375, 31.375, 17.875],
        [30.125, 16.625, 32.625, 83.125],
        [31.375, 15.375, 32.625, 16.625],
    ];
    for _ in 0..2 {
        let path = geometry(&points, Some(2.5));
        let (tiles, edges) = tiled(&path, [0.0, 0.0, 96.0, 96.0]);
        for y in 14..85 {
            for x in 0..35 {
                let (x, y) = (x as f32, y as f32);
                let point = [x + 0.5, y + 0.5];
                let expected = rectangles
                    .iter()
                    .map(|&[x0, y0, x1, y1]| {
                        ((x + 1.0).min(x1) - x.max(x0)).max(0.0)
                            * ((y + 1.0).min(y1) - y.max(y0)).max(0.0)
                    })
                    .sum::<f32>()
                    .min(1.0);
                assert_eq!(coverage(&path.edges, point), expected, "{point:?}");
                assert_eq!(tile_coverage(&tiles, &edges, point), expected, "{point:?}");
            }
        }
        points.reverse();
    }
}

#[test]
fn solid_runs_stop_at_column_boundaries_with_only_leaving_edges() {
    let path = geometry(
        &[
            (0.0, 0.0),
            (64.0, 0.0),
            (64.0, 16.0),
            (0.0, 16.0),
            (0.0, 0.0),
            (96.0, 0.0),
            (160.0, 0.0),
            (160.0, 16.0),
            (96.0, 16.0),
            (96.0, 0.0),
        ],
        None,
    );
    let (tiles, edges) = tiled(&path, [0.0, 0.0, 160.0, 16.0]);
    assert!(edges.is_empty());
    assert_eq!(tiles.len(), 2);
    assert_eq!(tiles[0].bounds, [96.0, 0.0, 64.0, 16.0]);
    assert_eq!(tiles[1].bounds, [0.0, 0.0, 64.0, 16.0]);
    assert!(tiles.iter().all(|tile| tile.backdrop == [1.0; TILE]));
}

#[test]
fn a_column_can_finish_a_long_edge_a_local_edge_and_a_boundary_together() {
    // The diagonal enters from the right. It and the short vertical edge
    // are listed in [80, 96); the edge at 80 only changes the backdrop.
    let path = geometry(
        &[
            (0.0, 0.0),
            (126.0, 0.0),
            (84.0, 4.25),
            (84.0, 9.75),
            (80.0, 9.75),
            (80.0, 16.0),
            (0.0, 16.0),
        ],
        None,
    );
    let (tiles, edges) = tiled(&path, [0.0, 0.0, 112.0, 16.0]);
    let column = tiles.iter().find(|t| t.bounds[0] == 80.0).unwrap();
    assert_eq!(column.edges[1], 2);
    assert_eq!(column.backdrop, [0.0; TILE]);
    let inside = tiles.last().unwrap();
    assert_eq!(inside.bounds, [0.0, 0.0, 80.0, 16.0]);
    assert_eq!(inside.backdrop, [1.0; TILE]);
    for y in 0..16 {
        for x in 0..112 {
            let point = [x as f32 + 0.5, y as f32 + 0.5];
            let actual = tile_coverage(&tiles, &edges, point);
            let expected = coverage(&path.edges, point);
            assert!((actual - expected).abs() < 1e-3, "{point:?}");
        }
    }
}

#[test]
fn a_bands_last_event_can_leave_without_entering_or_lie_beyond_the_clip() {
    // The top half reaches exactly to a tile side. The bottom half extends
    // beyond the visible area. Neither right edge crosses any visible tile.
    let path = geometry(
        &[
            (0.0, 0.0),
            (64.0, 0.0),
            (64.0, 32.0),
            (192.0, 32.0),
            (192.0, 64.0),
            (0.0, 64.0),
        ],
        None,
    );
    let (tiles, edges) = tiled(&path, [0.0, 0.0, 144.0, 64.0]);
    assert!(edges.is_empty());
    assert_eq!(tiles.len(), 4);
    for (row, tile) in tiles.iter().enumerate() {
        let width = if row < 2 { 64.0 } else { 144.0 };
        assert_eq!(tile.bounds, [0.0, row as f32 * 16.0, width, 16.0]);
        assert_eq!(tile.backdrop, [1.0; TILE]);
    }
}

#[test]
fn small_fractional_spans_survive_cancelling_windings() {
    // In path order the first two groups cancel before the thin rectangles.
    // In sweep order the thin rectangles lie between the opposite windings.
    // Exercise a whole row, a clipped band boundary and both partial ends.
    let height = 1.0 / 16384.0;
    for (top, row, turns) in [
        (1.0, 8.0, 1024),
        (-1.0, 0.0, 1024),
        (1.125, 1.0, 2048),
        (1.875, 1.0, 2048),
    ] {
        let mut points = Vec::new();
        for (right, start, end) in [
            (128.0, top, 15.0),
            (64.0, 15.0, top),
            (96.0, row, row + height),
        ] {
            for _ in 0..turns {
                points.extend([(0.0, start), (right, start), (right, end), (0.0, end)]);
            }
        }
        let path = geometry(&points, None);
        let (tiles, edges) = tiled(&path, [0.0, 0.0, 144.0, 16.0]);
        let point = [32.5, row + 0.5];
        let expected = height * turns as f32;
        assert_eq!(coverage(&path.edges, point), expected);
        assert_eq!(tile_coverage(&tiles, &edges, point), expected, "top={top}");
    }
}

#[test]
fn extreme_edges_outside_the_clip_do_not_enter_any_column() {
    let path = geometry(
        &[(-2e20, -2e20), (2e20, -2e20), (2e20, 2e20), (-2e20, 2e20)],
        None,
    );
    let (tiles, edges) = tiled(&path, [0.0, 0.0, 100.0, 100.0]);
    assert!(edges.is_empty());
    assert_eq!(tile_coverage(&tiles, &edges, [50.5, 50.5]), 1.0);
}

#[test]
fn stroke_width_projects_with_the_outline() {
    let mut path = PathGeometry::default();
    let line = [PathVertex::new(4., 6.), PathVertex::new(10., 6.)];
    path.set(&line, [0.; 2], Some(2.), [2., 1.]).unwrap();
    assert_eq!(path.bounds, [7., 4., 21., 8.]);
}

#[test]
fn matching_device_edges_still_need_the_vertical_scale_for_logical_tiles() {
    let path = geometry(&[(3., 5.), (19., 6.), (8., 13.)], None);
    let mut kept = PathTiles::default();
    for sy in [1., 1., 2., 2.] {
        kept.begin_frame();
        let mut tiles = Vec::new();
        kept.push(
            &path,
            Rgba::WHITE,
            [1., sy],
            [0., 0., 80., 80.],
            &mut tiles,
            &mut Vec::new(),
        );
        assert_eq!(tiles[0].bounds, [2., 4. / sy, 18., 10. / sy]);
    }
}

#[test]
fn the_last_column_lists_active_edges_before_new_edges() {
    // The left slope reaches the first column from its right. At -44 a
    // vertical edge enters that column, while the edge at -48 only leaves.
    let path = geometry(
        &[
            (-48.0, 3.0),
            (-16.0, 12.0),
            (48.0, 12.0),
            (80.0, 3.0),
            (-44.0, 3.0),
            (-44.0, 6.0),
            (-48.0, 6.0),
        ],
        None,
    );
    let mut scratch = TileScratch::default();
    let (tiles, edges) = tiled_with(&path, [-48.0, 0.0, 80.0, 16.0], &mut scratch);
    assert_eq!(tiles.len(), 5);
    assert_eq!(tiles[4].edges, [3, 2]);
    assert_eq!(edges, [2, 2, 0, 0, 4].map(|i| path.edges[i]));

    // Reuse the columns after trimming one from each end.
    let (tiles, edges) = tiled_with(&path, [-32.0, 0.0, 64.0, 16.0], &mut scratch);
    assert_eq!(tiles.len(), 3);
    assert_eq!(edges, [path.edges[2], path.edges[0]]);
    assert_eq!(tiles[1].bounds, [-16.0, 2.0, 64.0, 11.0]);
    assert_eq!(tiles[1].backdrop[4], -1.0);
}
