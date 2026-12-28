//! Applying the focus changes app code asked for to the presented tree, and
//! moving focus with the window as it loses and gets back key status.

use super::Presenter;
use crate::core::ElementId;
use crate::core::action::{can_refocus, sync_focus};
use crate::core::app::AppContext;
use crate::core::app::FocusRequest;
use crate::core::event::{Event, FocusEvent};
use crate::elements::Element;

impl<E> Presenter<E>
where
    E: Element,
{
    // Layout can replace a modal before paint. Only collect input geometry
    // when there is a focus target to check.
    fn can_focus_now(&mut self, id: ElementId) -> bool {
        let modal = self.with_input_scene(Self::accessibility_modal);
        can_refocus(self.root(), id, modal)
    }

    /// Apply the focus change asked for with `AppContext::focus` or `blur`, and
    /// let the elements that gain or lose focus react. Returns whether the
    /// focus changed.
    pub(crate) fn apply_focus_request(&mut self, context: &mut AppContext) -> bool {
        let next = match context.take_focus_request() {
            None => return false,
            Some(FocusRequest::Blur) => None,
            Some(FocusRequest::Focus(id)) if self.can_focus_now(id) => Some(id),
            Some(FocusRequest::Focus(id)) => {
                log::error!(
                    "focus asked for element {id:?}, which is not focusable in this window"
                );
                return false;
            }
        };
        // App code chose the focus, so the window's return must not undo it.
        self.focus_before_blur = None;
        if self.focused_element() == next {
            return false;
        }
        // Blur first, so the old element's on_blur runs before the new one's on_focus.
        if self.focused_element().is_some() {
            self.set_focused_element(None);
            self.with_event_context(|root, event_cx| {
                event_cx.transferring_focus = next.is_some();
                sync_focus(root, event_cx);
            });
        }
        if next.is_some() {
            self.set_focused_element(next);
            self.with_event_context(|root, event_cx| sync_focus(root, event_cx));
        }
        true
    }

    /// Tell the tree that the window lost or got back key status, and move
    /// focus with it, as AppKit's first responder, browsers and GPUI do.
    ///
    /// Losing key status blurs the focused element, so it paints no ring or
    /// caret and takes no keys while another window has them, and remembers
    /// it. Getting key status back focuses that element again, unless
    /// something has focus by then or the element can no longer take it: it
    /// left the tree, was disabled, or is outside a modal that opened.
    /// Returns whether the tree handled the window event, as
    /// [`Self::handle_window_event`] does.
    pub(crate) fn handle_window_focus(&mut self, focused: bool) -> bool {
        if !focused {
            if self.drag.borrow().is_some() {
                self.cancel_drag();
            }
            self.pointer_capture_target = None;
            self.last_pointer_hit_target = None;
            self.cursor = crate::core::event::Cursor::Default;
            if let Some(id) = self.focused_element() {
                self.focus_before_blur = Some(id);
                self.set_focused_element(None);
                self.with_event_context(|root, event_cx| sync_focus(root, event_cx));
            }
            return self.handle_window_event(&Event::Blur(FocusEvent { focused: false }));
        }
        let handled = self.handle_window_event(&Event::Focus(FocusEvent { focused: true }));
        if let Some(id) = self.focus_before_blur.take()
            && self.focused_element().is_none()
            && self.can_focus_now(id)
        {
            self.set_focused_element(Some(id));
            self.with_event_context(|root, event_cx| sync_focus(root, event_cx));
        }
        handled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advanced_ui::dialog;
    use crate::core::event::{KeyCode, KeyEvent, Modifiers};
    use crate::core::geometry::Size;
    use crate::elements::{Div, div, input};
    use crate::testing::mount;
    use std::cell::Cell;

    const SIZE: Size = Size::new(480.0, 320.0);
    const FIELD: ElementId = ElementId(31);
    const INVALID: ElementId = ElementId(32);
    const DISABLED: ElementId = ElementId(33);
    const INSIDE: ElementId = ElementId(34);

    fn form(open: bool) -> Div {
        div()
            .flex_col()
            .child(input().id(INVALID)) // no accessible name
            .child(input().id(FIELD).accessibility_label("Name"))
            .child(
                input()
                    .id(DISABLED)
                    .accessibility_label("Locked")
                    .disabled(true),
            )
            .child(dialog("Options", input().id(INSIDE).accessibility_label("Search")).open(open))
    }

    #[test]
    fn app_focus_and_window_return_ignore_an_unrelated_broken_input() {
        let mut session = mount(SIZE, |_| form(false)).unwrap();
        assert!(session.accessibility_tree().is_err());
        session.app_context_mut().focus(FIELD);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(FIELD));
        assert_eq!(session.app_context().focused(), Some(FIELD));
        session.dispatch_window_event(&Event::Blur(FocusEvent { focused: false }));
        assert_eq!(session.focused_element(), None);
        session.dispatch_window_event(&Event::Focus(FocusEvent { focused: true }));
        assert_eq!(session.focused_element(), Some(FIELD));
        assert!(
            session
                .dispatch_key_event(&KeyEvent::new(KeyCode::X, Modifiers::none()).with_char('x'))
        );
        // A targeted focus check must not hide the error from publication.
        assert!(session.accessibility_tree().is_err());
    }

    #[test]
    fn focus_still_rejects_broken_disabled_hidden_and_missing_targets() {
        let mut session = mount(SIZE, |_| form(false)).unwrap();
        session.request_focus(Some(FIELD));
        for target in [INVALID, DISABLED, INSIDE, ElementId(99)] {
            session.app_context_mut().focus(target);
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(FIELD), "{target:?}");
        }
    }

    #[test]
    fn focus_with_a_broken_sibling_stays_inside_the_modal() {
        let mut session = mount(SIZE, |_| form(true)).unwrap();
        session.app_context_mut().focus(INSIDE);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(INSIDE));
        session.app_context_mut().focus(FIELD);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(INSIDE));
    }

    #[test]
    fn opening_a_modal_with_a_broken_sibling_keeps_its_requested_target_and_opener() {
        let observed = [false, true].map(|direct| {
            let open = Cell::new(false);
            let mut session = mount(SIZE, |_| form(open.get())).unwrap();
            session.request_focus(Some(FIELD));
            session.frame().unwrap();
            open.set(true);
            session.app_context_mut().request_rebuild();
            if direct {
                // A platform focus change bypasses AppContext's request checks.
                session.request_focus(Some(INSIDE));
            } else {
                session.app_context_mut().focus(INSIDE);
            }
            session.frame().unwrap();
            let destination = session.focused_element();
            open.set(false);
            session.app_context_mut().request_rebuild();
            session.frame().unwrap();
            (destination, session.focused_element())
        });
        assert_eq!(observed, [(Some(INSIDE), Some(FIELD)); 2]);
    }
}
