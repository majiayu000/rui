//! Paint, event routing, accessibility, and retained-flag helpers for [`AnyElement`].

use super::*;

impl AnyElement {
    /// See [`refresh_views`]. Subtrees without views are passed by.
    pub(crate) fn refresh_views(
        &mut self,
        app: &mut crate::core::app::AppContext,
        dirty: &DirtyViews<'_>,
    ) -> bool {
        if !self.paint_record.contains_views() {
            return false;
        }
        if dirty.is_empty() && !self.paint_record.has_unrendered_views() {
            return false;
        }
        let changed = refresh_views(&mut *self.inner, app, dirty);
        self.paint_record.clear_unrendered_views();
        if changed {
            // Something inside was rendered again: lay out and paint it anew.
            self.layout_record = None;
            self.paint_record.set(None);
            self.sync_cleanup_flag();
        }
        changed
    }

    /// Identity given to this element by the last layout: the same for the
    /// same element in every rebuild. `None` before the first layout.
    #[inline]
    pub fn stable_id(&self) -> Option<ElementId> {
        self.paint_record.has_stable_id.then_some(self.stable_id)
    }

    pub fn paint(&mut self, cx: &mut PaintContext) {
        if !cx.memo {
            // Nothing a frame leaves out registers a hit region; see `with_viewport`.
            if cx.unseen_reach(&*self.inner).is_some() {
                return;
            }
            // A selection scope collects its text in a paint of its own.
            if cx.scene.selection.is_some() {
                crate::elements::selection::collect_leaf(&mut *self.inner, cx);
            }
            if let Some(inspection) = cx.inspection {
                inspection.enter(self, cx.bounds, cx.scene.visible_bounds_for(cx.bounds));
                self.inner.paint(cx);
                inspection.exit();
                return;
            }
            self.inner.paint(cx);
            return;
        }
        let origin = cx.bounds.origin;
        let Some(unrounded) = cx.unrounded else {
            self.paint_record.set(None);
            self.inner.paint(cx);
            return;
        };
        let previous = self
            .paint_record
            .take()
            .filter(|(frame, _)| *frame == cx.scene.previous_records_frame())
            .and_then(|(frame, index)| cx.scene.paint_record(frame, index));
        if let Some(record) = previous
            && record.unrounded_size == unrounded.size
            && let (dx, dy) = (origin.x - record.origin.x, origin.y - record.origin.y)
            // Rounding inside the subtree repeats only after a whole-pixel move.
            && unrounded.origin.x - record.unrounded_origin.x == dx
            && unrounded.origin.y - record.unrounded_origin.y == dy
        {
            // It would draw what it drew, moved: nothing of that is seen.
            let mut reach = record.reach;
            reach.origin.x += dx;
            reach.origin.y += dy;
            let seen = cx.viewport.is_none_or(|viewport| {
                let visible = match cx.scene.current_clip() {
                    Some(clip) => clip.intersection(&viewport),
                    None => Some(viewport),
                };
                visible.is_some_and(|visible| reach.intersects(&visible))
            });
            let replayed = if !seen {
                Some(0..0)
            } else if record.painted {
                cx.scene
                    .replay(record.start as usize..record.end as usize, dx, dy)
            } else {
                None
            };
            if let Some(primitives) = replayed {
                // Its accessibility regions move with what it drew; one left
                // out keeps none, and its nodes take their parent's bounds.
                let regions = if seen {
                    cx.scene.replay_accessibility_regions(
                        record.regions_start as usize..record.regions_end as usize,
                        dx,
                        dy,
                    )
                } else {
                    let at = cx.scene.accessibility_region_count();
                    at..at
                };
                let index = cx.scene.record(PaintRecord {
                    // A subtree left out has no range to replay next time.
                    painted: seen,
                    replayed: true,
                    start: primitives.start as u32,
                    end: primitives.end as u32,
                    regions_start: regions.start as u32,
                    regions_end: regions.end as u32,
                    origin,
                    unrounded_origin: unrounded.origin,
                    unrounded_size: unrounded.size,
                    reach,
                });
                self.paint_record.set(Some((cx.scene.records_frame(), index)));
                return;
            }
        }
        if let Some(reach) = cx.unseen_reach(&*self.inner) {
            // Left out as a replay leaves out what is not seen, so the next
            // frame can pass it by the same way.
            if self.is_paint_pure() {
                let start = cx.scene.len() as u32;
                let regions = cx.scene.accessibility_region_count() as u32;
                let index = cx.scene.record(PaintRecord {
                    painted: false,
                    replayed: true,
                    start,
                    end: start,
                    regions_start: regions,
                    regions_end: regions,
                    origin,
                    unrounded_origin: unrounded.origin,
                    unrounded_size: unrounded.size,
                    reach,
                });
                self.paint_record.set(Some((cx.scene.records_frame(), index)));
            }
            return;
        }
        let start = cx.scene.len();
        // Hit regions keep a paint order that a replay cannot reproduce;
        // accessibility regions are replayed with the primitives.
        let hits = cx.scene.hit_region_count();
        let regions = cx.scene.accessibility_region_count();
        let layers = cx.scene.layers().len();
        self.inner.paint(cx);
        let frame = cx.scene.records_frame();
        let scene = &*cx.scene;
        let replayable = self.is_paint_pure()
            && scene.hit_region_count() == hits
            && scene.layers().len() == layers
            && self.children().iter().all(|child| {
                child.paint_record.get().is_some_and(|(at, index)| {
                    at == frame
                        && scene
                            .paint_record(at, index)
                            .is_some_and(|record| record.painted)
                })
            });
        if replayable {
            let index = cx.scene.record(PaintRecord {
                painted: true,
                replayed: false,
                start: start as u32,
                end: cx.scene.len() as u32,
                regions_start: regions as u32,
                regions_end: cx.scene.accessibility_region_count() as u32,
                origin,
                unrounded_origin: unrounded.origin,
                unrounded_size: unrounded.size,
                reach: self.painted_reach(cx.scene, start),
            });
            self.paint_record.set(Some((frame, index)));
        }
    }

    /// What the primitives this element painted from `start` reach: each
    /// child's recorded reach, and the primitives between children, so a
    /// primitive is measured once however deep it is painted. Children must
    /// all have painted records of this frame.
    fn painted_reach(&self, scene: &Scene, start: usize) -> Bounds {
        let (mut reach, mut at) = (Bounds::default(), start);
        for child in self.children() {
            let record = child
                .paint_record
                .get()
                .and_then(|(frame, index)| scene.paint_record(frame, index));
            let Some(record) = record.filter(|record| record.start as usize >= at) else {
                return scene.reach_of(start..scene.len());
            };
            reach = reach
                .union(&scene.reach_of(at..record.start as usize))
                .union(&record.reach);
            at = record.end as usize;
        }
        reach.union(&scene.reach_of(at..scene.len()))
    }

    /// Frame and index of the [`PaintRecord`] this element last left.
    pub(crate) fn paint_record_slot(&self) -> Option<(u64, u32)> {
        self.paint_record.get()
    }

    pub(crate) fn type_name(&self) -> &'static str {
        self.inner.type_name()
    }

    pub fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        self.inner.refresh_text_geometry(text_measurer)
    }

    pub fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        // A press can clear focus in any div it misses, so presses always go in.
        if !matches!(event.kind, PointerEventKind::Down) && self.pointer_inert() {
            return false;
        }
        let matches_current = cx
            .hit_target()
            .map(|target| self.contains_id(target))
            .unwrap_or(false);
        // A press outside a light-dismiss overlay reaches its owner first, as
        // a press outside, so it closes whatever the press lands on.
        if cx.is_dismiss_pass() {
            let owns_overlay = !matches_current
                && cx
                    .overlays()
                    .iter()
                    .any(|overlay| overlay.light_dismiss && self.contains_id(overlay.owner));
            return owns_overlay && {
                let stopped = self
                    .inner
                    .dispatch_pointer_event(&mut cx.for_blur_dispatch(), event)
                    .is_stopped();
                self.sync_cleanup_flag();
                stopped
            };
        }
        let matches_previous = match (cx.previous_hit_target(), cx.hit_target()) {
            (Some(prev), Some(curr)) if prev == curr => matches_current,
            (Some(prev), _) => self.contains_id(prev),
            (None, _) => false,
        };

        // Outside the viewport clip: never start new presses, but still forward
        // Move/Up (and focused Downs for blur) so unregistered pressed/hovered
        // controls can clear state even when Presenter filters to an unrelated
        // scene hit_target. In-viewport Move/Up filtered to an unrelated
        // registered target also need suppressed cleanup — otherwise a press on
        // an unregistered control sticks when released over a sibling hit
        // region. Always deliver those cleanups with forced outside
        // containment so background Div::on_click / hover cannot activate under
        // a registered overlay. Focus delivery is Down-only blur: never treat
        // focused Move/Up/Down as activatable hits through an overlay.
        let delivers_for_focus = cx
            .focused_id()
            .map(|id| self.contains_id(id))
            .unwrap_or(false);
        let outside_hit_region = cx.pointer_outside_hit_region(event.position);
        let focus_blur_delivery =
            delivers_for_focus && matches!(event.kind, PointerEventKind::Down);
        let needs_move_up_cleanup =
            matches!(event.kind, PointerEventKind::Move | PointerEventKind::Up)
                && ((cx.has_hit_filter() && !matches_current && !matches_previous)
                    || outside_hit_region)
                && self.needs_pointer_cleanup();
        let filtered_pointer_cleanup = needs_move_up_cleanup
            && cx.has_hit_filter()
            && !matches_current
            && !matches_previous;
        let is_cleanup = needs_move_up_cleanup || focus_blur_delivery;

        if cx.has_hit_filter() && !matches_current && !matches_previous && !is_cleanup {
            return false;
        }

        if outside_hit_region && !is_cleanup {
            return false;
        }

        // Force outside containment for overlay focus blur and for filtered
        // Move/Up cleanup so in-viewport releases over an unrelated registered
        // hit clear pressed/hover without activating. Do not suppress normal
        // focused Downs that are not hit-filter bypasses.
        let force_outside = filtered_pointer_cleanup
            || (focus_blur_delivery
                && cx.has_hit_filter()
                && !matches_current
                && !matches_previous);
        let mut dispatch_cx = if force_outside {
            cx.for_blur_dispatch()
        } else {
            cx.for_pointer_dispatch(event.position)
        };
        let stopped = self
            .inner
            .dispatch_pointer_event(&mut dispatch_cx, event)
            .is_stopped();
        self.sync_cleanup_flag();
        stopped
    }

    pub fn handle_scroll_event(&mut self, cx: &mut EventContext, event: &ScrollEvent) -> bool {
        if self.pointer_inert() {
            return false;
        }
        self.inner.handle_scroll_event(cx, event)
    }

    /// Whether the last layout found nothing in the subtree that reacts to
    /// pointer moves, releases or scrolls.
    pub(crate) fn pointer_inert(&self) -> bool {
        self.layout_record
            .as_ref()
            .is_some_and(|record| record.pointer_inert)
    }

    pub fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        self.inner.handle_key_event(cx, event)
    }

    pub fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        self.inner.dispatch_action(cx, action)
    }

    pub fn handle_text_input_event(
        &mut self,
        cx: &mut EventContext,
        event: &TextInputEvent,
    ) -> bool {
        self.inner.handle_text_input_event(cx, event)
    }

    pub fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        self.inner.handle_text_input_command(cx, command)
    }

    pub fn text_input_snapshot(&self, focused: ElementId) -> Option<TextInputSnapshot> {
        self.inner.text_input_snapshot(focused)
    }

    pub fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        self.inner.handle_window_event(event)
    }

    pub fn id(&self) -> Option<ElementId> {
        self.inner.id()
    }

    #[inline]
    pub fn contains_id(&self, id: ElementId) -> bool {
        if self.paint_record.is_leaf_div() && self.paint_record.has_stable_id {
            return if self.paint_record.has_explicit_id() {
                self.stable_id == id
            } else {
                self.inner.id() == Some(id)
            };
        }
        if self.paint_record.is_simple_leaf() && self.paint_record.has_stable_id {
            return self.stable_id == id || self.inner.id() == Some(id);
        }
        self.inner.contains_id(id)
    }

    #[inline]
    pub(crate) fn is_simple_leaf(&self) -> bool {
        self.paint_record.is_simple_leaf()
    }

    #[inline]
    pub(crate) fn is_keyed(&self) -> bool {
        self.paint_record.is_keyed()
    }

    #[inline]
    pub(crate) fn leaf_target_id(&self) -> Option<ElementId> {
        if self.paint_record.is_leaf_div() {
            self.explicit_id_fast()
        } else {
            self.inner.id()
        }
    }

    #[inline]
    pub(crate) fn contains_views_flag(&self) -> bool {
        self.paint_record.contains_views()
    }

    #[inline]
    pub(crate) fn has_unrendered_views_flag(&self) -> bool {
        self.paint_record.has_unrendered_views()
    }

    #[inline]
    pub(crate) fn single_direct_view_id(&self) -> Option<crate::core::entity::EntityId> {
        if !self.paint_record.contains_views() || self.paint_record.has_unrendered_views() {
            return None;
        }
        if self.paint_record.flags & SLOT_IS_VIEW != 0 {
            return crate::elements::view_element::single_rendered_view_of(&*self.inner);
        }
        None
    }

    #[inline]
    pub(crate) fn is_paint_pure(&self) -> bool {
        self.layout_record
            .as_ref()
            .is_some_and(|record| record.paint_pure)
    }

    #[inline]
    pub(crate) fn hit_layout_pure_subtree(&self) -> bool {
        if let Some(record) = self.layout_record.as_ref() {
            record.hit_layout_pure
        } else {
            self.inner.hit_layout_pure_subtree()
        }
    }

    #[inline]
    pub(crate) fn state_paint_pure_subtree(&self) -> bool {
        if let Some(record) = self.layout_record.as_ref() {
            record.state_paint_pure
        } else {
            self.inner.state_paint_pure_subtree()
        }
    }

    #[inline]
    pub(crate) fn chunk_layout_info(
        &self,
        epoch: u64,
        child_index: u32,
        text_style: &Rc<TextStyle>,
        expected_node: NodeId,
    ) -> (bool, bool, bool, bool, bool, Option<(u32, u32)>) {
        let Some(record) = &self.layout_record else {
            return (
                false,
                false,
                self.inner.hit_layout_pure_subtree(),
                self.inner.state_paint_pure_subtree(),
                false,
                None,
            );
        };
        let valid = record.epoch == epoch
            && record.child_index == child_index
            && record.last == expected_node
            && self.paint_record.has_stable_id
            && Rc::ptr_eq(&record.text_style, text_style)
            && (!self.paint_record.has_explicit_id() || self.inner.id() == Some(self.stable_id));
        (
            true,
            record.paint_pure,
            record.hit_layout_pure,
            record.state_paint_pure,
            record.pointer_inert,
            valid.then_some((record.start, record.end)),
        )
    }

    #[inline]
    pub(crate) fn kept_at_index(
        &self,
        epoch: u64,
        child_index: u32,
        expected_node: NodeId,
    ) -> bool {
        let Some(record) = &self.layout_record else {
            return false;
        };
        record.epoch == epoch
            && record.child_index == child_index
            && record.last == expected_node
            && self.paint_record.has_stable_id
    }

    #[inline]
    pub(crate) fn explicit_id_fast(&self) -> Option<ElementId> {
        if self.paint_record.has_explicit_id() {
            self.stable_id().or_else(|| self.inner.id())
        } else {
            None
        }
    }

    #[inline]
    pub(crate) fn needs_pointer_cleanup(&self) -> bool {
        self.paint_record.may_need_cleanup()
    }

    /// Fast pre-bounds check for `Move`/`Up` under an active hit filter.
    #[inline]
    pub(crate) fn matches_hit_filter_or_cleanup(&self, cx: &EventContext) -> bool {
        cx.hit_target().is_some_and(|target| self.contains_id(target))
            || cx
                .previous_hit_target()
                .is_some_and(|target| self.contains_id(target))
            || self.needs_pointer_cleanup()
    }

    pub fn children(&self) -> &[AnyElement] {
        self.inner.children()
    }

    pub(crate) fn accessibility_nodes(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Vec<AccessibilityNode>, AccessibilityError> {
        self.inner.accessibility_nodes(cx)
    }
}

/// Keep `previous` instead of `next`, built at the same place in the next
/// tree, when it lays out and paints the same: the caller then keeps
/// `previous`. When it does not, the children of `next` that match are swapped
/// for the previous ones, with the layout and paint they already did.
///
/// Only [`Capabilities::pure`] elements can be kept whole. All matching
/// container types pair their structural children through [`reconcile_children`],
/// so an interactive wrapper does not discard an unchanged child view.
pub fn reconcile(next: &mut dyn Element, previous: &mut dyn Element) -> bool {
    let kind = (*next).type_id();
    if kind != (*previous).type_id() {
        return false;
    }
    if kind == TypeId::of::<crate::elements::Div>() {
        let next_div = (next as &mut dyn Any)
            .downcast_mut::<crate::elements::Div>()
            .unwrap();
        let prev_div = (previous as &mut dyn Any)
            .downcast_mut::<crate::elements::Div>()
            .unwrap();
        return next_div.reconcile_div(prev_div);
    }
    if kind == TypeId::of::<crate::elements::Text>() {
        let next_text = (next as &mut dyn Any)
            .downcast_ref::<crate::elements::Text>()
            .unwrap();
        let prev_text = (previous as &mut dyn Any)
            .downcast_ref::<crate::elements::Text>()
            .unwrap();
        return next_text.same_props_text(prev_text);
    }
    // A view's child is what it rendered, not what was built: the same view
    // keeps it, and a refresh renders it again when it changed.
    if kind == TypeId::of::<crate::elements::ViewElement>() {
        return next.same_props(previous);
    }
    if kind == TypeId::of::<crate::elements::VirtualList>() {
        let next = (next as &mut dyn Any)
            .downcast_mut::<crate::elements::VirtualList>()
            .unwrap();
        let previous = (previous as &mut dyn Any)
            .downcast_mut::<crate::elements::VirtualList>()
            .unwrap();
        next.take_previous_rows_from(previous);
        return false;
    }
    if kind == TypeId::of::<crate::elements::VariableList>() {
        let next = (next as &mut dyn std::any::Any)
            .downcast_mut::<crate::elements::VariableList>()
            .unwrap();
        let previous = (previous as &mut dyn std::any::Any)
            .downcast_mut::<crate::elements::VariableList>()
            .unwrap();
        next.take_rows_from(previous);
        return false;
    }
    let pure = next.capabilities().pure;
    // What a pure element shows never depends on events, so it has no
    // transient state to carry.
    if !pure {
        if let (Some(next), Some(previous)) = (
            (next as &mut dyn Any).downcast_mut::<crate::elements::Input>(),
            (previous as &mut dyn Any).downcast_mut::<crate::elements::Input>(),
        ) {
            next.reconcile_editing_state(previous);
        } else if let (Some(next), Some(previous)) = (
            (next as &mut dyn Any).downcast_mut::<crate::elements::TextArea>(),
            (previous as &mut dyn Any).downcast_mut::<crate::elements::TextArea>(),
        ) {
            next.reconcile_editing_state(previous);
        } else if let (Some(next), Some(previous)) = (
            (next as &mut dyn Any).downcast_mut::<crate::elements::ScrollView>(),
            (previous as &mut dyn Any).downcast_ref::<crate::elements::ScrollView>(),
        ) {
            next.reconcile_scroll_state(previous);
        } else if let (Some(next), Some(previous)) = (
            (next as &mut dyn Any).downcast_mut::<crate::elements::SelectionScope>(),
            (previous as &mut dyn Any).downcast_mut::<crate::elements::SelectionScope>(),
        ) {
            next.reconcile_selection(previous);
        } else {
            crate::advanced_ui::reconcile_transient_state(kind, next, previous);
        }
    }
    // Properties can only justify keeping two pure instances. An interactive
    // container still participates in child reconciliation below.
    let props = pure && previous.capabilities().pure && next.same_props(previous);
    let (children, old_children) = (next.children_mut(), previous.children_mut());
    // Children are paired whether or not the props match, so the ones that
    // match are kept either way.
    let same = reconcile_children(children, old_children) && props;
    if same {
        // `previous` is kept whole, so it gets its own children back.
        for (child, old) in children.iter_mut().zip(old_children.iter_mut()) {
            std::mem::swap(child, old);
        }
    } else if let (Some(next_container), Some(prev_container)) = (
        (next as &mut dyn Any).downcast_mut::<crate::advanced_ui::Container>(),
        (previous as &mut dyn Any).downcast_mut::<crate::advanced_ui::Container>(),
    ) {
        next_container.adopt_retained_from(prev_container, props);
    } else if let (Some(next_flex), Some(prev_flex)) = (
        (next as &mut dyn Any).downcast_mut::<crate::advanced_ui::Flex>(),
        (previous as &mut dyn Any).downcast_mut::<crate::advanced_ui::Flex>(),
    ) {
        next_flex.adopt_retained_from(prev_flex, props);
    }
    same
}

/// Render the views placed in `element`'s subtree that are in `dirty` or have
/// not rendered yet. Returns whether anything below changed, so what was laid
/// out and painted for it is not reused.
pub(crate) fn refresh_views(
    element: &mut dyn Element,
    app: &mut crate::core::app::AppContext,
    dirty: &DirtyViews<'_>,
) -> bool {
    if let Some(view) = (element as &mut dyn Any).downcast_mut::<crate::elements::ViewElement>() {
        return view.refresh(app, dirty);
    }
    if let Some(div) = (element as &mut dyn Any).downcast_mut::<crate::elements::Div>() {
        return div.refresh_views_div(app, dirty);
    }
    let mut changed = false;
    for child in element.children_mut() {
        changed |= child.refresh_views(app, dirty);
    }
    changed
}

