use super::*;
use crate::core::presenter::Presenter;
use crate::core::style::Style;
use crate::core::{ElementId, Size};
use crate::elements::element::{Element, EventContext, LayoutContext, PaintContext};
use crate::elements::{Input, input};
use crate::platform::frame_driver::OrderedInputEvent;
use crate::platform::mac::ime_state::{
    NativeImeState, dispatch_native_text_for_owner, dispatch_text_input_event_for_owner,
    should_discard_marked_text,
};
use taffy::prelude::NodeId;

struct Editor<const FORWARD: bool>(Input, ElementId);

impl<const FORWARD: bool> Element for Editor<FORWARD> {
    fn id(&self) -> Option<ElementId> {
        Some(self.1)
    }
    fn contains_id(&self, id: ElementId) -> bool {
        id == self.1 || self.0.contains_id(id)
    }
    fn style(&self) -> &Style {
        Element::style(&self.0)
    }
    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        self.0.layout(cx)
    }
    fn paint(&mut self, cx: &mut PaintContext) {
        self.0.paint(cx)
    }
    fn text_input_snapshot(&self, id: ElementId) -> Option<TextInputSnapshot> {
        let snapshot = self.0.text_input_snapshot(id)?;
        if FORWARD {
            Some(snapshot)
        } else {
            Some(TextInputSnapshot::new(
                snapshot.text(),
                snapshot.selection(),
                None,
            ))
        }
    }
    fn handle_text_input_command(&mut self, cx: &mut EventContext, cmd: &TextInputCommand) -> bool {
        self.0.handle_text_input_command(cx, cmd)
    }
}

#[test]
fn forwarded_input_snapshot_ends_the_old_session() {
    let id = ElementId::new();
    for root_id in [id, ElementId::new()] {
        let mut p = Presenter::with_root(
            Size::new(280., 80.),
            Editor::<true>(input().id(id).value("ABCDE"), root_id),
        );
        p.set_focused_element(Some(id));
        let mut ime = NativeImeState::default();
        for cmd in [
            TextInputCommand::SetAccessibilitySelection(TextSelection::new(1, 2)),
            TextInputCommand::BeginComposition("pin".into()),
        ] {
            assert!(dispatch_text_input_event_for_owner(&mut p, &mut ime, &cmd).0);
        }
        assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "ApinCDE");
        let slot = &mut p.root_mut().0;
        *slot = std::mem::take(slot).read_only(true).read_only(false);
        let cmd = TextInputCommand::CommitCompositionReplacing {
            text: "拼".into(),
            replacement_range: utf16_range(1, 3),
        };
        let result = dispatch_text_input_event_for_owner(&mut p, &mut ime, &cmd);
        assert_eq!(
            p.root().text_input_snapshot(id).unwrap().text(),
            "ABCDE",
            "virtual owner = {}",
            root_id != id
        );
        assert_eq!(result, (true, false, true));
    }
}

#[test]
fn custom_snapshot_without_a_mark_declaration_still_accepts_updates() {
    let id = ElementId::new();
    for root_id in [id, ElementId::new()] {
        let mut p = Presenter::with_root(
            Size::new(280., 80.),
            Editor::<false>(input().id(id), root_id),
        );
        p.set_focused_element(Some(id));
        let mut ime = NativeImeState::default();
        for cmd in [
            TextInputCommand::BeginComposition("p".into()),
            TextInputCommand::UpdateComposition("pin".into()),
            TextInputCommand::CommitComposition("拼".into()),
        ] {
            let (handled, _, discard) = dispatch_text_input_event_for_owner(&mut p, &mut ime, &cmd);
            assert!(handled && !discard);
        }
        assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "拼");
    }
}

fn deliver(
    session: &mut MacImeSession,
    p: &mut Presenter<Input>,
    ime: &mut NativeImeState,
    id: ElementId,
    mut events: Vec<NativeTextEvent>,
) {
    events.extend(session.drain_native_events());
    let events: Vec<_> = events.into_iter().map(OrderedInputEvent::Text).collect();
    let mut remaining = events.iter();
    while let Some(OrderedInputEvent::Text(cmd)) = remaining.next() {
        let (handled, _, discard) = dispatch_native_text_for_owner(p, ime, cmd);
        if should_discard_marked_text(discard, remaining.as_slice()) {
            session.discard_marked_text();
        }
        if !handled
            && matches!(
                cmd.0,
                TextInputCommand::CommitComposition(_)
                    | TextInputCommand::CommitCurrentComposition { .. }
                    | TextInputCommand::CommitCompositionReplacing { .. }
                    | TextInputCommand::CancelComposition
            )
        {
            sync_session_snapshot(session, p, id);
        }
    }
    sync_session_snapshot(session, p, id);
}

fn session_after_lock() -> (MacImeSession, Presenter<Input>, NativeImeState, ElementId) {
    let id = ElementId::new();
    let mut p = Presenter::with_root(Size::new(280., 80.), input().id(id).value("A"));
    p.set_focused_element(Some(id));
    let mut session = MacImeSession::default();
    let mut ime = NativeImeState::default();
    sync_session_snapshot(&mut session, &p, id);
    session
        .set_marked_text("pin", NSRange::new(3, 0), not_found_range())
        .unwrap();
    deliver(&mut session, &mut p, &mut ime, id, vec![]);
    assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "Apin");
    assert!(session.has_marked_text());
    let slot = p.root_mut();
    *slot = std::mem::take(slot).read_only(true).read_only(false);
    (session, p, ime, id)
}

#[test]
fn stale_callback_preserves_a_new_mark_in_the_same_batch() {
    for split in [true, false] {
        for cancel in [true, false] {
            for update in [false, true] {
                let (mut session, mut p, mut ime, id) = session_after_lock();
                if update {
                    session
                        .set_marked_text("pinyin", NSRange::new(6, 0), not_found_range())
                        .unwrap();
                }
                if cancel {
                    session.cancel_composition();
                } else {
                    session.insert_text("拼", not_found_range()).unwrap();
                }
                // A window poll drains pending text both before and after sendEvent.
                let pending = if split {
                    session.drain_native_events()
                } else {
                    vec![]
                };
                let replacement = if split {
                    NSRange::new(1, 0)
                } else {
                    not_found_range()
                };
                session
                    .set_marked_text("ni", NSRange::new(2, 0), replacement)
                    .unwrap();
                deliver(&mut session, &mut p, &mut ime, id, pending);
                assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "Ani");
                let has_mark = session.has_marked_text();
                session.insert_text("你", not_found_range()).unwrap();
                deliver(&mut session, &mut p, &mut ime, id, vec![]);
                assert_eq!(
                    p.root().text_input_snapshot(id).unwrap().text(),
                    "A你",
                    "split={split}, cancel={cancel}, update={update}, marked={has_mark}"
                );
                assert!(has_mark);
            }
        }
    }
}

#[test]
fn stale_update_or_selection_without_another_begin_clears_native_mark() {
    for update in [false, true] {
        let (mut session, mut p, mut ime, id) = session_after_lock();
        if update {
            session
                .set_marked_text("pinyin", NSRange::new(6, 0), not_found_range())
                .unwrap();
        } else {
            session.events.push_back((selection_event(0, 1), None));
        }
        deliver(&mut session, &mut p, &mut ime, id, vec![]);
        assert!(!session.has_marked_text());
        assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "A");
        session
            .set_marked_text("ni", NSRange::new(2, 0), not_found_range())
            .unwrap();
        assert!(matches!(
            session.drain_events().first(),
            Some(TextInputCommand::BeginComposition(_))
        ));
    }
}

#[test]
fn a_late_multiline_password_update_after_lock_cannot_block_a_new_mark() {
    let (id, mut p, mut s, mut ime) = super::batch_tests::session(input().password().value("A"));
    s.set_marked_text("pin", NSRange::new(3, 0), not_found_range())
        .unwrap();
    deliver(&mut s, &mut p, &mut ime, id, vec![]);
    assert!(s.has_marked_text());
    assert_eq!(p.root().get_value(), "Apin");
    let input = std::mem::take(p.root_mut())
        .read_only(true)
        .read_only(false);
    *p.root_mut() = input;
    s.set_marked_text("p\n", NSRange::new(0, 0), not_found_range())
        .unwrap();
    deliver(&mut s, &mut p, &mut ime, id, vec![]);
    assert!(!s.has_marked_text(), "the obsolete password mark survived");
    s.set_marked_text("ni", NSRange::new(2, 0), not_found_range())
        .unwrap();
    s.insert_text("你", not_found_range()).unwrap();
    deliver(&mut s, &mut p, &mut ime, id, vec![]);
    assert_eq!(p.root().get_value(), "A你");
    assert!(!s.has_marked_text());
}

#[test]
fn a_stale_masked_update_cannot_turn_its_commit_into_a_plain_insert() {
    for change_focus in [false, true] {
        let (id, mut p, mut s, mut ime) =
            super::batch_tests::session(input().password().value("AaB"));
        s.set_marked_text("m", NSRange::new(1, 0), NSRange::new(2, 0))
            .unwrap();
        deliver(&mut s, &mut p, &mut ime, id, vec![]);
        assert_eq!(p.root().get_value(), "AamB");
        *p.root_mut() = std::mem::take(p.root_mut())
            .read_only(true)
            .read_only(false);
        assert_eq!(p.root().get_value(), "AaB");

        s.set_marked_text("\u{301}x", NSRange::new(0, 1), not_found_range())
            .unwrap();
        s.set_marked_text("Z", NSRange::new(1, 0), NSRange::new(2, 1))
            .unwrap();
        s.insert_text("!", not_found_range()).unwrap();
        let (target, expected) = if change_focus {
            let next = ElementId::new();
            *p.root_mut() = input().id(next).password().value("new");
            p.set_focused_element(Some(next));
            (next, "new")
        } else {
            (id, "AaB")
        };
        deliver(&mut s, &mut p, &mut ime, target, vec![]);
        assert_eq!(p.root().get_value(), expected);
        assert!(!s.has_marked_text());
    }
}
