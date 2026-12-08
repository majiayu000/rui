use super::*;
use crate::core::Presenter;
use crate::elements::div;
use crate::elements::text::text;
use std::cell::RefCell;
use std::rc::Rc;

fn run_recording_frame(
    idle_policy: IdlePolicy,
    prepare: impl FnOnce(&mut AppContext),
    presentation: FramePresentation,
) -> (Option<FrameOutcome>, Vec<&'static str>, AppContext, bool) {
    let viewport_size = Size::new(120.0, 80.0);
    let mut context = AppContext::new();
    context.set_viewport_size(viewport_size);
    prepare(&mut context);

    let mut build_root = |_: &mut AppContext| {
        div()
            .w(120.0)
            .h(80.0)
            .bg(crate::core::Color::rgb(0.1, 0.2, 0.3))
    };
    let root = build_root(&mut context);
    let mut presenter = Presenter::with_root(viewport_size, root);
    let log = Rc::new(RefCell::new(Vec::new()));

    let dispatch_log = Rc::clone(&log);
    let present_log = Rc::clone(&log);
    let outcome = match FramePipeline::run_frame(
        &mut context,
        &mut presenter,
        &mut build_root,
        viewport_size,
        idle_policy,
        move |presenter, _| {
            // Layout ran already, so dispatch sees this frame's bounds.
            assert_eq!(presenter.root_bounds().width(), 120.0);
            dispatch_log.borrow_mut().push("dispatch");
            Ok(())
        },
        move |presenter, _| {
            // Paint ran already, so present sees a populated scene.
            assert!(!presenter.scene().primitives().is_empty());
            present_log.borrow_mut().push("present");
            Ok(presentation)
        },
    ) {
        Ok(outcome) => outcome,
        Err(err) => panic!("frame failed: {err}"),
    };

    let stages = log.borrow().clone();
    let recorded = presenter.last_frame().is_some();
    (outcome, stages, context, recorded)
}

#[test]
fn frame_stage_order_places_dispatch_between_layout_and_paint() {
    let order = FrameStage::ORDER;
    let index = |stage: FrameStage| match order.iter().position(|candidate| *candidate == stage)
    {
        Some(index) => index,
        None => panic!("{stage:?} is missing from the canonical frame order"),
    };

    assert!(index(FrameStage::Prepare) < index(FrameStage::Rebuild));
    assert!(index(FrameStage::Rebuild) < index(FrameStage::Layout));
    assert!(index(FrameStage::Layout) < index(FrameStage::DispatchEvents));
    assert!(index(FrameStage::DispatchEvents) < index(FrameStage::Paint));
    assert!(index(FrameStage::Paint) < index(FrameStage::Present));
    assert!(index(FrameStage::Present) < index(FrameStage::Finish));
}

#[test]
fn run_frame_executes_the_runner_supplied_stages_in_order() {
    let (outcome, stages, _, _) = run_recording_frame(
        IdlePolicy::AlwaysDraw,
        |_| {},
        FramePresentation::Presented(None),
    );

    assert!(outcome.is_some(), "AlwaysDraw must produce a frame");
    assert_eq!(stages, ["dispatch", "present"]);
}

#[test]
fn always_draw_runs_a_frame_even_when_nothing_is_dirty() {
    let (outcome, stages, context, _) = run_recording_frame(
        IdlePolicy::AlwaysDraw,
        |context| {
            context.frame.dirty = false;
            context.frame.needs_rebuild = false;
        },
        FramePresentation::Presented(None),
    );

    assert!(outcome.is_some());
    assert_eq!(stages, ["dispatch", "present"]);
    assert!(!context.has_frame_work());
}

#[test]
fn skip_when_idle_stops_after_prepare_without_dispatching_or_presenting() {
    let (outcome, stages, _, _) = run_recording_frame(
        IdlePolicy::SkipWhenIdle,
        |context| {
            context.frame.dirty = false;
            context.frame.needs_rebuild = false;
        },
        FramePresentation::Presented(None),
    );

    assert!(outcome.is_none(), "an idle frame must be skipped");
    assert!(
        stages.is_empty(),
        "a skipped frame must not dispatch or present"
    );
}

#[test]
fn skip_when_idle_still_runs_a_frame_that_has_work() {
    let (outcome, stages, _, _) = run_recording_frame(
        IdlePolicy::SkipWhenIdle,
        |context| context.request_redraw(),
        FramePresentation::Presented(None),
    );

    assert!(outcome.is_some());
    assert_eq!(stages, ["dispatch", "present"]);
}

#[test]
fn a_completed_frame_clears_the_redraw_request() {
    let (_, _, context, _) = run_recording_frame(
        IdlePolicy::AlwaysDraw,
        |context| context.request_redraw(),
        FramePresentation::Presented(None),
    );

    assert!(
        !context.has_frame_work(),
        "the Finish stage should close out the redraw request"
    );
}

#[test]
fn deferred_presentation_does_not_record_a_presented_frame() {
    let (outcome, _, _, recorded) =
        run_recording_frame(IdlePolicy::AlwaysDraw, |_| {}, FramePresentation::Deferred);

    match outcome {
        Some(outcome) => assert!(!outcome.presented),
        None => panic!("AlwaysDraw must produce a frame outcome"),
    }
    assert!(!recorded);
}

#[test]
fn text_metrics_survive_across_frames() {
    let viewport_size = Size::new(320.0, 240.0);
    let mut taffy = TaffyTree::<ElementId>::new();
    let mut text_measurer = TextMeasureCache::new();
    if !text_measurer.has_fonts() {
        let mut root = div().child(text("fontless layout must fail explicitly"));
        assert!(
            FramePipeline::layout_root_with_text_measurer(
                &mut root,
                &mut taffy,
                &mut text_measurer,
                viewport_size,
            )
            .is_err(),
            "a fontless environment must not report a successful text layout"
        );
        return;
    }
    let mut root = div().child(text("metrics survive the frame boundary"));

    match FramePipeline::layout_root_with_text_measurer(
        &mut root,
        &mut taffy,
        &mut text_measurer,
        viewport_size,
    ) {
        Ok(_) => {}
        Err(err) => panic!("first frame layout failed: {err}"),
    }
    let after_first_frame = text_measurer.cached_metrics_len();
    assert!(
        after_first_frame > 0,
        "the first frame should populate the metrics cache"
    );

    let hits_before_second_frame = text_measurer.metric_hits();
    match FramePipeline::layout_root_with_text_measurer(
        &mut root,
        &mut taffy,
        &mut text_measurer,
        viewport_size,
    ) {
        Ok(_) => {}
        Err(err) => panic!("second frame layout failed: {err}"),
    }
    assert_eq!(
        text_measurer.cached_metrics_len(),
        after_first_frame,
        "the second frame should hit the entries written by the first"
    );
    assert!(
        text_measurer.metric_hits() > hits_before_second_frame,
        "the second frame must hit metrics written by the first"
    );
}

#[test]
fn a_fresh_measurer_starts_without_cached_metrics() {
    let text_measurer = TextMeasureCache::new();
    assert_eq!(text_measurer.cached_metrics_len(), 0);
}

#[test]
fn pre_cache_pipeline_and_presenter_signatures_remain_source_compatible() {
    let viewport_size = Size::new(64.0, 32.0);
    let mut root = div();
    let mut taffy = TaffyTree::<ElementId>::new();
    assert!(FramePipeline::layout_root(&mut root, &mut taffy, viewport_size).is_ok());

    let mut context = AppContext::new();
    let mut scene = Scene::new();
    let mut build_root = |_context: &mut AppContext| div();
    assert!(
        FramePipeline::build_frame(
            &mut context,
            &mut root,
            &mut build_root,
            &mut taffy,
            &mut scene,
            viewport_size,
        )
        .is_ok()
    );

    let mut presenter = Presenter::new(viewport_size);
    let (_taffy, _scene) = presenter.frame_surfaces_mut();
}
