//! Frames of paths tiled ahead against the same frames built path by path.

use super::*;
use crate::core::color::Rgba;
use crate::core::geometry::{Bounds, Edges, Point};
use crate::core::style::Corners;
use crate::renderer::{PathVertex, Picture, Scene};
use std::sync::Arc;

struct NoTextures;

impl TextureUpload for NoTextures {
    type Texture = ();

    fn upload(&self, _: Size, _: &[u8]) {}
}

const EXTENT: (u64, u64) = (1600, 1200);

fn viewport() -> Size {
    Size::new(800.0, 600.0)
}

/// A renderer's planner and frame, one that may tile ahead and one that never does.
struct Pair {
    ahead: (FramePlanner<()>, FrameData<()>),
    plain: (FramePlanner<()>, FrameData<()>),
    extent: (u64, u64),
}

impl Pair {
    fn new() -> Self {
        let side = || {
            let planner = FramePlanner::new(&RendererResourceLimits::default());
            (planner, FrameData::default())
        };
        Self {
            ahead: side(),
            plain: side(),
            extent: EXTENT,
        }
    }

    /// Builds `scene` both ways, and checks that they plan and keep the same.
    /// Returns the error, and how many paths were placed as tiled ahead.
    fn build(&mut self, scene: &Scene, damage: Option<Bounds>) -> (Option<String>, usize) {
        let extent = self.extent;
        let before = self.ahead.0.path_ahead.placed;
        self.plain.0.path_ahead.paused = u32::MAX;
        let [ahead, plain] = [&mut self.ahead, &mut self.plain].map(|(planner, frame)| {
            planner.begin_frame(None).unwrap();
            let built = planner.build(frame, scene, extent, viewport(), damage, &NoTextures);
            built.err().map(|err| err.to_string())
        });
        assert_eq!(ahead, plain);
        let ((a, ahead_frame), (b, plain_frame)) = (&self.ahead, &self.plain);
        assert_eq!(b.path_ahead.placed, 0);
        assert_eq!(a.path_sprites.noted(), b.path_sprites.noted());
        assert_eq!(a.path_tiles.noted(), b.path_tiles.noted());
        assert_eq!(a.path_cache.noted(), b.path_cache.noted());
        let bytes = |frame: &FrameData<()>| -> [Vec<u8>; 3] {
            [
                bytemuck::cast_slice(&frame.path_tiles).to_vec(),
                bytemuck::cast_slice(&frame.path_edges).to_vec(),
                bytemuck::cast_slice(&frame.quads).to_vec(),
            ]
        };
        assert!(bytes(ahead_frame) == bytes(plain_frame));
        let items = |frame: &FrameData<()>| format!("{:?}", frame.plan.items());
        assert_eq!(items(ahead_frame), items(plain_frame));
        assert_eq!(ahead_frame.plan.refs, plain_frame.plan.refs);
        assert_eq!(ahead_frame.plan.draws, plain_frame.plan.draws);
        (ahead, a.path_ahead.placed - before)
    }
}

/// A bumpy ring of `count` vertices, its own storage each time.
fn ring(seed: usize, count: usize) -> Arc<[PathVertex]> {
    let radius = 20.0 + (seed % 37) as f32 * 5.0;
    let center = ((seed * 131 % 790) as f32, (seed * 71 % 590) as f32);
    (0..count)
        .map(|at| {
            let turn = at as f32 / count as f32 * std::f32::consts::TAU;
            let radius = radius * (1.0 + 0.2 * (turn * 9.0 + seed as f32).sin());
            PathVertex::new(
                center.0 + radius * turn.cos(),
                center.1 + radius * turn.sin(),
            )
        })
        .collect()
}

fn path(vertices: Arc<[PathVertex]>, stroke_width: Option<f32>) -> Primitive {
    Primitive::Path {
        vertices,
        offset: Point::new(0.0, 0.0),
        color: Rgba::new(0.2, 0.5, 0.7, 0.8),
        stroke_width,
    }
}

fn quad(at: usize) -> Primitive {
    Primitive::Quad {
        bounds: Bounds::from_xywh((at * 53 % 700) as f32, (at * 97 % 500) as f32, 60.0, 40.0),
        background: Rgba::new(0.9, 0.1, 0.1, 0.5),
        border_color: Rgba::TRANSPARENT,
        border_widths: Edges::ZERO,
        corner_radii: Corners::all(3.0),
    }
}

/// Fills, strokes, quads between them, and paths out of view.
fn mixed(seed: usize) -> Vec<Primitive> {
    let mut primitives = Vec::new();
    for at in 0..90 {
        let vertices = ring(seed + at, 150 + at % 7 * 40);
        primitives.push(path(
            vertices,
            (at % 3 == 1).then_some(1.5 + at as f32 * 0.1),
        ));
        if at % 4 == 0 {
            primitives.push(quad(at));
        }
        if at % 11 == 0 {
            let far = ring(seed + at, 60);
            let far = far
                .iter()
                .map(|v| PathVertex::new(v.position[0] + 5000.0, v.position[1]));
            primitives.push(path(far.collect(), None));
        }
    }
    primitives
}

fn scene(primitives: impl IntoIterator<Item = Primitive>) -> Scene {
    let mut scene = Scene::new();
    primitives
        .into_iter()
        .for_each(|primitive| scene.insert(primitive));
    scene
}

/// Whether this machine lets the look-ahead start threads.
fn threaded() -> bool {
    threads() > 1
}

#[test]
fn new_paths_every_frame_plan_the_same_frames() {
    let mut pair = Pair::new();
    for frame in 0..6 {
        let (error, placed) = pair.build(&scene(mixed(frame * 1000)), None);
        assert_eq!(error, None);
        assert!(!threaded() || placed >= 80, "{placed} in frame {frame}");
    }
}

#[test]
fn paths_coming_back_are_kept_as_before() {
    let mut pair = Pair::new();
    // The same storage, which the second frame finds, then the third draws kept.
    let same = scene(mixed(7));
    assert!(!threaded() || pair.build(&same, None).1 != 0);
    for _ in 0..3 {
        assert_eq!(pair.build(&same, None), (None, 0));
    }
    // The same shapes in new storage: new once more, then known by their edges.
    assert_eq!(pair.build(&scene(mixed(7)), None).0, None);
    for _ in 0..4 {
        assert_eq!(pair.build(&scene(mixed(7)), None), (None, 0));
    }
    // Many discarded results stop the look-ahead for a while.
    assert!(!threaded() || pair.ahead.0.path_ahead.paused != 0);
}

#[test]
fn a_path_drawn_twice_in_a_batch_is_noted_once() {
    let mut pair = Pair::new();
    for frame in 0..3 {
        let mut primitives = mixed(frame * 500);
        let twice: Vec<_> = primitives.iter().step_by(5).cloned().collect();
        primitives.extend(twice);
        assert_eq!(pair.build(&scene(primitives), None).0, None);
    }
}

#[test]
fn clips_and_partial_frames_match() {
    let mut pair = Pair::new();
    for frame in 0..4 {
        let mut scene = Scene::new();
        let insert = |scene: &mut Scene, seed: usize| {
            mixed(seed)
                .into_iter()
                .for_each(|primitive| scene.insert(primitive));
        };
        insert(&mut scene, frame * 4000);
        scene.push_layer(Bounds::from_xywh(100.3, 50.7, 320.0, 240.0));
        insert(&mut scene, frame * 4000 + 1000);
        scene.push_layer(Bounds::from_xywh(200.0, 90.0, 500.0, 77.7));
        insert(&mut scene, frame * 4000 + 2000);
        scene.pop_layer();
        scene.pop_layer();
        insert(&mut scene, frame * 4000 + 3000);
        let damage = (frame % 2 == 1).then(|| Bounds::from_xywh(90.0, 30.0, 300.0, 260.0));
        let (error, placed) = pair.build(&scene, damage);
        assert_eq!(error, None);
        assert!(!threaded() || placed != 0);
    }
}

#[test]
fn unequal_scales_of_the_axes_match() {
    // A drawable whose height rounds to another scale than its width.
    for extent in [(1600, 1201), (1600, 900)] {
        let mut pair = Pair::new();
        pair.extent = extent;
        for frame in 0..4 {
            let mut scene = scene(mixed(frame * 1000));
            scene.push_layer(Bounds::from_xywh(60.3, 40.7, 500.4, 333.3));
            for primitive in mixed(frame * 1000 + 500) {
                scene.insert(primitive);
            }
            scene.pop_layer();
            let damage = (frame % 2 == 1).then(|| Bounds::from_xywh(90.0, 30.0, 300.0, 260.0));
            let (error, placed) = pair.build(&scene, damage);
            assert_eq!(error, None);
            assert!(!threaded() || placed != 0);
        }
    }
}

#[test]
fn pictures_among_new_paths_match() {
    let mut pair = Pair::new();
    let picture = Picture::new(mixed(90_000));
    for frame in 0..4 {
        let mut primitives = mixed(frame * 1000);
        primitives.push(Primitive::Picture {
            picture: picture.clone(),
            offset: Point::new(3.0, 4.0),
        });
        primitives.extend(mixed(frame * 1000 + 500));
        let (error, placed) = pair.build(&scene(primitives), None);
        assert_eq!(error, None);
        assert!(!threaded() || placed >= 160);
    }
}

#[test]
fn the_first_invalid_path_in_view_fails_the_frame() {
    let mut pair = Pair::new();
    let line = || ring(3, 2);
    // Out of view: never looked at.
    let far: Arc<[PathVertex]> = [PathVertex::new(9000.0, 9000.0)].into();
    let mut primitives = mixed(0);
    primitives.insert(20, path(far.clone(), None));
    assert_eq!(pair.build(&scene(primitives.clone()), None).0, None);

    let mut primitives = mixed(1000);
    primitives.insert(20, path(far, None));
    primitives.insert(50, path(line(), Some(-1.0)));
    primitives.insert(90, path(line(), None));
    let (error, _) = pair.build(&scene(primitives.clone()), None);
    assert!(error.expect("two invalid paths").contains("stroke width"));
    // The same paths again, now without the first invalid one, then without any.
    primitives.remove(50);
    let (error, _) = pair.build(&scene(primitives.clone()), None);
    assert!(error.expect("an invalid path").contains("three vertices"));
    primitives.remove(89);
    for _ in 0..3 {
        assert_eq!(pair.build(&scene(primitives.clone()), None).0, None);
    }
    let (error, placed) = pair.build(&scene(mixed(2000)), None);
    assert_eq!(error, None);
    assert!(!threaded() || placed != 0);
}

#[test]
fn fills_of_one_point_are_left_out_as_before() {
    let mut pair = Pair::new();
    for frame in 0..3 {
        let mut primitives = mixed(frame * 1000);
        for at in [20, 50, 90] {
            let point = PathVertex::new(at as f32, 5.0);
            primitives.insert(at, path(Arc::from([point; 3]), None));
        }
        let (error, placed) = pair.build(&scene(primitives), None);
        assert_eq!(error, None);
        assert!(!threaded() || placed >= 80, "{placed} in frame {frame}");
    }
    // One that is not finite still fails at its turn.
    let mut primitives = mixed(9000);
    let point = PathVertex::new(f32::INFINITY, 5.0);
    primitives.insert(50, path(Arc::from([point; 3]), None));
    let (error, _) = pair.build(&scene(primitives), None);
    assert!(error.expect("an invalid path").contains("not finite"));
}

#[test]
fn paths_of_a_lost_chunk_are_built_at_their_turn() {
    let mut pair = Pair::new();
    for (frame, lose) in [0, 1, 4, 9].into_iter().enumerate() {
        pair.ahead.0.path_ahead.lose = Some(lose);
        let (error, placed) = pair.build(&scene(mixed(frame * 1000)), None);
        assert_eq!(error, None);
        assert!(!threaded() || (20..90).contains(&placed), "{placed}");
    }
}

#[test]
fn few_vertices_start_no_threads() {
    let mut pair = Pair::new();
    let few = (0..60).map(|at| path(ring(at, 100), None));
    assert_eq!(pair.build(&scene(few), None), (None, 0));
    assert!(pair.ahead.0.path_ahead.workers.len() <= 1);
}

#[test]
fn buffers_are_few_and_given_back_when_unused() {
    let mut pair = Pair::new();
    pair.build(&scene((0..4).flat_map(|at| mixed(at * 1000))), None);
    let outputs = pair.ahead.0.path_ahead.outputs.len();
    assert!(
        !threaded() || (1..=MOST_AHEAD).contains(&outputs),
        "{outputs}"
    );
    for _ in 0..4 {
        pair.build(&Scene::new(), None);
    }
    assert!(pair.ahead.0.path_ahead.outputs.is_empty());
    assert!(pair.ahead.0.path_ahead.workers.is_empty());
}
