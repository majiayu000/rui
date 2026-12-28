//! A winit IME session belongs to the editor for which the window enabled it.

use crate::core::ElementId;
use crate::core::presenter::Presenter;
use crate::core::text_editing::{TextInputCommand, TextInputSnapshot, TextRange, Utf16TextRange};
use crate::elements::element::Element;
use crate::platform::frame_driver::{
    dispatch_text_input_event_to, dispatch_text_input_with_selection,
};
use winit::event::Ime;

#[derive(Clone, Copy)]
pub(super) enum ImeSession {
    Inactive,
    Waiting(ElementId),
    Active(ElementId),
    Composing(ElementId),
}

impl ImeSession {
    fn owner(self) -> Option<ElementId> {
        match self {
            Self::Inactive => None,
            Self::Waiting(id) | Self::Active(id) | Self::Composing(id) => Some(id),
        }
    }

    // An editor can revoke and restore editing before the next window sync.
    // A custom editor may handle preedit outside the text it reports.
    fn invalidated(self, id: ElementId, text: &TextInputSnapshot) -> bool {
        match text.editable {
            None => false,
            Some(false) => self.owner() == Some(id),
            Some(true) => {
                matches!(self, Self::Composing(owner) if owner == id)
                    && text.composition().is_none()
            }
        }
    }

    pub(super) fn sync_focus<E: Element>(
        &mut self,
        presenter: &mut Presenter<E>,
    ) -> (Option<(ElementId, TextInputSnapshot)>, bool) {
        let focused = presenter.focused_element().and_then(|id| {
            let text = presenter.root().text_input_snapshot(id)?;
            if self.invalidated(id, &text) {
                *self = Self::Inactive;
            }
            (text.editable != Some(false)).then_some((id, text))
        });
        let (_, redraw) =
            self.release_if_focus_changed(presenter, focused.as_ref().map(|(id, _)| *id));
        (focused, redraw)
    }

    pub(super) fn release_if_focus_changed<E: Element>(
        &mut self,
        presenter: &mut Presenter<E>,
        focused: Option<ElementId>,
    ) -> (bool, bool) {
        let Some(owner) = self.owner() else {
            return (false, false);
        };
        if Some(owner) == focused {
            return (false, false);
        }
        let snapshot = presenter.root().text_input_snapshot(owner);
        let (handled, redraw) = cancel_composition(presenter, owner, snapshot);
        *self = Self::Inactive;
        (true, handled || redraw)
    }

    pub(super) fn dispatch<E: Element>(
        &mut self,
        presenter: &mut Presenter<E>,
        event: &Ime,
    ) -> (bool, bool) {
        let Some(owner) = self.owner() else {
            return (false, false);
        };
        if presenter.focused_element() != Some(owner) {
            return (false, false);
        }
        let snapshot = match (*self, event) {
            (Self::Waiting(_) | Self::Active(_), Ime::Enabled) => None,
            (Self::Waiting(_), _) => return (false, false),
            _ => presenter.root().text_input_snapshot(owner),
        };
        let invalidated = snapshot
            .as_ref()
            .is_some_and(|text| self.invalidated(owner, text));
        match event {
            Ime::Enabled => {
                if snapshot
                    .is_none_or(|text| text.editable != Some(false) && text.composition().is_none())
                {
                    *self = Self::Active(owner);
                }
                (false, false)
            }
            Ime::Disabled => {
                *self = Self::Waiting(owner);
                cancel_composition(presenter, owner, snapshot)
            }
            _ if invalidated => {
                // Ask the window to disable IME and wait for a fresh Enabled.
                *self = Self::Inactive;
                (false, true)
            }
            Ime::Preedit(text, _) if text.is_empty() => {
                *self = Self::Active(owner);
                cancel_composition(presenter, owner, snapshot)
            }
            Ime::Preedit(text, selection) => {
                let Some(snapshot) = snapshot else {
                    return (false, false);
                };
                let command = if snapshot.composition().is_some() {
                    TextInputCommand::UpdateComposition(text.clone())
                } else {
                    TextInputCommand::BeginComposition(text.clone())
                };
                let selection = selection.and_then(|(start, end)| {
                    let range = TextRange::new(start.min(end), start.max(end)).ok()?;
                    Utf16TextRange::from_text_range(text, range).ok()
                });
                let outcome =
                    dispatch_text_input_with_selection(presenter, owner, &command, selection);
                if outcome.0 && snapshot.editable.is_some() {
                    *self = Self::Composing(owner);
                }
                outcome
            }
            Ime::Commit(text) => {
                if snapshot.is_none() {
                    return (false, false);
                }
                drop(snapshot);
                let outcome = dispatch_text_input_event_to(
                    presenter,
                    owner,
                    &TextInputCommand::CommitComposition(text.clone()),
                );
                if outcome.0 {
                    *self = Self::Active(owner);
                }
                outcome
            }
        }
    }
}

fn cancel_composition<E: Element>(
    presenter: &mut Presenter<E>,
    owner: ElementId,
    snapshot: Option<TextInputSnapshot>,
) -> (bool, bool) {
    if snapshot.is_none_or(|text| text.composition().is_some()) {
        dispatch_text_input_event_to(presenter, owner, &TextInputCommand::CancelComposition)
    } else {
        (false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::Size;
    use crate::core::text_editing::TextSelection;
    use crate::elements::{div, input};

    #[test]
    fn a_same_batch_relock_cannot_replace_a_new_selection_with_old_ime_text() {
        use crate::elements::{Input, TextArea, text_area};

        fn check<E: Element + Default>(field: E, read_only: fn(E, bool) -> E, stale: &Ime) {
            let id = field.id().unwrap();
            let size = Size::new(320., 160.);
            let mut p = Presenter::with_root(size, field);
            p.set_focused_element(Some(id));
            p.layout(size).unwrap();
            let mut ime = ImeSession::Waiting(id);
            ime.dispatch(&mut p, &Ime::Enabled);
            let select =
                |end| TextInputCommand::SetAccessibilitySelection(TextSelection::new(0, end));
            assert!(dispatch_text_input_event_to(&mut p, id, &select(1)).0);
            assert!(ime.dispatch(&mut p, &Ime::Preedit("pin".into(), None)).0);
            assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "pinbc");

            let slot = p.root_mut();
            *slot = read_only(std::mem::take(slot), true);
            assert!(dispatch_text_input_event_to(&mut p, id, &select(3)).0);
            let slot = p.root_mut();
            *slot = read_only(std::mem::take(slot), false);
            assert!(!ime.dispatch(&mut p, stale).0);
            let snapshot = p.root().text_input_snapshot(id).unwrap();
            assert_eq!(snapshot.text(), "abc");
            assert_eq!(snapshot.selection(), TextSelection::new(0, 3));
            assert!(snapshot.composition().is_none());
        }

        for stale in [Ime::Preedit("ping".into(), None), Ime::Commit("拼".into())] {
            check(input().value("abc"), Input::read_only, &stale);
            check(text_area().value("abc"), TextArea::read_only, &stale);
        }
    }

    #[test]
    fn a_normal_preedit_clear_allows_a_commit_in_the_next_batch() {
        let id = ElementId::new();
        let mut p = Presenter::with_root(Size::new(320., 160.), input().id(id).value("原"));
        p.set_focused_element(Some(id));
        let mut ime = ImeSession::Waiting(id);
        ime.dispatch(&mut p, &Ime::Enabled);
        assert!(ime.dispatch(&mut p, &Ime::Preedit("pin".into(), None)).0);
        assert!(ime.dispatch(&mut p, &Ime::Preedit(String::new(), None)).0);
        assert!(ime.dispatch(&mut p, &Ime::Commit("拼".into())).0);
        assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "原拼");
    }

    #[test]
    fn losing_editability_in_place_cancels_the_mark_before_releasing_ime() {
        fn check<E: Element + Default>(field: E, lock: impl FnOnce(E) -> E) {
            let size = Size::new(320., 160.);
            let id = field.id().unwrap();
            let mut p = Presenter::with_root(size, field);
            p.set_focused_element(Some(id));
            p.layout(size).unwrap();
            let mut ime = ImeSession::Waiting(id);
            ime.dispatch(&mut p, &Ime::Enabled);
            assert!(ime.dispatch(&mut p, &Ime::Preedit("pin".into(), None)).0);
            assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "原pin");

            let slot = p.root_mut();
            *slot = lock(std::mem::take(slot));
            let snapshot = p.root().text_input_snapshot(id).unwrap();
            assert_eq!(snapshot.text(), "原");
            assert!(snapshot.composition().is_none());
            let (target, redraw) = ime.sync_focus(&mut p);
            assert!(target.is_none() && !redraw);
            assert!(matches!(ime, ImeSession::Inactive));
            assert!(!ime.sync_focus(&mut p).1);
        }

        for disabled in [false, true] {
            check(input().value("原"), |e| {
                e.disabled(disabled).read_only(!disabled)
            });
            check(crate::elements::text_area().value("原"), |e| {
                e.disabled(disabled).read_only(!disabled)
            });
        }
    }

    #[test]
    fn unlocking_a_field_does_not_revive_its_previous_ime_session() {
        use crate::core::app::AppContext;
        use crate::elements::{AnyElement, text_area};
        use std::cell::RefCell;
        use std::rc::Rc;

        for multiline in [false, true] {
            let field = ElementId::new();
            let value = Rc::new(RefCell::new(String::from("原")));
            let view = |read_only| {
                let model = Rc::clone(&value);
                let change = move |s: &str| *model.borrow_mut() = s.to_owned();
                let text = value.borrow().clone();
                let child: AnyElement = if multiline {
                    text_area()
                        .id(field)
                        .value(text)
                        .read_only(read_only)
                        .on_change(change)
                        .into()
                } else {
                    input()
                        .id(field)
                        .value(text)
                        .read_only(read_only)
                        .on_change(change)
                        .into()
                };
                div().child(child)
            };
            let size = Size::new(320., 160.);
            let mut p = Presenter::with_root(size, view(false));
            p.set_focused_element(Some(field));
            p.layout(size).unwrap();
            let mut ime = ImeSession::Waiting(field);
            ime.dispatch(&mut p, &Ime::Enabled);
            assert!(ime.dispatch(&mut p, &Ime::Preedit("pin".into(), None)).0);
            assert_eq!(&*value.borrow(), "原pin");

            let mut app = AppContext::new();
            for read_only in [true, false] {
                app.request_window_rebuild();
                p.rebuild_if_needed(&mut app, &mut |_| view(read_only));
                p.layout(size).unwrap();
                p.paint();
                let (target, _) = ime.sync_focus(&mut p);
                assert_eq!(p.focused_element(), Some(field));
                assert_eq!(p.root().text_input_snapshot(field).unwrap().text(), "原");
                assert_eq!(target.is_some(), !read_only);
                if let Some((id, _)) = target
                    && matches!(ime, ImeSession::Inactive)
                {
                    ime = ImeSession::Waiting(id);
                }
            }
            assert!(!ime.dispatch(&mut p, &Ime::Commit("拼".into())).0);
            assert_eq!(&*value.borrow(), "原");
            ime.dispatch(&mut p, &Ime::Enabled);
            assert!(ime.dispatch(&mut p, &Ime::Commit("好".into())).0);
            assert_eq!(&*value.borrow(), "原好");
        }
    }

    #[test]
    fn leaving_a_field_cancels_its_preedit_and_rejects_late_events() {
        let first = ElementId::new();
        let second = ElementId::new();
        let root = div()
            .child(input().id(first).value("first"))
            .child(input().id(second).value("second"));
        let mut presenter = Presenter::with_root(Size::new(200.0, 100.0), root);
        presenter.set_focused_element(Some(first));
        let mut session = ImeSession::Waiting(first);
        session.dispatch(&mut presenter, &Ime::Enabled);
        assert!(
            session
                .dispatch(&mut presenter, &Ime::Preedit("拼".into(), None))
                .0
        );
        assert_eq!(
            presenter.root().text_input_snapshot(first).unwrap().text(),
            "first拼"
        );

        presenter.set_focused_element(Some(second));
        assert!(
            !session
                .dispatch(&mut presenter, &Ime::Commit("迟".into()))
                .0,
            "a commit queued before a programmatic focus change cannot follow the new focus"
        );
        assert_eq!(
            session.release_if_focus_changed(&mut presenter, Some(second)),
            (true, true)
        );
        let old = presenter.root().text_input_snapshot(first).unwrap();
        assert_eq!(old.text(), "first");
        assert!(old.composition().is_none());
        assert_eq!(presenter.focused_element(), Some(second));

        session = ImeSession::Waiting(second);
        assert!(
            !session
                .dispatch(&mut presenter, &Ime::Preedit("音".into(), None))
                .0
        );
        assert!(
            !session
                .dispatch(&mut presenter, &Ime::Commit("拼音".into()))
                .0
        );
        session.dispatch(&mut presenter, &Ime::Disabled);
        assert_eq!(
            presenter.root().text_input_snapshot(second).unwrap().text(),
            "second"
        );

        session.dispatch(&mut presenter, &Ime::Enabled);
        assert!(
            session
                .dispatch(&mut presenter, &Ime::Commit("新".into()))
                .0
        );
        assert_eq!(
            presenter.root().text_input_snapshot(second).unwrap().text(),
            "second新"
        );
    }

    #[test]
    fn losing_window_focus_cancels_its_preedit_before_another_session() {
        let id = ElementId::new();
        let mut presenter =
            Presenter::with_root(Size::new(200.0, 100.0), input().id(id).value("例"));
        presenter.set_focused_element(Some(id));
        let mut session = ImeSession::Waiting(id);
        session.dispatch(&mut presenter, &Ime::Enabled);
        assert!(
            session
                .dispatch(&mut presenter, &Ime::Preedit("拼".into(), None))
                .0
        );

        presenter.handle_window_focus(false);
        assert_eq!(presenter.focused_element(), None);
        assert_eq!(
            session.release_if_focus_changed(&mut presenter, None),
            (true, true)
        );
        assert!(
            !session
                .dispatch(&mut presenter, &Ime::Commit("旧".into()))
                .0
        );
        let text = presenter.root().text_input_snapshot(id).unwrap();
        assert_eq!(text.text(), "例");
        assert!(text.composition().is_none());
    }

    #[test]
    fn preedit_byte_selection_is_relative_to_the_composed_text() {
        let id = ElementId::new();
        let mut presenter =
            Presenter::with_root(Size::new(200.0, 100.0), input().id(id).value("例"));
        presenter.set_focused_element(Some(id));
        let mut session = ImeSession::Waiting(id);
        session.dispatch(&mut presenter, &Ime::Enabled);
        assert!(
            session
                .dispatch(&mut presenter, &Ime::Preedit("😀音".into(), Some((4, 4))))
                .0
        );
        let text = presenter.root().text_input_snapshot(id).unwrap();
        assert_eq!(text.text(), "例😀音");
        assert_eq!(text.selection(), TextSelection::collapsed(7));

        assert!(
            session
                .dispatch(&mut presenter, &Ime::Preedit("😀音".into(), Some((0, 4))))
                .0
        );
        let text = presenter.root().text_input_snapshot(id).unwrap();
        assert_eq!(text.selection(), TextSelection::new(3, 7));
    }
}
