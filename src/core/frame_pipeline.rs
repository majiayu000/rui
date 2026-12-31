mod layout;
#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod row_batch;

use crate::core::ElementId;
use crate::core::app::AppContext;
use crate::core::entity::EntityId;
use crate::core::geometry::{Bounds, Size};
use crate::core::presenter::Presenter;
use crate::core::view::DirtyViews;
use crate::elements::Element;
use crate::elements::element::{
    LayoutContext, LayoutNodes, PaintContext, reconcile, refresh_views,
};
use crate::renderer::RendererDiagnostics;
use crate::renderer::text::TextMeasureCache;
use crate::renderer::{Primitive, Scene};
use std::error::Error;
use std::fmt;
use std::sync::OnceLock;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Instant;
use taffy::prelude::{AvailableSpace, NodeId, TaffyTree};
#[cfg(target_arch = "wasm32")]
use web_time::Instant;

/// Whether `RUI_VERIFY_REPLAY=1` asks every painted frame to be checked
/// against a full repaint.
fn verify_replay() -> bool {
    static VERIFY: OnceLock<bool> = OnceLock::new();
    *VERIFY.get_or_init(|| std::env::var_os("RUI_VERIFY_REPLAY").is_some_and(|value| value == "1"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramePipelineError {
    message: String,
}

impl FramePipelineError {
    fn layout(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    pub fn stage(stage: FrameStage, message: impl Into<String>) -> Self {
        Self {
            message: format!("{stage:?} stage failed: {}", message.into()),
        }
    }
}

impl fmt::Display for FramePipelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "frame pipeline failed: {}", self.message)
    }
}

impl Error for FramePipelineError {}

pub struct FramePipeline;

impl FramePipeline {
    pub fn prepare_frame(context: &mut AppContext) {
        context.apply_handle_updates();
        context.poll_foreground_tasks();
        context.run_frame_tasks();
        context.begin_frame_effects();
        context.notify_queued_views();
        if context.consume_runtime_view_notification() {
            context.mark_redraw_from(crate::core::app::RedrawSource::ViewNotification);
        }
    }

    pub fn rebuild_if_needed<E, F>(context: &mut AppContext, root: &mut E, build_root: &mut F)
    where
        E: Element,
        F: FnMut(&mut AppContext) -> E,
    {
        if !context.frame.needs_rebuild && context.frame.pending_updates.is_empty() {
            return;
        }
        context.frame.needs_rebuild = false;
        // What the notified views' listeners change is notified before this
        // frame works out what renders, so every view that reads it does.
        context.apply_child_view_updates();
        let notified = context.take_frame_notifications();
        let root_id = context.frame.runtime_view_notifier.as_ref().map(|v| v.0);
        let mut full = std::mem::take(&mut context.frame.explicit_rebuild) || notified.is_empty();
        let mut dirty = DirtyViews::default();
        for entity in notified {
            // The root must render for its own notification even if a child read it.
            full |= Some(entity) == root_id;
            match context.views_notified_by(entity) {
                Some(views) => dirty.extend(views.iter().copied()),
                None => {
                    full = true;
                    dirty.extend(context.views_reading(entity));
                }
            }
        }
        if full {
            let mut next = Self::build_recording_reads(context, build_root);
            // Reconciliation keeps unchanged subtrees with their layout and paint.
            if !reconcile(&mut next, root) {
                *root = next;
            }
            // The root and unfinished observer chains still need their notifications.
            let done = context.effects.is_empty();
            let changed: Vec<EntityId> = context.frame.pending_updates.iter().copied().collect();
            for entity in changed {
                dirty.extend(context.views_reading(entity));
                if done && root_id != Some(entity) && !context.frame.root_reads.contains(&entity) {
                    context.frame.pending_updates.remove(&entity);
                }
            }
        }
        Self::render_views(root, context, &dirty);
    }

    /// Build a window's first tree and render the views it places, as a full
    /// [`Self::rebuild_if_needed`] does. The window's first frame then lays it
    /// out without building the root again, unless something asks for a
    /// rebuild before that frame.
    pub(crate) fn build_first_tree<E, F>(context: &mut AppContext, build_root: &mut F) -> E
    where
        E: Element,
        F: FnMut(&mut AppContext) -> E,
    {
        // The first build covers changes already applied, but an observer
        // still waiting to run can change what the new window displays.
        context.frame.needs_rebuild = false;
        context.frame.explicit_rebuild = false;
        context.frame.pending_updates.clear();
        context.keep_deferred_notifications();
        let mut root = Self::build_recording_reads(context, build_root);
        Self::render_views(&mut root, context, &DirtyViews::default());
        context.frame.dirty = true;
        root
    }

    /// Run the builder's effects outside read tracking and before rendering children.
    fn build_recording_reads<E, F>(context: &mut AppContext, build_root: &mut F) -> E
    where
        F: FnMut(&mut AppContext) -> E,
    {
        let (root, reads) = context.recording_reads(|context| build_root(context));
        context.frame.root_reads = reads.collect();
        context.flush_effects();
        root
    }

    /// Render the views new to `root` and the ones in `dirty`, then release
    /// the views no tree places any more.
    fn render_views<E: Element>(root: &mut E, context: &mut AppContext, dirty: &DirtyViews) {
        let before = context.apply_listeners_before_render(dirty);
        refresh_views(root, context, dirty);
        context.release_unplaced_views();
        context.defer_view_listeners(dirty, before);
        let frame = &mut context.frame;
        frame.needs_rebuild = frame.explicit_rebuild || !frame.pending_updates.is_empty();
    }

    pub fn paint_root<E>(
        root: &mut E,
        taffy: &TaffyTree<ElementId>,
        scene: &mut Scene,
        bounds: Bounds,
    ) where
        E: Element,
    {
        Self::paint(root, taffy, scene, bounds, None, None);
    }

    /// [`Self::paint_root`] for a window `viewport_size` large: unchanged
    /// subtrees that nothing in the window can show are not painted.
    pub fn paint_root_in_viewport<E>(
        root: &mut E,
        taffy: &TaffyTree<ElementId>,
        scene: &mut Scene,
        bounds: Bounds,
        viewport_size: Size,
    ) where
        E: Element,
    {
        let viewport = Bounds::from_xywh(0.0, 0.0, viewport_size.width, viewport_size.height);
        Self::paint(root, taffy, scene, bounds, Some(viewport), None);
    }

    pub(crate) fn paint<E>(
        root: &mut E,
        taffy: &TaffyTree<ElementId>,
        scene: &mut Scene,
        bounds: Bounds,
        viewport: Option<Bounds>,
        focused: Option<ElementId>,
    ) where
        E: Element,
    {
        scene.clear();
        let mut paint_cx =
            PaintContext::for_root(scene, bounds, taffy, viewport).with_focus(focused);
        root.paint(&mut paint_cx);
        scene.finish();
        if verify_replay() {
            Self::verify_replayed_scene(root, taffy, scene, bounds, viewport, focused);
        }
    }

    /// Paint `root` again without replaying anything and panic, naming the first
    /// difference, unless it matches `scene`. Run by [`Self::paint_root`] when
    /// `RUI_VERIFY_REPLAY=1`. With a `viewport`, only primitives that can be
    /// seen in it are compared, since unseen subtrees may not have been painted.
    fn verify_replayed_scene<E>(
        root: &mut E,
        taffy: &TaffyTree<ElementId>,
        scene: &Scene,
        bounds: Bounds,
        viewport: Option<Bounds>,
        focused: Option<ElementId>,
    ) where
        E: Element,
    {
        let mut repainted = Scene::new();
        root.paint(
            &mut PaintContext::without_replay(&mut repainted, bounds, taffy)
                .with_focus(focused)
                .with_window(viewport.unwrap_or(bounds)),
        );
        repainted.finish();
        // Painting leaves out what cannot be seen in the viewport inside its clips.
        let seen = |primitives: &[Primitive]| {
            let mut clips = vec![viewport];
            let seen = |primitive: &&Primitive| {
                let visible = *clips.last().unwrap_or(&viewport);
                match primitive {
                    Primitive::PushClip { bounds, .. } => {
                        clips.push(visible.and_then(|visible| visible.intersection(bounds)))
                    }
                    Primitive::PopClip => {
                        clips.pop();
                    }
                    _ if viewport.is_none() => return true,
                    _ => return visible.is_some_and(|v| primitive.may_touch(&v)),
                }
                true
            };
            primitives.iter().filter(seen).cloned().collect::<Vec<_>>()
        };
        let (replayed, repainted) = (seen(scene.primitives()), seen(repainted.primitives()));
        let differs = |index: usize| {
            format!("{:?}", replayed.get(index)) != format!("{:?}", repainted.get(index))
        };
        if let Some(index) = (0..replayed.len().max(repainted.len())).find(|&index| differs(index))
        {
            panic!(
                "RUI_VERIFY_REPLAY: primitive {index} of the replayed frame ({} in all) differs \
                 from a full repaint ({} in all)\n  replayed: {:?}\n  repainted: {:?}",
                replayed.len(),
                repainted.len(),
                replayed.get(index),
                repainted.get(index)
            );
        }
    }

    pub fn finish_frame(context: &mut AppContext) {
        context.complete_redraw_frame();
    }
}

/// Steps of [`FramePipeline::run_frame`] for native and headless runners.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameStage {
    /// Fold pending runtime-view notifications into the redraw request.
    Prepare,
    /// Rebuild the root element tree when it is stale.
    Rebuild,
    /// Compute layout for the rebuilt tree.
    Layout,
    /// Dispatch once against the current bounds. Resolve requested layout
    /// changes before [`FrameStage::Paint`], rebuilding stale rows first.
    DispatchEvents,
    /// Paint the tree into the presenter's scene.
    Paint,
    /// Hand the painted scene to a backend. Headless supplies no backend.
    Present,
    /// Close out redraw bookkeeping and record the completed frame.
    Finish,
}

impl FrameStage {
    /// Canonical frame order, shared by every runner.
    pub const ORDER: [FrameStage; 7] = [
        FrameStage::Prepare,
        FrameStage::Rebuild,
        FrameStage::Layout,
        FrameStage::DispatchEvents,
        FrameStage::Paint,
        FrameStage::Present,
        FrameStage::Finish,
    ];
}

/// Wall-clock cost of the stages a runner cares about timing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameStageDurations {
    pub prepare_ns: u128,
    pub rebuild_ns: u128,
    pub layout_ns: u128,
    pub dispatch_ns: u128,
    pub paint_ns: u128,
    pub present_ns: u128,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameOutcome {
    pub root_bounds: Bounds,
    pub durations: FrameStageDurations,
    pub presented: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FramePresentation {
    Presented(Option<RendererDiagnostics>),
    Deferred,
    /// The runner will be woken by the platform when the frame can be presented.
    Scheduled,
    /// The existing pixels still show this frame.
    Unchanged,
}

/// Whether to draw a live window when [`FrameStage::Prepare`] leaves it idle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdlePolicy {
    /// Draw even when idle, as a headless runner does.
    AlwaysDraw,
    /// Skip idle frames and wait for the next platform event.
    SkipWhenIdle,
}

impl FramePipeline {
    pub fn build_frame<E, F>(
        context: &mut AppContext,
        root: &mut E,
        build_root: &mut F,
        taffy: &mut TaffyTree<ElementId>,
        scene: &mut Scene,
        viewport_size: Size,
    ) -> Result<Bounds, FramePipelineError>
    where
        E: Element,
        F: FnMut(&mut AppContext) -> E,
    {
        let mut text_measurer = TextMeasureCache::new();
        Self::build_frame_with_text_measurer(
            context,
            root,
            build_root,
            taffy,
            scene,
            &mut text_measurer,
            viewport_size,
        )
    }

    /// [`Self::build_frame_with_text_measurer`] with a retained layout tree.
    #[allow(clippy::too_many_arguments)]
    pub fn build_frame_retained<E, F>(
        context: &mut AppContext,
        root: &mut E,
        build_root: &mut F,
        taffy: &mut TaffyTree<ElementId>,
        nodes: &mut LayoutNodes,
        scene: &mut Scene,
        text_measurer: &mut TextMeasureCache,
        viewport_size: Size,
    ) -> Result<Bounds, FramePipelineError>
    where
        E: Element,
        F: FnMut(&mut AppContext) -> E,
    {
        Self::prepare_frame(context);
        Self::rebuild_if_needed(context, root, build_root);
        let bounds = Self::layout_root_retained(root, taffy, nodes, text_measurer, viewport_size)?;
        Self::paint_root_in_viewport(root, taffy, scene, bounds, viewport_size);
        Self::finish_frame(context);
        Ok(bounds)
    }

    pub fn build_frame_with_text_measurer<E, F>(
        context: &mut AppContext,
        root: &mut E,
        build_root: &mut F,
        taffy: &mut TaffyTree<ElementId>,
        scene: &mut Scene,
        text_measurer: &mut TextMeasureCache,
        viewport_size: Size,
    ) -> Result<Bounds, FramePipelineError>
    where
        E: Element,
        F: FnMut(&mut AppContext) -> E,
    {
        Self::prepare_frame(context);
        Self::rebuild_if_needed(context, root, build_root);
        let bounds =
            Self::layout_root_with_text_measurer(root, taffy, text_measurer, viewport_size)?;
        Self::paint_root(root, taffy, scene, bounds);
        Self::finish_frame(context);
        Ok(bounds)
    }

    /// Runs [`FrameStage::ORDER`] with the runner's event and presentation hooks.
    /// Returns `Ok(None)` if preparation closed this window or an idle frame was skipped.
    pub fn run_frame<E, F, D, P>(
        context: &mut AppContext,
        presenter: &mut Presenter<E>,
        build_root: &mut F,
        viewport_size: Size,
        idle_policy: IdlePolicy,
        dispatch_events: D,
        present_frame: P,
    ) -> Result<Option<FrameOutcome>, FramePipelineError>
    where
        E: Element,
        F: FnMut(&mut AppContext) -> E,
        D: FnOnce(&mut Presenter<E>, &mut AppContext) -> Result<(), FramePipelineError>,
        P: FnOnce(
            &mut Presenter<E>,
            &mut AppContext,
        ) -> Result<FramePresentation, FramePipelineError>,
    {
        let mut durations = FrameStageDurations::default();
        let mut dispatch_events = Some(dispatch_events);
        let mut present_frame = Some(present_frame);
        let mut presentation = None;
        let mut presented = false;

        for stage in FrameStage::ORDER {
            match stage {
                FrameStage::Prepare => {
                    let started_at = Instant::now();
                    let window = context.active_window();
                    Self::prepare_frame(context);
                    if (window.is_some() && context.active_window() != window)
                        || (idle_policy == IdlePolicy::SkipWhenIdle && !context.has_frame_work())
                    {
                        return Ok(None);
                    }
                    durations.prepare_ns = started_at.elapsed().as_nanos();
                    presenter.begin_devtools_frame(context);
                }
                FrameStage::Rebuild => {
                    let started_at = Instant::now();
                    presenter.rebuild_if_needed(context, build_root);
                    durations.rebuild_ns = started_at.elapsed().as_nanos();
                }
                FrameStage::Layout => {
                    let started_at = Instant::now();
                    presenter.layout(viewport_size)?;
                    durations.layout_ns = started_at.elapsed().as_nanos();
                }
                FrameStage::DispatchEvents => {
                    let started_at = Instant::now();
                    presenter.apply_focus_request(context);
                    // Distinguish new invalidations from work queued by the first build.
                    let pending = std::mem::take(&mut context.frame.needs_rebuild);
                    let result = dispatch_events
                        .take()
                        .map_or(Ok(()), |f| f(presenter, context));
                    let invalidated = context.frame.needs_rebuild;
                    context.frame.needs_rebuild |= pending;
                    result?;
                    durations.dispatch_ns = started_at.elapsed().as_nanos();
                    if presenter.layout_requested() {
                        // The old row count and callbacks may no longer be valid.
                        if invalidated {
                            let started_at = Instant::now();
                            context.flush_effects();
                            presenter.rebuild_if_needed(context, build_root);
                            durations.rebuild_ns += started_at.elapsed().as_nanos();
                        }
                        let started_at = Instant::now();
                        presenter.layout(viewport_size)?;
                        durations.layout_ns += started_at.elapsed().as_nanos();
                    }
                }
                FrameStage::Paint => {
                    let started_at = Instant::now();
                    presenter.paint();
                    // A modal can move focus during paint. Show the new ring now.
                    if presenter.sync_modal_focus(context.frame.focused) {
                        presenter.paint();
                    }
                    context.record_focus(presenter.focused_element());
                    durations.paint_ns = started_at.elapsed().as_nanos();
                    presenter.paint_devtools_overlay();
                }
                FrameStage::Present => {
                    let started_at = Instant::now();
                    if let Some(present) = present_frame.take() {
                        presentation = Some(present(presenter, context)?);
                    }
                    durations.present_ns = started_at.elapsed().as_nanos();
                }
                FrameStage::Finish => {
                    Self::finish_frame(context);
                    if presenter.scene().pending_scroll_layout {
                        context.preserve_frame_work();
                    }
                    match presentation.take() {
                        Some(FramePresentation::Presented(diagnostics)) => {
                            presenter.complete_presented_frame(diagnostics);
                            presented = true;
                        }
                        Some(FramePresentation::Deferred) => context.preserve_frame_work(),
                        Some(FramePresentation::Scheduled | FramePresentation::Unchanged) => {}
                        None => {
                            return Err(FramePipelineError::layout(
                                "present stage did not report an outcome",
                            ));
                        }
                    }
                    presenter.end_devtools_frame(context, durations);
                }
            }
        }

        Ok(Some(FrameOutcome {
            root_bounds: presenter.root_bounds(),
            durations,
            presented,
        }))
    }
}

#[cfg(test)]
mod tests {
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
    fn a_scheduled_presentation_can_wait_for_its_wake() {
        let (outcome, _, context, recorded) =
            run_recording_frame(IdlePolicy::AlwaysDraw, |_| {}, FramePresentation::Scheduled);

        assert!(!outcome.expect("the frame ran").presented);
        assert!(!recorded, "only a submitted frame is recorded");
        assert!(
            !context.has_frame_work(),
            "a scheduled wake drives the next frame"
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
}
