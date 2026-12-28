//! Overlays at the window level: a press outside a light-dismiss overlay
//! closes it, and focus moves around modal overlays as the WAI-ARIA modal
//! dialog pattern has it: opening one moves focus into it, Tab stays inside
//! it (see [`crate::core::action`]), and closing it gives focus back to the
//! element that had it when the modal opened.

use super::Presenter;
use crate::core::ElementId;
use crate::core::action::{can_refocus, focus_order, scope_contains, sync_focus};
use crate::core::geometry::Bounds;
use crate::elements::Element;
use crate::elements::element::{PointerEvent, PointerEventKind};
use crate::renderer::Overlay;
use std::rc::Rc;

impl<E> Presenter<E> {
    /// The window the last layout filled, which overlays are placed against.
    pub(super) fn window_bounds(&self) -> Bounds {
        let size = self.laid_out_viewport;
        Bounds::from_xywh(0.0, 0.0, size.width, size.height)
    }
}

impl<E> Presenter<E>
where
    E: Element,
{
    /// Before a press is dispatched, let the owners of light-dismiss overlays
    /// it lands outside of see it as a press outside, so they close even when
    /// the control it lands on takes it. Focus is left as it was. Returns
    /// whether that asked for a redraw.
    pub(super) fn dismiss_light_overlays(
        &mut self,
        event: &PointerEvent,
        overlays: &Option<Rc<[Overlay]>>,
        target: Option<ElementId>,
    ) -> bool {
        let light = overlays
            .as_deref()
            .is_some_and(|overlays| overlays.iter().any(|overlay| overlay.light_dismiss));
        // Without a target every element sees the press anyway.
        if !light || target.is_none() || event.kind != PointerEventKind::Down {
            return false;
        }
        let overlays = overlays.clone();
        let (_, redraw) = self.with_event_context(|root, event_cx| {
            let focused = *event_cx.focused;
            event_cx.set_overlays(overlays);
            event_cx.set_hit_target(target);
            event_cx.set_dismiss_target(target);
            root.dispatch_pointer_event(event_cx, event);
            *event_cx.focused = focused;
        });
        redraw
    }

    /// Move focus for the modals the frame just painted opened or closed.
    /// Returns whether focus moved, so the frame must be painted again.
    pub(crate) fn sync_modal_focus(&mut self, previous_focus: Option<ElementId>) -> bool {
        let modals: Vec<ElementId> = self
            .scene
            .overlays()
            .iter()
            .filter(|overlay| overlay.modal)
            .map(|overlay| overlay.owner)
            .collect();
        let mut next = self.focused_element;
        // A single dispatch can enter a new dialog and dismiss it before
        // its first paint. Its hidden control cannot keep keyboard focus.
        if next != previous_focus && next.is_some_and(|id| !self.root.contains_id(id)) {
            let scope = self.modal_openers.last().map(|&(modal, _)| modal);
            next = previous_focus.filter(|id| can_refocus(&self.root, *id, scope));
        }
        if modals.is_empty() && self.modal_openers.is_empty() && next == self.focused_element {
            return false;
        }

        // Closed modals hand focus back to whoever had it before the first of them.
        let mut opener = None;
        let mut closed_modals = Vec::new();
        while let Some(&(modal, had_focus)) = self.modal_openers.last() {
            if modals.contains(&modal) {
                break;
            }
            self.modal_openers.pop();
            closed_modals.push(modal);
            opener = Some(had_focus);
        }
        // A modal removed from below the top cannot restore focus yet. Pass
        // its opener to the next surviving modal, keeping the earliest opener
        // (including an explicit lack of focus) across consecutive removals.
        let mut inherited_opener = None;
        self.modal_openers.retain_mut(|(modal, had_focus)| {
            if !modals.contains(modal) {
                closed_modals.push(*modal);
                inherited_opener.get_or_insert(*had_focus);
                return false;
            }
            if let Some(inherited) = inherited_opener.take() {
                *had_focus = inherited;
            }
            true
        });
        // Focus may already be inside a dialog opening this frame. Keep the
        // requested control as its destination and remember where to return.
        let requested_modal = next.and_then(|focused| {
            modals.iter().rev().copied().find(|&modal| {
                !self.modal_openers.iter().any(|&(open, _)| open == modal)
                    && scope_contains(&self.root, modal, focused)
            })
        });
        if let Some(opener) = opener
            && (requested_modal.is_some()
                || next.is_none_or(|focused| {
                    !self.root.contains_id(focused) || closed_modals.contains(&focused)
                }))
        {
            // A replacement inherits the closed dialog's opener.
            let remaining_modal = self.modal_openers.last().map(|&(modal, _)| modal);
            next = opener.filter(|opener| can_refocus(&self.root, *opener, remaining_modal));
        } else if requested_modal.is_some() {
            next = previous_focus;
        }

        // Each new layer gets a focus target, even when a higher one opens
        // in the same frame. Under a surviving dialog, update its return
        // target instead of taking focus out of that dialog.
        for (index, &modal) in modals.iter().enumerate() {
            if self.modal_openers.iter().any(|&(open, _)| open == modal) {
                continue;
            }
            let index = index.min(self.modal_openers.len());
            let target = self
                .modal_openers
                .get_mut(index)
                .map(|(_, opener)| opener)
                .unwrap_or(&mut next);
            let opener = *target;
            // Keep an explicit focus request for a later layer; the lower
            // layers' temporary targets must never overwrite that request.
            let requested = self
                .focused_element
                .filter(|_| requested_modal == Some(modal));
            *target = requested
                .or_else(|| {
                    focus_order(&self.root, opener, Some(modal))
                        .and_then(|order| order.first().copied())
                })
                .or(Some(modal));
            self.modal_openers.insert(index, (modal, opener));
        }

        if next == self.focused_element {
            return false;
        }
        // Blur first, so the old element's on_blur runs before the new one's on_focus.
        if self.focused_element.is_some() {
            self.focused_element = None;
            self.with_event_context(|root, event_cx| sync_focus(root, event_cx));
        }
        self.focused_element = next;
        if next.is_some() {
            self.with_event_context(|root, event_cx| sync_focus(root, event_cx));
        }
        self.scene_dirty = true;
        true
    }
}
