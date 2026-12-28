use super::*;
use crate::core::{color::Rgba, geometry::Edges, style::Corners};

fn edges(clip: Bounds) -> [u64; 4] {
    let rect = scissor_rect(Some(clip), [2.0; 2], Size::new(200.0, 100.0));
    [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
}

#[test]
fn full_pixel_coverage_redraws_the_entire_frame() {
    let size = Size::new(200., 100.);
    let viewport = Bounds::from_xywh(0., 0., 100., 50.);
    let clip = |x, y, w, h| partial_damage(Bounds::from_xywh(x, y, w, h), viewport, 2., size);
    assert_eq!(clip(0., 0., 100., 50.), None);
    assert_eq!(clip(0.125, 0.125, 99.75, 49.75), None);
    assert_eq!(clip(0., 0., 99.5, 50.).unwrap().width, 199);
    assert_eq!(clip(0., 0., 100., 49.5).unwrap().height, 99);
    assert_eq!(clip(0.5, 0., 99.5, 50.).unwrap().x, 1);
    assert_eq!(clip(0., 0., 0., 0.), Some(ScissorRect::default()));

    let all = Bounds::from_xywh(0., 0., 101., 51.);
    assert!(partial_damage(all, viewport, 2., Size::new(200.5, 100.)).is_some());
    assert!(partial_damage(all, viewport, 2., Size::ZERO).is_some());
    let point = Bounds::from_xywh(0.25, 0.25, 0., 0.);
    assert!(partial_damage(point, viewport, 1., Size::new(1., 1.)).is_some());
}

#[test]
fn viewport_damage_redraws_the_last_row_after_size_rounding() {
    let viewport = Bounds::from_xywh(0., 0., 80.49, 200.6);
    let target = Size::new(80., 201.);
    let scale = target.width / viewport.width();
    assert_eq!(damage_scissor(viewport, scale, target).height, 200);
    assert_eq!(partial_damage(viewport, viewport, scale, target), None);

    let region = |w, h| partial_damage(Bounds::from_xywh(0., 0., w, h), viewport, scale, target);
    // A tenth of a logical pixel still touches the final device row.
    assert_eq!(region(80.49, 200.5), None);
    assert_eq!(region(80.49, 199.59).unwrap().height, 200);
    let half = region(40., 200.6).unwrap();
    assert_eq!((half.width, half.height), (40, 201));
}

#[test]
fn partial_redraw_keeps_sprites_on_the_first_cleared_row() {
    // This stationary stripe covers pixel center 194.5 at the target's
    // vertical scale, but the width scale puts it above the damage.
    let mut scene = Scene::new();
    scene.insert(solid(Bounds::from_xywh(0., 193.35, 6., 0.8), Rgba::WHITE));
    let frame = plan(
        &scene,
        (80, 201),
        Size::new(80.49, 200.6),
        Some(Bounds::from_xywh(0., 195.6, 6., 5.)),
    );
    assert_eq!(frame.plan.refs.len(), 1);
    assert_eq!(frame.clip_edges[0], [0., 194., 6., 201.]);
    assert_eq!(frame.damage, Some(frame.scissors[0]));
}

fn solid(bounds: Bounds, background: Rgba) -> Primitive {
    Primitive::Quad {
        bounds,
        background,
        border_color: Rgba::TRANSPARENT,
        border_widths: Edges::ZERO,
        corner_radii: Corners::ZERO,
    }
}

fn plan(
    scene: &Scene,
    extent: (u64, u64),
    viewport: Size,
    damage: Option<Bounds>,
) -> FrameData<()> {
    struct TestUpload;
    impl TextureUpload for TestUpload {
        type Texture = ();
        fn upload(&self, size: Size, pixels: &[u8]) {
            assert_eq!(size, Size::new(1., 1.));
            assert_eq!(pixels, [255; 4]);
        }
    }

    let mut planner = FramePlanner::<()>::new(&RendererResourceLimits::default());
    let mut frame = FrameData::default();
    planner.begin_frame(None).unwrap();
    planner
        .build(&mut frame, scene, extent, viewport, damage, &TestUpload)
        .unwrap();
    frame
}

#[test]
fn rounded_clip_keeps_the_last_row_when_replaying_a_layer() {
    let clip = Bounds::from_xywh(0., 0.5, 20., 99.5);
    for (height, y) in [(200., 101.), (200.49, 102.)] {
        let viewport = Size::new(80., height);
        let change = Bounds::from_xywh(2., y, 8., 3.);
        let mut scene = Scene::new();
        scene.push_layer(clip);
        scene.insert(solid(Bounds::from_xywh(0., 98., 20., 5.), Rgba::WHITE));
        scene.pop_layer();
        scene.insert(solid(change, Rgba::TRANSPARENT));
        let mut target = RetainedFrame::default();
        target.drew(&scene, viewport, 1);

        scene.clear();
        scene.push_layer(clip);
        scene.replay(1..2, 0., 0.).unwrap();
        scene.pop_layer();
        scene.insert(solid(change, Rgba::RED));
        let damage = target.damage(true, &scene, viewport, 1);
        assert_eq!(damage, Some(Bounds::from_xywh(1., y - 1., 10., 5.)));
        let frame = plan(&scene, (80, 200), viewport, damage);
        assert_eq!(frame.plan.refs.len(), 2);
        assert_eq!(frame.clip_edges[1], [1., 100., 11., 101.]);
    }
}

#[test]
fn the_projected_bottom_is_visible_before_clamping_the_gpu_clip() {
    let viewport = Size::new(10.51, 800.);
    let mut scene = Scene::new();
    scene.insert(solid(Bounds::from_xywh(2., 790., 6., 5.), Rgba::WHITE));
    for damage in [None, Some(Bounds::from_xywh(0., 773., 10.51, 27.))] {
        let frame = plan(&scene, (11, 800), viewport, damage);
        assert_eq!(frame.plan.refs.len(), 1);
        assert_eq!(frame.clip_edges[0][3], 800.);
        assert_eq!(
            frame.scissors[0].height,
            if damage.is_some() { 27 } else { 800 }
        );
    }
}

#[test]
fn a_clip_past_the_left_or_top_ends_where_its_bounds_do() {
    let clip = Bounds::from_xywh;
    assert_eq!(edges(clip(-10.0, -5.0, 30.0, 25.0)), [0, 0, 40, 40]);
    assert_eq!(edges(clip(-30.0, 5.0, 20.0, 10.0))[2], 0, "all of it past");
    assert_eq!(edges(clip(10.0, 5.0, 30.0, 25.0)), [20, 10, 80, 60]);
    assert_eq!(edges(clip(90.0, 40.0, 30.0, 25.0)), [180, 80, 200, 100]);
}

#[test]
fn a_picture_or_image_can_reach_past_its_rounded_outer_clip() {
    use crate::renderer::Picture;
    let viewport = Size::new(80., 200.);
    let inner = Bounds::from_xywh(0., 0.5, 20., 100.25);
    let picture = Primitive::Picture {
        picture: Picture::new([
            Primitive::PushClip {
                bounds: inner,
                corner_radii: Corners::ZERO,
            },
            solid(Bounds::from_xywh(0., 98., 20., 5.), Rgba::WHITE),
            Primitive::PopClip,
        ]),
        offset: Default::default(),
    };
    let image = Primitive::Image {
        bounds: Bounds::from_xywh(0., 0.5, 20., 104.),
        source: ImageSource::Data {
            data: vec![255; 4],
            width: 1,
            height: 1,
        },
        fit: ImageFit::Fill,
        corner_radii: Corners::ZERO,
        opacity: 1.,
    };
    let change = Bounds::from_xywh(2., 101., 8., 3.);
    for child in [picture, image] {
        for (y, h) in [(0.375, 100.375), (0., 100.)] {
            let mut scene = Scene::new();
            scene.push_layer(Bounds::from_xywh(0., y, 20., h));
            scene.insert(child.clone());
            scene.pop_layer();
            scene.insert(solid(change, Rgba::TRANSPARENT));
            let mut target = RetainedFrame::default();
            target.drew(&scene, viewport, 1);
            scene.clear();
            scene.replay(0..3, 0., 0.).unwrap();
            scene.insert(solid(change, Rgba::RED));
            let damage = target.damage(true, &scene, viewport, 1);
            assert_eq!(damage, Some(Bounds::from_xywh(1., 100., 10., 5.)));
            let frame = plan(&scene, (80, 200), viewport, damage);
            assert_eq!(frame.scissors[1].height, 0);
            assert_eq!(frame.plan.items().len(), 2);
            assert_eq!(frame.clip_edges[2], [1., 100., 11., 101.]);
        }
    }
}

#[test]
fn a_rounded_clip_still_excludes_sprites_culled_on_a_full_redraw() {
    let mut scene = Scene::new();
    scene.insert(solid(Bounds::from_xywh(0., 401., 40., 8.), Rgba::RED));
    scene.push_layer(Bounds::from_xywh(0., 2., 40., 398.));
    scene.insert(solid(Bounds::from_xywh(0., 401.25, 40., 8.), Rgba::WHITE));
    scene.pop_layer();
    let viewport = Size::new(320., 800.);
    for damage in [None, Some(Bounds::from_xywh(0., 400., 41., 10.))] {
        let frame = plan(&scene, (80, 200), viewport, damage);
        assert_eq!(frame.scissors[1].y + frame.scissors[1].height, 101);
        assert_eq!(frame.plan.refs.len(), 1);
    }
}

#[test]
fn explicit_clips_and_simple_quads_use_the_drawable_height() {
    for width in [10.51, 11.49, 11.] {
        let viewport = Size::new(width, 800.);
        for (y, simple) in [(0., true), (788., true), (793., false)] {
            let mut scene = Scene::new();
            scene.push_layer(Bounds::from_xywh(0., y, width, 800. - y));
            scene.insert(solid(Bounds::from_xywh(0., 790., width, 5.), Rgba::WHITE));
            scene.pop_layer();
            let frame = plan(&scene, (11, 800), viewport, None);
            assert_eq!(frame.clip_edges[1], [0., y, 11., 800.]);
            assert_eq!(frame.plan.refs.len(), 1);
            assert!(matches!(
                frame.plan.draws.as_slice(),
                [Draw::Sprites { simple: drawn, .. }] if *drawn == simple
            ));
        }
    }
}

#[test]
fn a_fractionally_scaled_quad_does_not_skip_its_last_clipped_row() {
    let viewport = Size::new(80., 200.);
    let mut scene = Scene::new();
    scene.push_layer(Bounds::from_xywh(0., 0., 20., 170.));
    scene.insert(solid(Bounds::from_xywh(0., 155., 20., 15.), Rgba::WHITE));
    scene.pop_layer();
    let change = Bounds::from_xywh(2., 165., 8., 4.);
    scene.insert(solid(change, Rgba::TRANSPARENT));
    let mut target = RetainedFrame::default();
    target.drew(&scene, viewport, 1);
    scene.clear();
    scene.replay(0..3, 0., 0.).unwrap();
    scene.insert(solid(change, Rgba::RED));
    let damage = target.damage(true, &scene, viewport, 1);
    assert_eq!(damage, Some(Bounds::from_xywh(1., 164., 10., 6.)));
    for damage in [None, damage] {
        let frame = plan(&scene, (80, 201), viewport, damage);
        assert_eq!(frame.clip_edges[1][3], 171.);
        assert_eq!(frame.plan.refs.len(), 2);
        assert_eq!(frame.quads[0].gradient_params[2], 0.);
        assert!(matches!(
            frame.plan.draws[0],
            Draw::Sprites { simple: false, .. }
        ));
    }
}

#[test]
fn a_cover_image_keeps_the_last_rounded_row_when_replayed() {
    let viewport = Size::new(960., 801.75);
    let mut scene = Scene::new();
    scene.insert(Primitive::Image {
        bounds: Bounds::from_xywh(0., 2., 800., 698.),
        source: ImageSource::Data {
            data: vec![255; 4],
            width: 1,
            height: 1,
        },
        fit: ImageFit::Cover,
        corner_radii: Corners::ZERO,
        opacity: 1.,
    });
    let change = Bounds::from_xywh(8., 705., 20., 8.);
    scene.insert(solid(change, Rgba::TRANSPARENT));
    let mut target = RetainedFrame::default();
    target.drew(&scene, viewport, 1);

    scene.clear();
    scene.replay(0..1, 0., 0.).unwrap();
    scene.insert(solid(change, Rgba::RED));
    let damage = target.damage(true, &scene, viewport, 1);
    assert_eq!(damage, Some(Bounds::from_xywh(7., 704., 22., 10.)));
    let frame = plan(&scene, (240, 200), viewport, damage);
    assert_eq!(frame.images.len(), 1);
    assert_eq!(
        frame.clip_edges[frame.images[0].clip as usize],
        [1., 175., 8., 176.]
    );
    assert_eq!(frame.plan.items().len(), 2);
}

struct NoImages;
impl TextureUpload for NoImages {
    type Texture = ();
    fn upload(&self, _: Size, _: &[u8]) {
        unreachable!()
    }
}

#[test]
fn a_reused_clip_stack_starts_each_frame_without_a_clip() {
    let mut planner = FramePlanner::<()>::new(&RendererResourceLimits::default());
    let mut frame = FrameData::default();
    let viewport = Size::new(80., 80.);
    let mut scene = Scene::new();
    // Leave the first scene inside a deep layer. The next scene is independent.
    for depth in [16, 0] {
        scene.clear();
        for _ in 0..depth {
            scene.push_layer(Bounds::from_xywh(0., 0., 10., 10.));
        }
        scene.insert(solid(Bounds::from_xywh(40., 40., 5., 5.), Rgba::RED));
        planner.begin_frame(None).unwrap();
        planner
            .build(&mut frame, &scene, (80, 80), viewport, None, &NoImages)
            .unwrap();
        assert_eq!(frame.plan.refs.len(), usize::from(depth == 0));
        assert!(frame.clip_stack.capacity() >= 16);
    }
}

#[test]
fn path_tiles_and_cached_sprites_follow_the_target_height() {
    use crate::core::{color::Rgba, geometry::Point};
    use crate::renderer::PathVertex;
    let mut scene = Scene::new();
    scene.insert(Primitive::Path {
        vertices: Arc::from([
            PathVertex::new(2., 193.),
            PathVertex::new(78., 194.),
            PathVertex::new(40., 199.),
        ]),
        offset: Point::ZERO,
        color: Rgba::WHITE,
        stroke_width: None,
    });
    scene.finish();
    let mut planner = FramePlanner::<()>::new(&RendererResourceLimits::default());
    let mut frame = FrameData::default();
    // Same Arc, width scale and device extent, opposite height rounding.
    for height in [201.49, 200.51, 201.] {
        let sy = 201. / height;
        for pass in 0..3 {
            planner.begin_frame(None).unwrap();
            planner
                .build(
                    &mut frame,
                    &scene,
                    (80, 201),
                    Size::new(80., height),
                    None,
                    &NoImages,
                )
                .unwrap();
            if pass == 0 {
                assert!(frame.path_edges.contains(&[2., 193. * sy, 78., 194. * sy]));
            } else {
                let top = (193. * sy - 1.).floor();
                let bottom = (199. * sy + 1.).ceil();
                assert_eq!(frame.glyphs.len(), 1);
                assert_eq!(
                    frame.glyphs[0].bounds,
                    [1., top / sy, 78., (bottom - top) / sy]
                );
            }
        }
    }
}

#[test]
fn oversized_layers_clip_to_the_drawable_after_rounding_the_origin() {
    for (clip, expected) in [
        (
            Bounds::from_xywh(0., 0.5, 40., f32::MAX),
            [0., 1., 40., 201.],
        ),
        (Bounds::from_xywh(1., 0., f32::MAX, 60.), [1., 0., 80., 60.]),
    ] {
        let mut scene = Scene::new();
        scene.push_layer(clip);
        scene.insert(solid(Bounds::from_xywh(2., 10., 10., 10.), Rgba::WHITE));
        scene.pop_layer();
        let frame = plan(&scene, (80, 201), Size::new(80.49, 200.6), None);
        assert_eq!(frame.plan.refs.len(), 1);
        assert_eq!(frame.clip_edges[1], expected);
    }
}

#[test]
fn a_path_in_a_picture_reaches_the_rounded_clip_edge() {
    use crate::renderer::{PathVertex, Picture};

    let clip = Bounds::from_xywh(0., 2., 40., 398.);
    let path = Primitive::Path {
        vertices: Arc::from([
            PathVertex::new(8., 401.25),
            PathVertex::new(32., 401.25),
            PathVertex::new(8., 409.25),
        ]),
        color: Rgba::WHITE,
        offset: Default::default(),
        stroke_width: None,
    };
    // The path reaches row 100 when the clip rounds to [1, 101), even
    // inside a parent whose own scissor ends just before that row.
    for (outer, picture) in [
        (clip, Picture::new([path.clone()])),
        (
            Bounds::from_xywh(0., 0., 40., 400.),
            Picture::new([
                Primitive::PushClip {
                    bounds: clip,
                    corner_radii: Corners::ZERO,
                },
                path,
                Primitive::PopClip,
            ]),
        ),
    ] {
        let mut scene = Scene::new();
        scene.push_layer(outer);
        scene.insert(Primitive::Picture {
            picture,
            offset: Default::default(),
        });
        scene.pop_layer();
        for damage in [None, Some(Bounds::from_xywh(8., 400., 24., 4.))] {
            let frame = plan(&scene, (80, 200), Size::new(320., 800.), damage);
            let items = frame.plan.items();
            assert_eq!(items.len(), 1);
            assert_eq!(frame.clip_edges[items[0].clip as usize][3], 101.);
        }
    }
}

#[test]
fn a_child_clip_can_round_up_when_its_parent_rounds_to_zero() {
    use crate::renderer::Picture;

    // Adding 0.49999 to 512 rounds to 512.5. A child can also gain a
    // pixel at the top when its origin moves before clipping to zero.
    for (top, height, child, count) in [
        (512., 0.49999, 512., 1),
        (-0.12500003, 0.625, -0.125, 1),
        (512., 0.4999, 512., 0),
        (512., 0., 512., 0),
        (512., -1., 512., 0),
    ] {
        let bounds = Bounds::from_xywh(0., child, 40., 2.);
        let mut scene = Scene::new();
        scene.push_layer(Bounds::from_xywh(0., top, 40., height));
        scene.insert(Primitive::Picture {
            picture: Picture::new([
                Primitive::PushClip {
                    bounds,
                    corner_radii: Corners::ZERO,
                },
                solid(bounds, Rgba::WHITE),
                Primitive::PopClip,
            ]),
            offset: Default::default(),
        });
        let image = |source| Primitive::Image {
            bounds,
            source,
            fit: ImageFit::Fill,
            corner_radii: Corners::ZERO,
            opacity: 1.,
        };
        scene.insert(image(ImageSource::Data {
            data: vec![255; 4],
            width: 1,
            height: 1,
        }));
        // External textures and their fallback use only the empty parent.
        scene.insert(image(ImageSource::Texture(7)));
        scene.pop_layer();
        for damage in [None, Some(bounds)] {
            let frame = plan(&scene, (80, 800), Size::new(80., 800.), damage);
            assert_eq!(frame.scissors[1].height, 0);
            assert_eq!(frame.plan.items().len(), 2 * count);
            assert_eq!(frame.images.len(), count);
            assert_eq!(frame.quads.len(), count);
        }
    }
}
