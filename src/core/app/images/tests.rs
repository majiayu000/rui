use super::*;
use crate::core::geometry::{Bounds, Size};
use crate::core::view::{View, ViewContext};
use crate::elements::{Div, Element, ImageSource, ImageState, div, text};
use crate::renderer::{Primitive, Reach};
use crate::testing::mount_view;
use std::io::Cursor;

/// A `width` by `height` PNG, every pixel different.
fn png(width: u32, height: u32) -> Vec<u8> {
    let pixels = (0..width * height)
        .flat_map(|index| [(index * 37) as u8, (index * 11) as u8, 0x80, 0xff])
        .collect();
    let image = image::RgbaImage::from_raw(width, height, pixels).expect("pixels fit");
    let mut bytes = Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode png");
    bytes.into_inner()
}

/// An image next to a label, so a frame can show what was painted again.
struct Gallery {
    asset: ImageAsset,
}

impl View for Gallery {
    type Element = Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Div {
        div()
            .flex_row()
            .child(text("caption"))
            .child(cx.image(self.asset.clone()).size(Size::new(40.0, 30.0)))
    }
}

fn images(scene: &crate::renderer::Scene) -> Vec<(Bounds, ImageSource)> {
    scene
        .primitives()
        .iter()
        .filter_map(|primitive| match primitive {
            Primitive::Image { bounds, source, .. } => Some((*bounds, source.clone())),
            _ => None,
        })
        .collect()
}

fn texts(scene: &crate::renderer::Scene) -> Vec<String> {
    scene
        .primitives()
        .iter()
        .filter_map(|primitive| match primitive {
            Primitive::Text { content, .. } => Some(content.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn an_image_shows_its_placeholder_until_decoded_then_only_it_is_painted_again() {
    let bytes: Arc<[u8]> = png(6, 4).into();
    let viewport = Size::new(200.0, 60.0);
    let mut session = mount_view(
        viewport,
        Gallery {
            asset: ImageAsset::Bytes(bytes),
        },
    )
    .expect("mount view");
    session.frame().expect("first frame");
    assert!(images(session.scene()).is_empty(), "nothing to draw yet");
    assert_eq!(session.app_context().image_bytes(), 0);

    // Decoding runs on the background executor, inline in a headless app.
    session.run_until_parked();
    session.frame().expect("frame after the decode");
    let drawn = images(session.scene());
    let [(bounds, ImageSource::Decoded(image))] = drawn.as_slice() else {
        panic!("expected one decoded image, got {drawn:?}");
    };
    assert_eq!((image.width(), image.height()), (6, 4));
    assert_eq!(session.app_context().image_bytes(), 6 * 4 * 4);
    // The caption was replayed; only the image and its placeholder changed.
    let Reach::Within(damage) =
        session
            .scene()
            .damage(Bounds::from_xywh(0.0, 0.0, viewport.width, viewport.height))
    else {
        panic!("damage is not bounded");
    };
    assert!(
        damage.x() >= bounds.x() - 1.0 && damage.width() <= bounds.width() + 2.0,
        "damage {damage:?} reaches past the image at {bounds:?}"
    );
    assert!(
        session.scene().replayed_len() > 0,
        "the caption was not replayed"
    );

    // Built again, it is the same image and nothing is painted again.
    session.app_context_mut().request_rebuild();
    session.frame().expect("rebuilt frame");
    assert_eq!(
        session
            .scene()
            .damage(Bounds::from_xywh(0.0, 0.0, viewport.width, viewport.height)),
        Reach::Nothing
    );
}

#[test]
fn a_failed_image_says_why() {
    for (asset, expected) in [
        (
            ImageAsset::Path("/no/such/image.png".into()),
            "failed to load image /no/such/image.png",
        ),
        (
            ImageAsset::Static(b"not an image"),
            "failed to decode 12 image bytes",
        ),
    ] {
        let mut session = mount_view(Size::new(200.0, 60.0), Gallery { asset }).expect("mount");
        session.frame().expect("first frame");
        session.run_until_parked();
        session.frame().expect("frame after the load");
        let shown = texts(session.scene());
        assert!(
            shown.iter().any(|text| text.starts_with(expected)),
            "{expected:?} not in {shown:?}"
        );
        assert!(images(session.scene()).is_empty());
    }
}

#[test]
fn an_alt_text_replaces_the_error() {
    let mut app = AppContext::new();
    app.image(ImageAsset::Static(b"broken"));
    app.run_until_parked();
    let failed = app.image(ImageAsset::Static(b"broken"));
    assert_eq!(failed.state(), ImageState::Error);
    assert!(failed.error().is_some_and(|error| error.contains("decode")));
}

#[test]
fn one_asset_is_decoded_once() {
    let bytes: Arc<[u8]> = png(3, 3).into();
    let mut app = AppContext::new();
    let first = app.image(ImageAsset::Bytes(Arc::clone(&bytes)));
    let second = app.image(ImageAsset::Bytes(Arc::clone(&bytes)));
    assert_eq!(
        (first.state(), second.state()),
        (ImageState::Loading, ImageState::Loading)
    );
    app.run_until_parked();
    let a = app.image(ImageAsset::Bytes(Arc::clone(&bytes)));
    let b = app.image(ImageAsset::Bytes(bytes));
    assert_eq!(a.state(), ImageState::Loaded);
    assert!(a.same_props(&b), "both show the same decoded image");
    assert_eq!(app.image_bytes(), 3 * 3 * 4);
}

#[test]
fn the_budget_drops_the_least_recently_built_image_nothing_shows() {
    let assets: Vec<ImageAsset> = (1..=3)
        .map(|size| ImageAsset::Bytes(png(size * 4, 4).into()))
        .collect();
    let mut app = AppContext::new();
    for asset in &assets {
        app.image(asset.clone());
    }
    app.run_until_parked();
    let all = (16 + 32 + 48) * 4;
    assert_eq!(
        app.image_bytes(),
        all,
        "nothing evicts what was never built"
    );

    // Built once each, then only the first is still shown.
    let shown = app.image(assets[0].clone());
    for asset in &assets[1..] {
        drop(app.image(asset.clone()));
    }
    app.set_image_budget(16 * 4 + 48 * 4);
    // The second was built before the third, so it goes first.
    assert_eq!(app.image_bytes(), 16 * 4 + 48 * 4);
    app.set_image_budget(0);
    assert_eq!(app.image_bytes(), 16 * 4, "the shown image stays");
    drop(shown);
    app.set_image_budget(0);
    assert_eq!(app.image_bytes(), 0);
    // Dropped, it loads again.
    assert_eq!(app.image(assets[0].clone()).state(), ImageState::Loading);
}

#[test]
fn leaving_a_loading_image_does_not_pin_its_result_before_the_first_build() {
    for zero_before_decode in [true, false] {
        let asset = ImageAsset::Bytes(png(6, 4).into());
        let show = std::cell::Cell::new(true);
        let mut session = crate::testing::mount(Size::new(200.0, 60.0), |cx| {
            if show.get() {
                div().child(cx.image(asset.clone()))
            } else {
                div().child(text("empty page"))
            }
        })
        .expect("mount");
        if zero_before_decode {
            session.app_context_mut().set_image_budget(0);
        }
        show.set(false);
        session.app_context_mut().request_rebuild();
        session.frame().expect("switch before the decode");
        assert_eq!(session.app_context().image_bytes(), 0);
        session.run_until_parked();
        if !zero_before_decode {
            assert_eq!(session.app_context().image_bytes(), 96);
            session.app_context_mut().set_image_budget(0);
        }
        assert_eq!(session.app_context().image_bytes(), 0);
        assert_eq!(
            session.app_context_mut().image(asset.clone()).state(),
            ImageState::Loading
        );
    }
}

#[test]
fn a_zero_budget_keeps_pending_requests_outside_a_render() {
    let mut app = AppContext::new();
    app.set_image_budget(0);
    let asset = ImageAsset::Bytes(png(6, 4).into());
    assert_eq!(app.image(asset.clone()).state(), ImageState::Loading);
    app.run_until_parked();
    let a = app.image(asset.clone());
    let b = app.image(asset);
    assert_eq!(a.state(), ImageState::Loaded);
    assert!(a.same_props(&b));
}

#[test]
fn a_pending_image_requested_by_an_inactive_window_survives_until_it_builds() {
    let mut app = crate::testing::headless_app();
    app.app_context_mut().set_image_budget(0);
    let asset = ImageAsset::Bytes(png(6, 4).into());
    let other = ImageAsset::Bytes(png(7, 4).into());
    let first = app
        .open_window(
            crate::core::WindowOptions::new().size(200.0, 60.0),
            move |cx| {
                div()
                    .flex_row()
                    .child(cx.image(asset.clone()).size(Size::new(40.0, 30.0)))
                    .child(cx.image(other.clone()).size(Size::new(40.0, 30.0)))
            },
        )
        .expect("open the gallery");
    let second = app
        .open_window(crate::core::WindowOptions::new().size(200.0, 60.0), |_| {
            div()
        })
        .expect("open a second window");
    assert_eq!(app.app_context().active_window(), Some(second));
    app.run_until_parked();
    app.frame().expect("build both windows after the decode");
    assert_eq!(images(app.scene(first).expect("gallery")).len(), 2);
}

#[test]
fn dropping_one_image_request_keeps_the_pending_result_for_a_child_view() {
    let asset = ImageAsset::Bytes(png(6, 4).into());
    let mut child = None;
    let show = std::cell::Cell::new(true);
    let mut session = crate::testing::mount(Size::new(200.0, 60.0), |cx| {
        let view = *child.get_or_insert_with(|| {
            cx.new_view(Gallery {
                asset: asset.clone(),
            })
        });
        let root = div().child(crate::elements::view(view));
        if show.get() {
            root.child(cx.image(asset.clone()))
        } else {
            root
        }
    })
    .expect("mount");
    session.app_context_mut().set_image_budget(0);
    show.set(false);
    session.app_context_mut().request_rebuild();
    session
        .frame()
        .expect("the root no longer requests the image");
    session.run_until_parked();
    session.frame().expect("the child still needs the decode");
    assert_eq!(images(session.scene()).len(), 1);
}

#[test]
fn closing_a_window_protects_the_pending_image_only_for_remaining_placements() {
    use crate::core::WindowOptions;
    use crate::elements::view;

    for remaining in 0..=2 {
        let mut app = crate::testing::headless_app();
        app.app_context_mut().set_image_budget(0);
        let gallery = app.app_context_mut().new_view(Gallery {
            asset: ImageAsset::Bytes(png(6, 4).into()),
        });
        let other = app
            .open_window(WindowOptions::new(), move |_| {
                div().children((0..remaining).map(|_| view(gallery)))
            })
            .expect("other window");
        let window = app
            .open_window(WindowOptions::new(), move |_| view(gallery))
            .expect("gallery window");
        assert!(app.close_window(window));
        app.run_until_parked();
        let bytes = if remaining == 0 { 0 } else { 96 };
        assert_eq!(app.app_context().image_bytes(), bytes);
        app.frame().expect("draw the remaining window");
        assert_eq!(
            app.app_context().child_view_count(),
            usize::from(remaining > 0)
        );
        app.app_context_mut().set_image_budget(0);
        assert_eq!(app.app_context().image_bytes(), bytes);
        assert_eq!(
            images(app.scene(other).expect("other window")).len(),
            remaining
        );
    }
}

#[test]
fn leaving_after_decode_before_first_rebuild_releases_the_image() {
    let asset = ImageAsset::Bytes(png(6, 4).into());
    let show = std::cell::Cell::new(true);
    let mut session = crate::testing::mount(Size::new(200.0, 60.0), |cx| {
        if show.get() {
            div().child(cx.image(asset.clone()))
        } else {
            div()
        }
    })
    .expect("mount");
    session.run_until_parked();
    assert_eq!(session.app_context().image_bytes(), 96);
    show.set(false);
    session.app_context_mut().request_rebuild();
    session.frame().expect("leave before consuming the result");
    session.app_context_mut().set_image_budget(0);
    assert_eq!(session.app_context().image_bytes(), 0);
}
