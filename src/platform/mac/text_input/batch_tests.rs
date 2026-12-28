use super::*;
use crate::core::presenter::Presenter;
use crate::core::{ElementId, Size};
use crate::elements::{Element, Input, input};
use crate::platform::mac::ime_state::NativeImeState;

pub(super) fn session(
    field: Input,
) -> (ElementId, Presenter<Input>, MacImeSession, NativeImeState) {
    let owner = ElementId::new();
    let mut p = Presenter::with_root(Size::new(200., 80.), field.id(owner));
    p.set_focused_element(Some(owner));
    let mut s = MacImeSession::default();
    sync_session_snapshot(&mut s, &p, owner);
    (owner, p, s, NativeImeState::default())
}

#[test]
fn ime_session_joined_commit_anchors_the_next_marked_replacement() {
    let (owner, mut presenter, mut session, mut ime) = session(input().value("A👩💻B"));
    session
        .set_marked_text("x", NSRange::new(1, 0), NSRange::new(3, 0))
        .unwrap();
    assert!(
        dispatch_session_events(&mut session, &mut presenter, &mut ime)
            .iter()
            .all(|e| e.0)
    );
    sync_session_snapshot(&mut session, &presenter, owner);

    // AppKit can echo these ranges before the next editor snapshot.
    session.insert_text("\u{200d}", not_found_range()).unwrap();
    let reported = session.selected_range();
    session
        .set_marked_text("你", NSRange::new(1, 0), reported)
        .unwrap();
    assert_eq!(reported, NSRange::new(6, 0));
    assert_eq!(session.marked_range(), NSRange::new(6, 1));
    session.insert_text("好", session.marked_range()).unwrap();
    session.insert_text("前", NSRange::new(0, 1)).unwrap();
    assert!(
        dispatch_session_events(&mut session, &mut presenter, &mut ime)
            .iter()
            .all(|e| e.0)
    );
    let after = presenter.root().text_input_snapshot(owner).unwrap();
    assert_eq!(after.text(), "前👩‍💻好B");
    assert!(after.composition().is_none());
}

fn assert_join_after_cancel(
    original: &str,
    mark: &str,
    target: NSRange,
    expected: usize,
    result: &str,
) {
    let (owner, mut p, mut s, mut ime) = session(input().value(original));
    p.root_mut()
        .apply_text_input_command(TextInputCommand::SetAccessibilitySelection(
            TextSelection::new(original.len(), 1),
        ))
        .unwrap();
    sync_session_snapshot(&mut s, &p, owner);
    let before = (s.selected_range(), s.caret_geometry().0);
    s.set_marked_text(mark, NSRange::new(0, 0), target).unwrap();
    assert!(
        dispatch_session_events(&mut s, &mut p, &mut ime)
            .iter()
            .all(|e| e.0)
    );
    sync_session_snapshot(&mut s, &p, owner);

    s.cancel_composition();
    let restored = (s.selected_range(), s.caret_geometry().0);
    s.insert_text("\u{200d}", NSRange::new(3, 0)).unwrap();
    let predicted = s.selected_range();
    s.set_marked_text("你", NSRange::new(1, 0), predicted)
        .unwrap();
    let events = dispatch_session_events(&mut s, &mut p, &mut ime);
    let after = p.root().text_input_snapshot(owner).unwrap();
    assert_eq!(predicted, NSRange::new(expected, 0));
    assert_eq!(before, restored);
    assert!(events.iter().all(|e| e.0));
    assert_eq!(after.text(), result);
}

#[test]
fn ime_session_join_after_cancel_removes_the_temporary_emoji() {
    assert_join_after_cancel("A👩XB", "💻", NSRange::new(3, 1), 4, "A👩\u{200d}你XB");
}

#[test]
fn ime_session_join_after_cancel_restores_the_adjacent_emoji() {
    assert_join_after_cancel("A👩💻B", "x", NSRange::new(1, 0), 6, "A👩‍💻你B");
}
#[test]
fn rejected_update_keeps_the_last_accepted_mark_for_cancel_and_unmark() {
    for (rejected, replacement) in [("\n", not_found_range()), ("坏", NSRange::new(2, 1))] {
        for unmark in [false, true] {
            let (owner, mut p, mut s, mut ime) = session(input().value("A👩XB"));
            s.set_marked_text("💻", NSRange::new(0, 0), NSRange::new(3, 1))
                .unwrap();
            assert!(
                dispatch_session_events(&mut s, &mut p, &mut ime)
                    .iter()
                    .all(|e| e.0)
            );
            sync_session_snapshot(&mut s, &p, owner);
            s.set_marked_text(rejected, NSRange::new(0, 0), replacement)
                .unwrap();
            let result = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(!result[0].0 && result[1].0);
            sync_session_snapshot(&mut s, &p, owner);
            assert_eq!(s.marked_range(), NSRange::new(3, 2));
            assert_eq!(p.root().get_value(), "A👩💻B");

            if unmark {
                s.commit_marked_text();
            } else {
                s.cancel_composition();
                s.insert_text("\u{200d}", NSRange::new(3, 0)).unwrap();
                assert_eq!(s.selected_range(), NSRange::new(4, 0));
                s.set_marked_text("你", NSRange::new(1, 0), s.selected_range())
                    .unwrap();
            }
            assert!(
                dispatch_session_events(&mut s, &mut p, &mut ime)
                    .iter()
                    .all(|e| e.0)
            );
            assert_eq!(
                p.root().get_value(),
                if unmark {
                    "A👩💻B"
                } else {
                    "A👩\u{200d}你XB"
                }
            );
        }
    }
}

#[test]
fn unmark_after_rejected_update_in_one_batch_commits_the_editor_mark() {
    let (owner, mut p, mut s, mut ime) = session(input().value("A👩XB"));
    s.set_marked_text("💻", NSRange::new(0, 0), NSRange::new(3, 1))
        .unwrap();
    assert!(
        dispatch_session_events(&mut s, &mut p, &mut ime)
            .iter()
            .all(|r| r.0)
    );
    sync_session_snapshot(&mut s, &p, owner);
    // This update splits a surrogate pair. AppKit calls unmarkText before dispatch.
    s.set_marked_text("坏", NSRange::new(0, 0), NSRange::new(2, 1))
        .unwrap();
    s.commit_marked_text();
    assert_eq!(s.selected_range(), NSRange::new(5, 0));
    let result = dispatch_session_events(&mut s, &mut p, &mut ime);
    assert!(!result[0].0 && result[1].0 && result[2].0);
    assert_eq!(p.root().get_value(), "A👩💻B");
    sync_session_snapshot(&mut s, &p, owner);
    assert_eq!(s.marked_range(), not_found_range());
    assert_eq!(s.selected_range(), NSRange::new(5, 0));
    p.root_mut()
        .apply_text_input_command(TextInputCommand::Undo)
        .unwrap();
    assert_eq!(p.root().get_value(), "A👩XB");
    p.root_mut()
        .apply_text_input_command(TextInputCommand::Redo)
        .unwrap();
    assert_eq!(p.root().get_value(), "A👩💻B");
}

#[test]
fn unmark_after_rejected_password_commit_does_not_write_the_mask() {
    let (owner, mut p, mut s, mut ime) = session(input().password().value("abc"));
    s.set_marked_text("原", NSRange::new(0, 0), not_found_range())
        .unwrap();
    assert!(
        dispatch_session_events(&mut s, &mut p, &mut ime)
            .iter()
            .all(|r| r.0)
    );
    sync_session_snapshot(&mut s, &p, owner);
    assert_eq!(s.marked_text.as_deref(), Some("•"));
    s.insert_text("\n", not_found_range()).unwrap();
    assert!(!dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
    sync_session_snapshot(&mut s, &p, owner);
    s.restore_marked_text_from_snapshot();
    assert_eq!(s.marked_text.as_deref(), Some("•"));
    s.commit_marked_text();
    assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
    assert_eq!(p.root().get_value(), "abc原");
    sync_session_snapshot(&mut s, &p, owner);
    assert_eq!(s.marked_range(), not_found_range());
    assert_eq!(s.snapshot.as_ref().unwrap().text(), "••••");
}

#[test]
fn unmark_then_echoed_caret_follows_the_accepted_mark_for_insert_and_preedit() {
    let emoji = ("A👩XB", "💻", NSRange::new(3, 1), "\n", not_found_range());
    let accent = (
        "e\u{301}X",
        "好",
        NSRange::new(2, 1),
        "A",
        NSRange::new(0, 1),
    );
    for ((original, mark, target, rejected, replacement), explicit, finish, expected) in [
        (emoji, None, false, "A👩💻你B"),
        (accent, None, false, "e\u{301}好你"),
        (emoji, None, true, "A👩💻你好B"),
        (emoji, Some(NSRange::new(0, 1)), false, "你👩💻B"),
        (emoji, Some(NSRange::new(3, 0)), false, "A👩你💻B"),
    ] {
        for preedit in [false, true] {
            let (owner, mut p, mut s, mut ime) = session(input().value(original));
            s.set_marked_text(mark, NSRange::new(0, 0), target).unwrap();
            assert!(
                dispatch_session_events(&mut s, &mut p, &mut ime)
                    .iter()
                    .all(|r| r.0)
            );
            sync_session_snapshot(&mut s, &p, owner);

            // The rejected update, unmark, and next callback all precede dispatch.
            s.set_marked_text(rejected, NSRange::new(0, 0), replacement)
                .unwrap();
            s.commit_marked_text();
            let next = explicit.unwrap_or_else(|| s.selected_range());
            if preedit {
                s.set_marked_text("你", NSRange::new(1, 0), next).unwrap();
                if finish {
                    s.insert_text("你好", s.marked_range()).unwrap();
                }
            } else {
                s.insert_text("你", next).unwrap();
                if finish {
                    s.insert_text("好", s.selected_range()).unwrap();
                }
            }
            let events = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(!events[0].0 && events[1..].iter().all(|r| r.0));
            assert_eq!(p.root().get_value(), expected);
            sync_session_snapshot(&mut s, &p, owner);
            assert_eq!(s.marked_range() != not_found_range(), preedit && !finish);
        }
    }
}

#[test]
fn pending_mark_or_caret_survives_a_drain_before_dispatch() {
    for (mark, update, unmark, explicit, expected) in [
        ("ab", "\n", false, None, "A你B"),
        ("💻", "\n", false, None, "A你B"),
        ("x", "a\n", false, None, "A你B"),
        ("ab", "\n", true, None, "Aab你B"),
        ("ab", "\n", false, Some(NSRange::new(0, 1)), "你abB"),
        ("ab", "cd", false, Some(NSRange::new(1, 2)), "A你B"),
    ] {
        for drain in [false, true] {
            let (owner, mut p, mut s, mut ime) = session(input().value("AXB"));
            s.set_marked_text(mark, NSRange::new(0, 0), NSRange::new(1, 1))
                .unwrap();
            assert!(
                dispatch_session_events(&mut s, &mut p, &mut ime)
                    .iter()
                    .all(|r| r.0)
            );
            sync_session_snapshot(&mut s, &p, owner);

            s.set_marked_text(update, NSRange::new(0, 0), not_found_range())
                .unwrap();
            if unmark {
                s.commit_marked_text();
            }
            // One native poll may drain the window's queue twice before dispatch.
            let first = if drain {
                s.drain_native_events()
            } else {
                Vec::new()
            };
            let target = explicit.unwrap_or_else(|| {
                if unmark {
                    s.selected_range()
                } else {
                    s.marked_range()
                }
            });
            s.insert_text("你", target).unwrap();
            let mut results: Vec<_> = first
                .iter()
                .map(|event| {
                    crate::platform::mac::ime_state::dispatch_native_text_for_owner(
                        &mut p, &mut ime, event,
                    )
                })
                .collect();
            results.extend(dispatch_session_events(&mut s, &mut p, &mut ime));
            assert_eq!(results[0].0, update == "cd");
            assert!(results[1..].iter().all(|r| r.0));
            assert_eq!(p.root().get_value(), expected);
        }
    }
}

#[test]
fn cancel_restores_the_public_text_after_earlier_edits_in_the_batch() {
    for password in [false, true] {
        let field = input().value("A");
        let (owner, mut p, mut s, mut ime) =
            session(if password { field.password() } else { field });
        s.insert_text("B", not_found_range()).unwrap();
        s.set_marked_text("x", NSRange::new(1, 0), not_found_range())
            .unwrap();
        assert!(
            dispatch_session_events(&mut s, &mut p, &mut ime)
                .iter()
                .all(|r| r.0)
        );
        sync_session_snapshot(&mut s, &p, owner);
        assert_eq!(p.root().get_value(), "ABx");
        s.cancel_composition();
        let range = NSRange::new(1, 1);
        let expected = if password { "•" } else { "B" };
        assert_eq!(
            s.attributed_substring(range),
            Some((range, expected.into()))
        );
        assert_eq!(s.attributed_substring(NSRange::new(2, 1)), None);
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        assert_eq!(p.root().get_value(), "AB");
    }
}

#[test]
fn synced_password_mark_replaces_the_whole_emoji_behind_one_mask() {
    let (owner, mut p, mut s, mut ime) = session(input().value("abc").password());
    s.set_marked_text("💻", NSRange::new(0, 0), not_found_range())
        .unwrap();
    let events = dispatch_session_events(&mut s, &mut p, &mut ime);
    assert!(events.iter().all(|r| r.0));
    sync_session_snapshot(&mut s, &p, owner);
    assert_eq!(s.marked_range(), NSRange::new(3, 1));
    assert_eq!(s.marked_text.as_deref(), Some("•"));
    s.insert_text("你", s.marked_range()).unwrap();
    assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
    assert_eq!(p.root().get_value(), "abc你");
    sync_session_snapshot(&mut s, &p, owner);
    assert_eq!(s.snapshot.as_ref().unwrap().text(), "••••");
}

mod dispatch_time {
    use super::*;
    use crate::core::Style;
    use crate::core::text_editing::TextInputEvent;
    use crate::elements::element::{EventContext, LayoutContext, PaintContext};

    // Deliberately rely on Element's default command-to-event conversion.
    struct LegacyPassword(Input);

    impl Element for LegacyPassword {
        fn id(&self) -> Option<ElementId> {
            Element::id(&self.0)
        }
        fn style(&self) -> &Style {
            self.0.style()
        }
        fn layout(&mut self, cx: &mut LayoutContext) -> taffy::NodeId {
            self.0.layout(cx)
        }
        fn paint(&mut self, cx: &mut PaintContext) {
            self.0.paint(cx);
        }
        fn handle_text_input_event(
            &mut self,
            cx: &mut EventContext,
            event: &TextInputEvent,
        ) -> bool {
            self.0.handle_text_input_event(cx, event)
        }
        fn text_input_snapshot(&self, focused: ElementId) -> Option<TextInputSnapshot> {
            self.0.text_input_snapshot(focused)
        }
    }

    fn legacy_unmark(update: Option<&str>, sync: bool, expected: &str) {
        let owner = ElementId::new();
        let mut p = Presenter::with_root(
            Size::new(200., 80.),
            LegacyPassword(input().password().id(owner).value("abc")),
        );
        p.set_focused_element(Some(owner));
        let mut s = MacImeSession::default();
        let mut ime = NativeImeState::default();
        sync_session_snapshot(&mut s, &p, owner);
        s.set_marked_text("原", NSRange::new(1, 0), not_found_range())
            .unwrap();
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        assert_eq!(p.root().0.get_value(), "abc原");
        sync_session_snapshot(&mut s, &p, owner);
        if let Some(update) = update {
            s.set_marked_text(update, NSRange::new(0, 0), not_found_range())
                .unwrap();
            if sync {
                assert_eq!(
                    dispatch_session_events(&mut s, &mut p, &mut ime)[0].0,
                    update != "\n"
                );
                sync_session_snapshot(&mut s, &p, owner);
            }
        }
        let r = NSRange::new(0, 4);
        assert_eq!(s.attributed_substring(r), Some((r, "••••".into())));
        s.commit_marked_text();
        let result = dispatch_session_events(&mut s, &mut p, &mut ime);
        assert!(result.last().unwrap().0);
        assert_eq!(p.root().0.get_value(), expected);
        sync_session_snapshot(&mut s, &p, owner);
        assert_eq!(s.attributed_substring(r), Some((r, "••••".into())));
        assert!(s.snapshot.as_ref().unwrap().composition().is_none());
    }

    #[test]
    fn legacy_password_unmark_uses_accepted_begin() {
        legacy_unmark(None, true, "abc原");
    }

    #[test]
    fn legacy_password_unmark_uses_accepted_update() {
        legacy_unmark(Some("💻"), true, "abc💻");
    }

    #[test]
    fn legacy_password_unmark_ignores_rejected_update() {
        legacy_unmark(Some("\n"), true, "abc原");
    }

    #[test]
    fn legacy_password_unmark_ignores_rejected_update_in_same_batch() {
        legacy_unmark(Some("\n"), false, "abc原");
    }

    fn cancel_with_new_target(change_focus: bool) {
        let (owner, mut p, mut s, mut ime) = session(input().value("A"));
        s.set_marked_text("x", NSRange::new(1, 0), not_found_range())
            .unwrap();
        let target = if change_focus {
            ElementId::new()
        } else {
            owner
        };
        *p.root_mut() = if change_focus {
            input().password().id(target).value("BC")
        } else {
            input().id(target).value("AB")
        };
        p.set_focused_element(Some(target));
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        assert_eq!(
            p.root().get_value(),
            if change_focus { "BCx" } else { "ABx" }
        );
        sync_session_snapshot(&mut s, &p, target);
        s.cancel_composition();
        let r = NSRange::new(0, 1);
        let restored = s.attributed_substring(r);
        let caret = s.selected_range();
        s.insert_text("你", caret).unwrap();
        let events = dispatch_session_events(&mut s, &mut p, &mut ime);
        assert!(events.iter().all(|r| r.0));
        if change_focus {
            assert_eq!(restored, Some((r, "•".into())));
            assert_eq!(p.root().get_value(), "BC你");
        } else {
            assert_eq!(p.root().get_value(), "AB你");
        }
        assert_eq!(caret, NSRange::new(2, 0));
    }

    #[test]
    fn cancel_respects_rebuild_before_dispatch() {
        cancel_with_new_target(false);
    }

    #[test]
    fn cancel_does_not_expose_previous_focus() {
        cancel_with_new_target(true);
    }

    #[test]
    fn cancel_cannot_restore_text_hidden_by_a_password_rebuild() {
        let (owner, mut p, mut s, mut ime) = session(input().value("secret"));
        s.set_marked_text("x", NSRange::new(1, 0), not_found_range())
            .unwrap();
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        sync_session_snapshot(&mut s, &p, owner);
        let mut secured = input().id(owner).password();
        secured.reconcile_editing_state(p.root_mut());
        *p.root_mut() = secured;
        sync_session_snapshot(&mut s, &p, owner);
        let r = NSRange::new(0, 6);
        assert_eq!(s.attributed_substring(r), Some((r, "••••••".into())));
        s.cancel_composition();
        let visible = s.attributed_substring(r);
        assert!(
            s.snapshot.is_some(),
            "keyDown needs a live text input client"
        );
        assert!(visible.as_ref().is_none_or(|(_, text)| text == "••••••"));
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        sync_session_snapshot(&mut s, &p, owner);
        assert_eq!(s.attributed_substring(r), Some((r, "••••••".into())));
    }

    #[test]
    fn cancel_password_uses_actual_editor_selection() {
        for selected in [false, true] {
            let (owner, mut p, mut s, mut ime) = session(input().password().value("💻A"));
            if selected {
                p.root_mut()
                    .apply_text_input_command(TextInputCommand::SetAccessibilitySelection(
                        TextSelection::new(3, 6),
                    ))
                    .unwrap();
            }
            sync_session_snapshot(&mut s, &p, owner);
            s.set_marked_text("x", NSRange::new(1, 0), not_found_range())
                .unwrap();
            assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
            sync_session_snapshot(&mut s, &p, owner);
            s.cancel_composition();
            assert_eq!(
                s.selected_range(),
                if selected {
                    NSRange::new(1, 1)
                } else {
                    NSRange::new(2, 0)
                }
            );
            s.insert_text("你", s.selected_range()).unwrap();
            let events = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(events.iter().all(|r| r.0));
            assert_eq!(
                p.root().get_value(),
                if selected { "💻你" } else { "💻A你" }
            );
        }
    }

    fn switch_visibility(p: &mut Presenter<Input>, owner: ElementId, password: bool) {
        let mut next = if password {
            input().password()
        } else {
            input()
        }
        .id(owner);
        next.reconcile_editing_state(p.root_mut());
        *p.root_mut() = next;
    }

    #[test]
    fn cancel_restores_directed_selection_after_changing_password_visibility() {
        for (reveal, end, caret, earlier) in [(true, 4, 9, 6), (false, 3, 6, 5)] {
            for (selected, separate) in [(false, false), (true, false), (true, true)] {
                let field = input().value("💻ABC");
                let (owner, mut p, mut s, mut ime) =
                    session(if reveal { field.password() } else { field });
                let selection = TextSelection::new(caret, if selected { earlier } else { caret });
                p.root_mut()
                    .apply_text_input_command(TextInputCommand::SetAccessibilitySelection(
                        selection,
                    ))
                    .unwrap();
                sync_session_snapshot(&mut s, &p, owner);
                let target = if separate {
                    NSRange::new(if reveal { 1 } else { 2 }, 1)
                } else {
                    not_found_range()
                };
                s.set_marked_text("x", NSRange::new(usize::from(!reveal), 0), target)
                    .unwrap();
                assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
                sync_session_snapshot(&mut s, &p, owner);
                switch_visibility(&mut p, owner, !reveal);
                sync_session_snapshot(&mut s, &p, owner);
                s.cancel_composition();
                let width = usize::from(selected);
                assert_eq!(s.selected_range(), NSRange::new(end - width, width));
                assert_eq!(s.caret_range, NSRange::new(end - width, 0));
                s.insert_text("Z", NSRange::new(end - 1, 1)).unwrap();
                let events = dispatch_session_events(&mut s, &mut p, &mut ime);
                assert!(events.iter().all(|e| e.0));
                assert_eq!(p.root().get_value(), "💻AZC");
            }
        }
    }

    #[test]
    fn cancel_uses_the_current_display_after_changing_password_visibility() {
        for (reveal, end, visible) in [(true, 4, "💻AB"), (false, 3, "•••")] {
            for (explicit, expected) in [(true, "💻AZ"), (false, "💻ABZ")] {
                let field = input().value("💻AB");
                let (owner, mut p, mut s, mut ime) =
                    session(if reveal { field.password() } else { field });
                s.set_marked_text("x", NSRange::new(0, 0), not_found_range())
                    .unwrap();
                assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
                sync_session_snapshot(&mut s, &p, owner);
                switch_visibility(&mut p, owner, !reveal);
                sync_session_snapshot(&mut s, &p, owner);
                assert_eq!(s.marked_range().location, end);
                s.cancel_composition();
                assert_eq!(s.selected_range(), NSRange::new(end, 0));
                let r = NSRange::new(0, end);
                assert_eq!(s.attributed_substring(r), Some((r, visible.to_owned())));
                let target = if explicit {
                    NSRange::new(s.selected_range().location - 1, 1)
                } else {
                    s.selected_range()
                };
                s.insert_text("Z", target).unwrap();
                let result = dispatch_session_events(&mut s, &mut p, &mut ime);
                assert!(result.iter().all(|e| e.0));
                assert_eq!(p.root().get_value(), expected);
            }
        }
    }

    #[test]
    fn native_password_ranges_address_the_display_and_direct_commands_the_value() {
        let (_, mut p, mut s, mut ime) = session(input().password().value("💻ABC"));
        s.insert_text("Z", NSRange::new(2, 1)).unwrap();
        let TextInputCommand::InsertTextReplacing {
            replacement_range, ..
        } = &mut s.events.front_mut().unwrap().0
        else {
            panic!()
        };
        let rebuilt = utf16_range(replacement_range.location(), replacement_range.length());
        assert_eq!(*replacement_range, rebuilt);
        *replacement_range = rebuilt;
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        assert_eq!(p.root().get_value(), "💻AZC");
        p.root_mut()
            .apply_text_input_command(TextInputCommand::Undo)
            .unwrap();
        assert_eq!(p.root().get_value(), "💻ABC");
        p.root_mut()
            .apply_text_input_command(TextInputCommand::InsertTextReplacing {
                text: "Z".into(),
                replacement_range: utf16_range(2, 1),
            })
            .unwrap();
        assert_eq!(p.root().get_value(), "💻ZBC");
    }

    #[test]
    fn password_selection_is_mark_local_and_explicit_replacements_can_span_the_mark() {
        for update in [true, false] {
            let (owner, mut p, mut s, mut ime) = session(input().password().value("💻ABC"));
            s.set_marked_text("🌱q", NSRange::new(2, 1), NSRange::new(2, 1))
                .unwrap();
            let result = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(result.iter().all(|e| e.0));
            assert_eq!(p.root().get_value(), "💻A🌱qC");
            sync_session_snapshot(&mut s, &p, owner);
            assert_eq!(s.marked_range(), NSRange::new(2, 2));
            assert_eq!(s.selected_range(), NSRange::new(3, 1));
            let target = NSRange::new(1, 3);
            if update {
                s.set_marked_text("新", NSRange::new(1, 0), target).unwrap();
            } else {
                s.insert_text("新", target).unwrap();
            }
            let result = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(result.iter().all(|e| e.0));
            assert_eq!(p.root().get_value(), "💻新C");
            if update {
                sync_session_snapshot(&mut s, &p, owner);
                s.insert_text("好", s.marked_range()).unwrap();
                assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
                assert_eq!(p.root().get_value(), "💻好C");
            }
        }
    }

    #[test]
    fn unsynced_password_input_addresses_the_actual_raw_span() {
        for (base, raw, start, len, expected) in [
            ("A", "💻q", 1, 2, "AZq"),
            ("A", "\u{301}qR", 2, 1, "A\u{301}ZR"),
            ("👩", "\u{200d}💻qR", 4, 1, "👩‍💻ZR"),
        ] {
            for (mark, unmark) in [(true, false), (true, true), (false, false)] {
                let (_, mut p, mut s, mut ime) = session(input().password().value(base));
                let units = raw.encode_utf16().count();
                if mark {
                    s.set_marked_text(raw, NSRange::new(units - 1, 1), not_found_range())
                        .unwrap();
                    assert_eq!(s.marked_range(), NSRange::new(1, units));
                    if unmark {
                        s.commit_marked_text();
                    }
                } else {
                    s.insert_text(raw, not_found_range()).unwrap();
                    s.insert_text("x", not_found_range()).unwrap();
                }
                s.insert_text("Z", NSRange::new(start, len)).unwrap();
                let result = dispatch_session_events(&mut s, &mut p, &mut ime);
                assert!(result.iter().all(|e| e.0));
                assert_eq!(
                    p.root().get_value(),
                    format!("{expected}{}", if mark { "" } else { "x" })
                );
            }
        }
    }

    #[test]
    fn two_drains_share_only_accepted_password_edits() {
        use crate::platform::mac::ime_state::dispatch_native_text_for_owner;
        for (base, raw, at, len, start, [accepted, valid], expected) in [
            ("👩💻BCDE", "\u{200d}", 1, 0, 3, [true, true], "👩‍💻ZCDE"),
            ("A💻", "a\nß", 0, 2, 1, [false, true], "AZ"),
            ("ABCD", "💻\n", 0, 0, 2, [false, true], "ABZD"),
            ("ABCD", "💻\n", 0, 0, 1, [false, true], "AZCD"),
            ("ABCD", "💻", 0, 0, 1, [true, false], "💻ABCD"),
            ("🇨 🇳BCD", "", 1, 1, 2, [true, true], "🇨🇳ZCD"),
        ] {
            let (_, mut p, mut s, mut ime) = session(input().password().value(base));
            s.insert_text(raw, NSRange::new(at, len)).unwrap();
            let events = s.drain_native_events();
            assert_eq!(s.insert_text("Z", NSRange::new(start, 1)).is_ok(), valid);
            let first = dispatch_native_text_for_owner(&mut p, &mut ime, &events[0]);
            assert_eq!(first.0, accepted);
            let second = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert_eq!(second.first().map(|r| r.0), valid.then_some(true));
            assert_eq!(p.root().get_value(), expected);
        }
    }

    #[test]
    fn cancelling_a_joiner_restores_masks_even_when_the_displayed_mark_is_empty() {
        let (owner, mut p, mut s, mut ime) = session(input().password().value("👩💻BCDE"));
        s.set_marked_text("\u{200d}", NSRange::new(0, 0), NSRange::new(1, 0))
            .unwrap();
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        sync_session_snapshot(&mut s, &p, owner);
        assert_eq!(s.marked_range(), NSRange::new(1, 0));
        assert_eq!(s.snapshot.as_ref().unwrap().text(), "•••••");
        s.cancel_composition();
        assert_eq!(s.snapshot.as_ref().unwrap().text(), "••••••");
        assert!(dispatch_session_events(&mut s, &mut p, &mut ime)[0].0);
        assert_eq!(p.root().get_value(), "👩💻BCDE");
    }

    #[test]
    fn password_snapshot_is_distinct_from_literal_bullets_and_hides_the_value() {
        let (_, _, plain, _) = session(input().value("•"));
        let (_, _, password, _) = session(input().password().value("💻"));
        assert_ne!(plain.snapshot, password.snapshot);
        assert!(!format!("{:?}", password.snapshot).contains("💻"));
    }

    #[test]
    fn disjoint_password_edits_keep_earlier_raw_positions() {
        for (base, first, second, target, at, width, expected) in [
            ("👩", "\u{200d}💻qR", "T", Some((0, 0)), 5, 1, "T👩‍💻ZR"),
            ("AB", "💻q", "\n", Some((0, 1)), 1, 2, "AZqB"),
            ("👩💻ABC", "\u{200d}", "xy", None, 3, 1, "👩‍💻xZABC"),
            ("👩💻ABC", "\u{200d}", "xy", Some((3, 0)), 4, 1, "👩‍💻xZABC"),
        ] {
            let (_, mut p, mut s, mut ime) = session(input().password().value(base));
            s.insert_text(first, NSRange::new(1, 0)).unwrap();
            let target =
                target.map_or_else(|| s.selected_range(), |(at, len)| NSRange::new(at, len));
            s.insert_text(second, target).unwrap();
            s.insert_text("Z", NSRange::new(at, width)).unwrap();
            let result = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(result[0].0 && result[2].0);
            assert_eq!(result[1].0, second != "\n");
            assert_eq!(p.root().get_value(), expected);
        }
    }

    #[test]
    fn adjacent_insertions_can_be_separated_by_a_mask_in_appkit() {
        let (_, mut p, mut s, mut ime) = session(input().password().value("👩💻ABC"));
        s.insert_text("\u{200d}", NSRange::new(1, 0)).unwrap();
        s.insert_text("xy", s.selected_range()).unwrap();
        s.insert_text("mn", NSRange::new(5, 0)).unwrap();
        s.insert_text("Z", NSRange::new(5, 1)).unwrap();
        let result = dispatch_session_events(&mut s, &mut p, &mut ime);
        assert!(result.iter().all(|r| r.0));
        assert_eq!(p.root().get_value(), "👩‍💻xyZnABC");
    }
}
