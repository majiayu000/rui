use super::*;

fn verify_omitted_fill(viewport: Option<Bounds>) {
    let bounds = Bounds::from_xywh(150.0, 0.0, 20.0, 20.0);
    let mut replay = Scene::new();
    replay.push_layer(bounds);
    replay.pop_layer();
    replay.finish();
    let mut root = crate::elements::canvas(|area, p| p.fill(area, crate::core::Color::RED));
    FramePipeline::verify_replayed_scene(
        &mut root,
        &TaffyTree::new(),
        &replay,
        bounds,
        viewport,
        None,
    );
}

#[test]
fn replay_skips_a_fill_inside_a_clip_outside_the_viewport() {
    verify_omitted_fill(Some(Bounds::from_xywh(0.0, 0.0, 120.0, 80.0)));
}

#[test]
#[should_panic(expected = "RUI_VERIFY_REPLAY: primitive")]
fn replay_compares_the_same_fill_without_a_viewport() {
    verify_omitted_fill(None);
}

#[test]
#[should_panic(expected = "RUI_VERIFY_REPLAY: primitive")]
fn replay_compares_a_partially_visible_fill() {
    verify_omitted_fill(Some(Bounds::from_xywh(0.0, 0.0, 160.0, 80.0)));
}
