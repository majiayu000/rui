use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAnnouncement, AccessibilityContext, AccessibilityError, AccessibilityTree,
};
use crate::core::app::AppContext;
use crate::core::drag::SharedDrag;
use crate::core::event::{Cursor, Event, KeyCode, KeyEvent, Modifiers, ScrollEvent};
use crate::core::frame_pipeline::FrameStageDurations;
use crate::core::frame_pipeline::{FramePipeline, FramePipelineError};
use crate::core::geometry::{Bounds, Point, Size};
use crate::devtools::{Inspector, Profiler, WindowDevtools};
use crate::elements::Element;
use crate::elements::element::{
    EventContext, LayoutNodes, PaintContext, PointerEvent, PointerEventKind,
};
use crate::renderer::RendererDiagnostics;
use crate::renderer::Scene;
use crate::renderer::text::{FastMap, TextMeasureCache};
use std::cell::Cell;
use std::rc::Rc;
use taffy::prelude::TaffyTree;

mod drag;
mod focus;
mod live_regions;
mod menus;
mod overlay;

#[derive(Debug, Clone, PartialEq)]
pub struct PresenterFrame {
    pub viewport_size: Size,
    pub root_bounds: Bounds,
    pub primitive_count: usize,
}

/// Outcome of dispatching one pointer event through the presented tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerDispatch {
    /// An element stopped propagation.
    pub stopped: bool,
    /// An element asked for a redraw while handling the event.
    pub redraw_requested: bool,
}

#[derive(Clone, Copy)]
struct PointerCapture {
    target: ElementId,
    // An ancestor can stop a press without the hit element ever seeing it.
    claimed: bool,
}

/// Per-window presentation state.
///
/// The presenter owns the element tree it presents together with everything
/// derived from it: layout tree, text measurement cache, scene, root bounds,
/// focus, hit-test tracking, pointer capture and the last renderer diagnostics
/// snapshot. Native window handles and renderer backend resources stay outside.
///
/// Authoritative viewport size is deliberately *not* stored here. [`AppContext`]
/// is its single owner; the presenter only records which viewport produced its
/// latest layout and painted frame.
pub struct Presenter<E = ()> {
    root: E,
    legacy_viewport_size: Option<Size>,
    taffy: TaffyTree<ElementId>,
    layout_nodes: LayoutNodes,
    scene: Scene,
    /// Painting owns hit regions; layout/event changes invalidate that derived scene.
    scene_dirty: bool,
    /// An event changed intrinsic size after this frame's layout.
    layout_requested: bool,
    text_measurer: TextMeasureCache,
    root_bounds: Bounds,
    focused_element: Option<ElementId>,
    /// What had focus when the window lost key status, to focus on its return.
    focus_before_blur: Option<ElementId>,
    accessibility_announcements_enabled: bool,
    pending_accessibility_announcements: Vec<AccessibilityAnnouncement>,
    /// Live regions in the last tree published with their last announced message,
    /// so new regions and updated status messages are announced once per change.
    live_regions: FastMap<ElementId, String>,
    last_pointer_hit_target: Option<ElementId>,
    pointer_capture_target: Option<PointerCapture>,
    /// The cursor the elements under the pointer asked for at its last move.
    cursor: Cursor,
    renderer_diagnostics: Option<RendererDiagnostics>,
    laid_out_viewport: Size,
    prepared_frame: PresenterFrame,
    last_frame: Option<PresenterFrame>,
    /// Only while the profiling overlay is on.
    devtools: Option<Box<WindowDevtools>>,
    drag: SharedDrag,
    /// Open modal overlays, lowest first, with the focus they opened over.
    modal_openers: Vec<(ElementId, Option<ElementId>)>,
}

impl<E> Presenter<E> {
    /// `viewport_size` only seeds the initial root bounds; every later frame
    /// recomputes them from the size passed to [`Presenter::layout`].
    pub fn with_root(viewport_size: Size, root: E) -> Self {
        let root_bounds = Bounds::from_xywh(0.0, 0.0, viewport_size.width, viewport_size.height);
        Self {
            root,
            legacy_viewport_size: None,
            taffy: TaffyTree::new(),
            layout_nodes: LayoutNodes::new(),
            scene: Scene::new(),
            scene_dirty: true,
            layout_requested: false,
            text_measurer: TextMeasureCache::new(),
            root_bounds,
            focused_element: None,
            focus_before_blur: None,
            accessibility_announcements_enabled: false,
            pending_accessibility_announcements: Vec::new(),
            live_regions: FastMap::default(),
            last_pointer_hit_target: None,
            pointer_capture_target: None,
            cursor: Cursor::Default,
            renderer_diagnostics: None,
            laid_out_viewport: viewport_size,
            prepared_frame: PresenterFrame {
                viewport_size,
                root_bounds,
                primitive_count: 0,
            },
            last_frame: None,
            devtools: None,
            drag: SharedDrag::default(),
            modal_openers: Vec::new(),
        }
    }

    pub fn root(&self) -> &E {
        &self.root
    }

    pub fn root_mut(&mut self) -> &mut E {
        self.scene_dirty = true;
        &mut self.root
    }

    pub fn root_bounds(&self) -> Bounds {
        self.root_bounds
    }

    pub fn set_root_bounds(&mut self, root_bounds: Bounds) {
        self.scene_dirty = true;
        self.root_bounds = root_bounds;
    }

    pub fn focused_element(&self) -> Option<ElementId> {
        self.focused_element
    }

    /// The cursor to show: what the elements under the pointer set with
    /// [`EventContext::set_cursor`] at its last move, else the default.
    pub fn cursor(&self) -> Cursor {
        self.cursor
    }

    pub fn set_focused_element(&mut self, focused_element: Option<ElementId>) {
        self.scene_dirty |= self.focused_element != focused_element;
        if self.accessibility_announcements_enabled
            && self.focused_element != focused_element
            && let Some(id) = focused_element
        {
            self.pending_accessibility_announcements
                .push(AccessibilityAnnouncement::new(
                    id,
                    crate::core::accessibility::AccessibilityAnnouncementKind::FocusChanged,
                    "focus changed",
                ));
        }
        self.focused_element = focused_element;
    }

    pub fn focused_element_mut(&mut self) -> &mut Option<ElementId> {
        self.scene_dirty = true;
        &mut self.focused_element
    }

    pub fn take_accessibility_announcements(&mut self) -> Vec<AccessibilityAnnouncement> {
        std::mem::take(&mut self.pending_accessibility_announcements)
    }

    /// Re-queue announcements that must wait for a successful accessibility-tree publish.
    ///
    /// Used when ActionFeedback is drained immediately during tree-recovery frames while
    /// FocusChanged entries stay pending until a matching tree is published.
    pub fn retain_accessibility_announcements(
        &mut self,
        announcements: impl IntoIterator<Item = AccessibilityAnnouncement>,
    ) {
        if !self.accessibility_announcements_enabled {
            return;
        }
        self.pending_accessibility_announcements
            .extend(announcements);
    }

    pub fn set_accessibility_announcements_enabled(&mut self, enabled: bool) {
        self.accessibility_announcements_enabled = enabled;
        if !enabled {
            self.pending_accessibility_announcements.clear();
        }
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    pub fn taffy(&self) -> &TaffyTree<ElementId> {
        &self.taffy
    }

    /// Latest renderer diagnostics snapshot recorded for this window, if the
    /// backend produced one. Headless presentation leaves this empty.
    pub fn renderer_diagnostics(&self) -> Option<&RendererDiagnostics> {
        self.renderer_diagnostics.as_ref()
    }

    pub fn frame_surfaces_mut(&mut self) -> (&mut TaffyTree<ElementId>, &mut Scene) {
        self.scene_dirty = true;
        (&mut self.taffy, &mut self.scene)
    }

    /// Layout inputs owned by the presenter. The text measurement cache is
    /// handed out by reference so its metrics survive across frames.
    pub fn layout_surfaces_mut(&mut self) -> (&mut TaffyTree<ElementId>, &mut TextMeasureCache) {
        self.scene_dirty = true;
        (&mut self.taffy, &mut self.text_measurer)
    }

    pub fn paint_surfaces_mut(&mut self) -> (&TaffyTree<ElementId>, &mut Scene) {
        self.scene_dirty = true;
        (&self.taffy, &mut self.scene)
    }

    pub fn event_context_parts_mut(
        &mut self,
    ) -> (Bounds, &TaffyTree<ElementId>, &mut Option<ElementId>) {
        self.scene_dirty = true;
        (self.root_bounds, &self.taffy, &mut self.focused_element)
    }

    pub fn hit_test(&self, position: Point) -> Option<ElementId> {
        self.scene.hit_test(position)
    }

    pub(crate) fn prepared_scene(&self) -> (&Scene, &PresenterFrame) {
        (&self.scene, &self.prepared_frame)
    }

    pub fn complete_presented_frame(&mut self, diagnostics: Option<RendererDiagnostics>) {
        self.last_frame = Some(self.prepared_frame.clone());
        self.renderer_diagnostics = diagnostics;
    }

    pub fn last_frame(&self) -> Option<&PresenterFrame> {
        self.last_frame.as_ref()
    }

    /// This window's profiler, while the profiling overlay is on.
    pub fn profiler(&self) -> Option<&Profiler> {
        self.devtools.as_ref()?.profiler()
    }

    pub fn profiler_mut(&mut self) -> Option<&mut Profiler> {
        self.devtools.as_mut()?.profiler_mut()
    }

    /// This window's inspector, while it is on.
    pub fn inspector(&self) -> Option<&Inspector> {
        self.devtools.as_ref()?.inspector()
    }

    /// Start or stop this window's devtools as the app asks, before a frame
    /// that will be drawn.
    pub(crate) fn begin_devtools_frame(&mut self, context: &AppContext) {
        if !context.devtools.any() {
            // The last overlay stays in the scene, so the next frame's damage
            // covers it and it is painted over.
            self.devtools = None;
            return;
        }
        self.devtools
            .get_or_insert_default()
            .begin_frame(context.devtools, context.frame_interval());
    }

    pub(crate) fn end_devtools_frame(
        &mut self,
        context: &AppContext,
        durations: FrameStageDurations,
    ) {
        if let Some(devtools) = self.devtools.as_mut() {
            devtools.end_frame(durations, context.animation_frame_requested());
        }
    }

    pub fn pointer_dispatch_target(&self, hit_target: Option<ElementId>) -> Option<ElementId> {
        self.pointer_capture_target.map(|c| c.target).or(hit_target)
    }

    pub fn previous_pointer_target(&self, kind: PointerEventKind) -> Option<ElementId> {
        if matches!(kind, PointerEventKind::Move) {
            self.last_pointer_hit_target
        } else {
            None
        }
    }

    pub fn update_pointer_tracking(
        &mut self,
        kind: PointerEventKind,
        stopped: bool,
        dispatch_target: Option<ElementId>,
        hit_target: Option<ElementId>,
    ) {
        match kind {
            PointerEventKind::Down if stopped => {
                self.pointer_capture_target = dispatch_target.map(|target| PointerCapture {
                    target,
                    claimed: false,
                });
            }
            PointerEventKind::Up => {
                self.pointer_capture_target = None;
            }
            PointerEventKind::Move => {
                self.last_pointer_hit_target = hit_target;
            }
            PointerEventKind::Down => {}
        }
    }
}

impl Presenter<()> {
    /// Constructs the pre-root-ownership presenter surface for source
    /// compatibility. Runtime code that transfers root ownership uses
    /// [`Presenter::with_root`].
    pub fn new(viewport_size: Size) -> Self {
        let mut presenter = Self::with_root(viewport_size, ());
        presenter.legacy_viewport_size = Some(viewport_size);
        presenter
    }

    pub fn viewport_size(&self) -> Size {
        match self.legacy_viewport_size {
            Some(viewport_size) => viewport_size,
            None => Size::new(self.root_bounds.width(), self.root_bounds.height()),
        }
    }

    pub fn set_viewport_size(&mut self, viewport_size: Size) {
        self.legacy_viewport_size = Some(viewport_size);
    }

    pub fn complete_frame(&mut self) {
        self.prepared_frame = PresenterFrame {
            viewport_size: self.viewport_size(),
            root_bounds: self.root_bounds,
            primitive_count: self.scene.len(),
        };
        self.complete_presented_frame(None);
    }
}

impl<E> Presenter<E>
where
    E: Element,
{
    pub(crate) fn accessibility_modal(scene: &Scene) -> Option<ElementId> {
        scene
            .overlays()
            .iter()
            .rfind(|layer| layer.modal)
            .map(|layer| layer.owner)
    }

    pub(crate) fn accessibility_snapshot(
        &self,
        context: &AccessibilityContext,
        scope: Option<ElementId>,
    ) -> Result<AccessibilityTree, AccessibilityError> {
        let mut tree = AccessibilityTree::new(self.root.accessibility_nodes(context)?);
        tree.modal_scope = scope;
        // An explicit dialog can be nested inside a custom toolbar. Only
        // fall back to structural ownership if no such node was emitted.
        // Keep this on the snapshot: applications may cache and reuse nodes.
        if let Some(owner) = scope
            && tree.find(owner).is_none()
        {
            tree.implicit_members =
                crate::elements::element::implicit_modal_members(&self.root, owner, tree.roots())
                    .unwrap_or_default();
        }
        Ok(tree)
    }

    pub fn accessibility_tree(&self) -> Result<AccessibilityTree, AccessibilityError> {
        let context = AccessibilityContext::new(self.focused_element);
        let mut tree =
            self.accessibility_snapshot(&context, Self::accessibility_modal(&self.scene))?;
        let bounds_by_id = self.scene.accessibility_regions();
        for node in tree.roots_mut() {
            apply_accessibility_bounds(node, self.root_bounds, bounds_by_id);
        }
        Ok(tree)
    }

    pub(crate) fn paint_devtools_overlay(&mut self) {
        let Some(mut devtools) = self.devtools.take() else {
            return;
        };
        devtools.inspect(|inspector| {
            let accessibility = self.accessibility_tree();
            inspector.inspect(
                &mut self.root,
                &self.taffy,
                self.root_bounds,
                &self.scene,
                &accessibility,
            );
        });
        devtools.paint_overlay(&mut self.scene, self.laid_out_viewport);
        self.devtools = Some(devtools);
    }

    pub fn rebuild_if_needed<F>(&mut self, context: &mut AppContext, build_root: &mut F)
    where
        F: FnMut(&mut AppContext) -> E,
    {
        FramePipeline::rebuild_if_needed(context, &mut self.root, build_root);
    }

    pub(crate) fn layout_requested(&self) -> bool {
        self.layout_requested
    }

    /// Lays the presented tree out and stores the resulting root bounds.
    pub fn layout(&mut self, viewport_size: Size) -> Result<Bounds, FramePipelineError> {
        let root_bounds = FramePipeline::layout_root_retained_with_focus(
            &mut self.root,
            &mut self.taffy,
            &mut self.layout_nodes,
            &mut self.text_measurer,
            viewport_size,
            &mut self.focused_element,
        )?;
        if self
            .focused_element
            .is_some_and(|id| !self.root.contains_id(id))
        {
            self.focused_element = None;
        }
        if self
            .pointer_capture_target
            .is_some_and(|capture| !self.root.contains_id(capture.target))
        {
            self.pointer_capture_target = None;
        }
        if self
            .last_pointer_hit_target
            .is_some_and(|id| !self.root.contains_id(id))
        {
            self.last_pointer_hit_target = None;
        }
        self.scene_dirty = true;
        self.root_bounds = root_bounds;
        self.laid_out_viewport = viewport_size;
        self.layout_requested = false;
        Ok(root_bounds)
    }

    /// Paints the presented tree into the scene using the stored root bounds.
    pub fn paint(&mut self) {
        self.root.refresh_text_geometry(&mut self.text_measurer);
        FramePipeline::paint(
            &mut self.root,
            &self.taffy,
            &mut self.scene,
            self.root_bounds,
            Some(Bounds::from_xywh(
                0.0,
                0.0,
                self.laid_out_viewport.width,
                self.laid_out_viewport.height,
            )),
            self.focused_element,
        );
        self.paint_drag_preview();
        self.scene_dirty = false;
        self.prepared_frame = PresenterFrame {
            viewport_size: self.laid_out_viewport,
            root_bounds: self.root_bounds,
            primitive_count: self.scene.len(),
        };
    }

    pub fn build_frame<F>(
        &mut self,
        context: &mut AppContext,
        build_root: &mut F,
        viewport_size: Size,
    ) -> Result<Bounds, FramePipelineError>
    where
        F: FnMut(&mut AppContext) -> E,
    {
        FramePipeline::prepare_frame(context);
        self.rebuild_if_needed(context, build_root);
        let root_bounds = self.layout(viewport_size)?;
        self.paint();
        FramePipeline::finish_frame(context);
        Ok(root_bounds)
    }

    /// Runs `dispatch` against the presented tree with an event context built
    /// from the presenter's own root bounds, layout tree and focus, and reports
    /// whether the tree asked for a redraw.
    pub fn with_event_context<R>(
        &mut self,
        dispatch: impl FnOnce(&mut E, &mut EventContext<'_>) -> R,
    ) -> (R, bool) {
        let window = self.window_bounds();
        let mut event_cx =
            EventContext::new(self.root_bounds, &self.taffy, &mut self.focused_element);
        let capture = Cell::new(
            self.pointer_capture_target
                .filter(|c| c.claimed)
                .map(|c| c.target),
        );
        event_cx.pointer_capture = Some(&capture);
        event_cx.set_drag(Rc::clone(&self.drag));
        event_cx.set_overlays(self.scene.overlay_stack());
        event_cx.set_window(window);
        let focused_before = event_cx.focused_id();
        let value = dispatch(&mut self.root, &mut event_cx);
        // Editors keep their own focused flag (caret, focus ring) and see only
        // the events routed to them: tell every element when focus moved.
        if event_cx.focused_id() != focused_before {
            crate::core::action::sync_focus(&mut self.root, &mut event_cx);
        }
        self.layout_requested |= event_cx.layout_requested();
        let redraw_requested = event_cx.redraw_requested();
        let announcements = event_cx.take_accessibility_announcements();
        drop(event_cx);
        self.scene_dirty |= redraw_requested;
        if self.accessibility_announcements_enabled {
            self.pending_accessibility_announcements
                .extend(announcements);
        }
        (value, redraw_requested)
    }

    pub fn dispatch_pointer_event(&mut self, event: &PointerEvent) -> PointerDispatch {
        self.dispatch_pointer_event_with(event, Modifiers::none())
    }

    /// Read hits and overlay order from the current layout. Keep the render
    /// scene and its retained state for the regular paint after dispatch.
    pub(crate) fn with_input_scene<R>(&mut self, read: impl FnOnce(&Scene) -> R) -> R {
        if !self.scene_dirty {
            return read(&self.scene);
        }
        let mut hits = Scene::new();
        let window = self.window_bounds();
        self.root.paint(
            &mut PaintContext::for_hit_collection(&mut hits, self.root_bounds, &self.taffy, window)
                .with_focus(self.focused_element),
        );
        hits.finish();
        read(&hits)
    }

    /// A rebuild can replace an overlay before the next paint moves focus.
    /// Never send that key to the control underneath a new modal.
    pub(crate) fn dispatch_key_event(
        &mut self,
        app: &mut AppContext,
        event: &KeyEvent,
    ) -> (bool, bool) {
        if event.key == KeyCode::Escape && self.is_dragging() {
            return (true, self.cancel_drag().redraw_requested);
        }
        let overlays = self.with_input_scene(Scene::overlay_stack);
        self.with_event_context(|root, cx| {
            cx.set_overlays(overlays);
            crate::core::action::route_key_event(root, app, cx, event)
        })
    }

    /// The layout can open or close a modal before this frame's paint.
    /// Route the wheel only through the branch containing the topmost
    /// modal. Inside it normal child-to-parent scrolling resumes.
    pub(crate) fn dispatch_scroll_event(&mut self, event: &ScrollEvent) -> (bool, bool) {
        let overlays = self.with_input_scene(Scene::overlay_stack);
        self.with_event_context(|root, cx| {
            cx.set_overlays(overlays);
            let owner = cx.modal_scope();
            if owner != root.id() {
                cx.set_hit_target(owner);
            }
            root.handle_scroll_event(cx, event)
        })
    }

    /// [`Self::dispatch_pointer_event`] with the modifier keys held, which
    /// elements read from [`EventContext::modifiers`].
    pub fn dispatch_pointer_event_with(
        &mut self,
        event: &PointerEvent,
        modifiers: Modifiers,
    ) -> PointerDispatch {
        if let Some(dispatch) = self
            .devtools
            .as_mut()
            .and_then(|devtools| devtools.inspect_pointer(event))
        {
            return dispatch;
        }
        let (hit_target, overlays) =
            self.with_input_scene(|scene| (scene.hit_test(event.position), scene.overlay_stack()));
        let preview_moved = self.drag_follow_pointer(event);
        let dragging_now = self.is_dragging();
        if dragging_now {
            self.pointer_capture_target = None;
        }
        let dispatch_target = if dragging_now {
            None
        } else {
            self.pointer_dispatch_target(hit_target)
        };
        let previous_target = if dragging_now {
            None
        } else {
            self.previous_pointer_target(event.kind)
        };
        let dismissed = self.dismiss_light_overlays(event, &overlays, dispatch_target);

        let ((stopped, cursor, claimed), redraw_requested) =
            self.with_event_context(|root, event_cx| {
                event_cx.set_hit_target(dispatch_target);
                event_cx.set_previous_hit_target(previous_target);
                event_cx.set_overlays(overlays);
                event_cx.set_modifiers(modifiers);
                // A new press must be claimed by its own recipient.
                if event.kind == PointerEventKind::Down
                    && let Some(capture) = event_cx.pointer_capture
                {
                    capture.set(None);
                }
                let stopped = root.dispatch_pointer_event(event_cx, event).is_stopped();
                (
                    stopped,
                    event_cx.cursor(),
                    event_cx.pointer_capture.and_then(Cell::get),
                )
            });
        let preview_ended = self.drag_end_on_release(event);
        if self.is_dragging() {
            self.cursor = Cursor::Grabbing;
        } else if matches!(event.kind, PointerEventKind::Move) {
            self.cursor = cursor.unwrap_or_default();
        } else if let Some(next_cursor) = cursor {
            self.cursor = next_cursor;
        }

        self.update_pointer_tracking(event.kind, stopped, dispatch_target, hit_target);
        if event.kind == PointerEventKind::Down
            && stopped
            && let Some(capture) = &mut self.pointer_capture_target
        {
            capture.claimed = claimed == Some(capture.target);
        }

        PointerDispatch {
            stopped,
            redraw_requested: redraw_requested || preview_moved || preview_ended || dismissed,
        }
    }

    pub fn handle_window_event(&mut self, event: &Event) -> bool {
        self.root.handle_window_event(event)
    }
}

fn apply_accessibility_bounds(
    node: &mut crate::core::accessibility::AccessibilityNode,
    inherited: Bounds,
    bounds_by_id: &FastMap<ElementId, Bounds>,
) {
    let bounds = node
        .a11y_bounds()
        .or_else(|| bounds_by_id.get(&node.a11y_id()).copied())
        .unwrap_or(inherited);
    node.set_a11y_bounds(bounds);
    for child in node.a11y_children_mut() {
        apply_accessibility_bounds(child, bounds, bounds_by_id);
    }
}

#[cfg(test)]
mod tests;
