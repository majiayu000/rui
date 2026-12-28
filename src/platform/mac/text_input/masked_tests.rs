use super::{batch_tests::session, *};
use crate::elements::{Element, input};
use crate::platform::mac::ime_state::dispatch_native_text_for_owner;

#[test]
fn a_mask_cannot_decide_whether_an_accent_is_a_separate_grapheme() {
    for (base, cancel, expected, active) in [
        ("A\tB", None, "A\tZxB", false),
        ("A\tB", Some(true), "A\tZxB", false),
        ("AaB", None, "Aa\u{301}xB", true),
        ("AaB", Some(true), "AaB", false),
        ("AaB", Some(false), "Aa\u{301}xB", false),
    ] {
        let (owner, mut p, mut s, mut ime) = session(input().password().value(base));
        s.set_marked_text("\u{301}x", NSRange::new(0, 1), NSRange::new(2, 0))
            .unwrap();
        let target = NSRange::new(2, 1);
        assert_eq!(s.attributed_substring(target), Some((target, "•".into())));
        s.insert_text("Z", target).unwrap();
        let mut packets = s.drain_native_events();
        // A later callback can still precede dispatch of the first drain.
        match cancel {
            Some(true) => s.cancel_composition(),
            Some(false) => s.commit_marked_text(),
            None => {}
        }
        packets.extend(s.drain_native_events());
        let handled: Vec<_> = packets
            .iter()
            .map(|packet| dispatch_native_text_for_owner(&mut p, &mut ime, packet).0)
            .collect();
        assert_eq!(&handled[..3], [true, true, base == "A\tB"]);
        assert!(handled[3..].iter().all(|ok| *ok));
        assert_eq!(p.root().get_value(), expected);
        let snapshot = p.root().text_input_snapshot(owner).unwrap();
        assert_eq!(snapshot.composition().is_some(), active);
        assert!(snapshot.text().chars().all(|ch| ch == '•'));
    }
}

#[test]
fn the_next_callback_reuses_only_a_mark_that_survived_dispatch() {
    for (base, expected) in [("A\tB", "A\tZ!xB"), ("AaB", "Aa!B")] {
        for mark in [true, false] {
            let (owner, mut p, mut s, mut ime) = session(input().password().value(base));
            s.set_marked_text("\u{301}x", NSRange::new(0, 1), NSRange::new(2, 0))
                .unwrap();
            s.insert_text("Z", NSRange::new(2, 1)).unwrap();
            if mark {
                s.set_marked_text("!", NSRange::new(1, 0), not_found_range())
                    .unwrap();
            } else {
                s.insert_text("!", not_found_range()).unwrap();
            }
            let result = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(result[3..].iter().all(|r| r.0));
            assert_eq!(p.root().get_value(), expected);
            let snapshot = p.root().text_input_snapshot(owner).unwrap();
            assert_eq!(snapshot.composition().is_some(), mark);
        }
    }
}

#[test]
fn an_ambiguous_grapheme_does_not_allow_either_half_of_a_surrogate_pair() {
    for target in [NSRange::new(2, 2), NSRange::new(4, 1)] {
        let (_, mut p, mut s, mut ime) = session(input().password().value("A\tB"));
        s.set_marked_text("\u{301}💻x", NSRange::new(0, 1), NSRange::new(2, 0))
            .unwrap();
        assert_eq!(
            s.insert_text("Z", target),
            Err(TextEditError::InvalidBoundary { index: 4 })
        );
        assert!(s.has_marked_text());
        s.cancel_composition();
        let edits = dispatch_session_events(&mut s, &mut p, &mut ime);
        assert!(edits.iter().all(|r| r.0));
        assert_eq!(p.root().get_value(), "A\tB");
    }
}

#[test]
fn repeated_rejections_restore_the_mark_only_after_the_last_callback() {
    use crate::platform::frame_driver::OrderedInputEvent;
    use crate::platform::mac::ime_state::should_restore_marked_text;

    for count in [2, 7] {
        for sync_first in [false, true] {
            for cancel in [false, true] {
                let (id, mut p, mut s, mut ime) = session(input().password().value("AaB"));
                s.set_marked_text("\u{301}x", NSRange::new(0, 1), NSRange::new(2, 0))
                    .unwrap();
                let mut packets = Vec::new();
                for i in 0..count {
                    s.insert_text(if i == 0 { "Z" } else { "W" }, NSRange::new(2, 1))
                        .unwrap();
                    packets.extend(s.drain_native_events());
                }
                let mut dispatch = |s: &mut MacImeSession, packets: Vec<_>| {
                    let mut pending = packets
                        .into_iter()
                        .map(OrderedInputEvent::Text)
                        .collect::<Vec<_>>()
                        .into_iter();
                    while let Some(OrderedInputEvent::Text(packet)) = pending.next() {
                        if !dispatch_native_text_for_owner(&mut p, &mut ime, &packet).0 {
                            let restore = should_restore_marked_text(&packet, pending.as_slice());
                            assert_eq!(restore, pending.as_slice().is_empty());
                            if restore {
                                sync_session_snapshot(s, &p, id);
                                s.restore_marked_text_from_snapshot();
                            }
                        }
                    }
                    sync_session_snapshot(s, &p, id);
                };
                if sync_first {
                    dispatch(&mut s, std::mem::take(&mut packets));
                    assert!(s.has_marked_text());
                }
                if cancel {
                    s.cancel_composition();
                } else {
                    s.insert_text("!", not_found_range()).unwrap();
                }
                packets.extend(s.drain_native_events());
                dispatch(&mut s, packets);
                assert!(!s.has_marked_text());
                assert_eq!(p.root().get_value(), if cancel { "AaB" } else { "Aa!B" });
            }
        }
    }
}

#[test]
fn only_an_accepted_emoji_blocks_the_next_replacement() {
    for (base, expected, accepted) in [("AaB", "Aa\u{301}ZB", false), ("A\tB", "A\t💻xB", true)] {
        for mark in [true, false] {
            let (_, mut p, mut s, mut ime) = session(input().password().value(base));
            if mark {
                s.set_marked_text("\u{301}x", NSRange::new(0, 1), NSRange::new(2, 0))
                    .unwrap();
            } else {
                s.insert_text("\u{301}x", NSRange::new(2, 0)).unwrap();
            }
            s.insert_text("💻", NSRange::new(2, 1)).unwrap();
            let first = s.drain_native_events();
            s.insert_text("Z", NSRange::new(3, 1)).unwrap();
            let result: Vec<_> = first
                .iter()
                .map(|packet| dispatch_native_text_for_owner(&mut p, &mut ime, packet).0)
                .collect();
            assert_eq!(result.last(), Some(&accepted));
            assert_eq!(
                dispatch_session_events(&mut s, &mut p, &mut ime)[0].0,
                !accepted
            );
            assert_eq!(p.root().get_value(), expected);
        }
    }
}

#[test]
fn ending_a_mark_does_not_confirm_the_width_of_a_tentative_commit() {
    for (base, cancel, expected) in [
        ("AaBC", true, "AaBZ"),
        ("AaBC", false, "Aa\u{301}ZBC"),
        ("A\tBC", true, "A\t💻xBC"),
        ("A\tBC", false, "A\t💻xBC"),
    ] {
        let (id, mut p, mut s, mut ime) = session(input().password().value(base));
        s.set_marked_text("\u{301}x", NSRange::new(0, 1), NSRange::new(2, 0))
            .unwrap();
        s.insert_text("💻", NSRange::new(2, 1)).unwrap();
        if cancel {
            s.cancel_composition();
        } else {
            s.commit_marked_text();
        }
        s.insert_text("Z", NSRange::new(3, 1)).unwrap();
        let calls = dispatch_session_events(&mut s, &mut p, &mut ime);
        assert!(calls[3].0);
        assert_ne!(calls[2].0, calls[4].0);
        assert_eq!(p.root().get_value(), expected);
        assert!(
            p.root()
                .text_input_snapshot(id)
                .unwrap()
                .composition()
                .is_none()
        );
    }
}

#[test]
fn a_rejected_multiline_update_keeps_the_existing_mark() {
    for (base, update, expected) in [
        ("AaB", false, "Aa!B"),
        ("AaB", true, "Aa!B"),
        ("A\tB", false, "A\tZ!xB"),
        ("A\tB", true, "A\t!xB"),
    ] {
        let (id, mut p, mut s, mut ime) = session(input().password().value(base));
        s.set_marked_text("\u{301}x", NSRange::new(0, 1), NSRange::new(2, 0))
            .unwrap();
        let target = NSRange::new(2, 1);
        if update {
            s.set_marked_text("Z", NSRange::new(1, 0), target).unwrap();
        } else {
            s.insert_text("Z", target).unwrap();
            s.set_marked_text("!", NSRange::new(1, 0), not_found_range())
                .unwrap();
        }
        s.set_marked_text("p\n", NSRange::new(0, 0), not_found_range())
            .unwrap();
        if update {
            s.insert_text("!", not_found_range()).unwrap();
        } else {
            s.commit_marked_text();
        }
        dispatch_session_events(&mut s, &mut p, &mut ime);
        assert_eq!(p.root().get_value(), expected);
        assert!(
            p.root()
                .text_input_snapshot(id)
                .unwrap()
                .composition()
                .is_none()
        );
    }
}

#[test]
fn a_tentative_first_mark_is_resolved_by_the_editor() {
    for (base, expected) in [("AaB", "Aa\u{301}ZB"), ("A\tB", "A\t💻xB")] {
        let (_, mut p, mut s, mut ime) = session(input().password().value(base));
        s.insert_text("\u{301}x", NSRange::new(2, 0)).unwrap();
        s.set_marked_text("💻", NSRange::new(0, 0), NSRange::new(2, 1))
            .unwrap();
        assert!(s.has_marked_text());
        assert_eq!(s.marked_range(), NSRange::new(2, 2));
        s.insert_text("Z", NSRange::new(3, 1)).unwrap();
        let results = dispatch_session_events(&mut s, &mut p, &mut ime);
        assert_ne!(results[1].0, results[3].0);
        assert_eq!(p.root().get_value(), expected);
    }
}

#[test]
fn unprojected_text_after_a_tentative_edit_uses_the_surviving_owner() {
    for (base, expected) in [("AaB", "Aa\u{301}xB"), ("A\tB", "A\tZxB")] {
        let (_, mut p, mut s, mut ime) = session(input().password().value(base));
        let target = NSRange::new(2, 0);
        let part = NSRange::new(2, 1);
        if base == "AaB" {
            s.set_marked_text("\u{301}x", NSRange::new(0, 1), target)
                .unwrap();
            s.insert_text("Z", part).unwrap();
        } else {
            s.insert_text("\u{301}x", target).unwrap();
            s.set_marked_text("Z", NSRange::new(1, 0), part).unwrap();
        }
        s.set_marked_text("p\n", NSRange::new(0, 0), not_found_range())
            .unwrap();
        s.commit_marked_text();
        dispatch_session_events(&mut s, &mut p, &mut ime);
        assert_eq!(p.root().get_value(), expected);
    }
}

#[test]
fn a_mask_can_hide_a_join_on_either_side_of_the_mark() {
    for (base, mark, at, (start, len), cancelled, continued) in [
        ("Aa", "\u{301}x", 2, (2, 1), "Aa", "Aa!"),
        ("A\t", "\u{301}x", 2, (2, 1), "A\tZx", "A\tZ!x"),
        ("A🇨B", "🇳x", 2, (2, 2), "A🇨B", "A🇨!B"),
        ("🇳B", "x🇨", 0, (1, 2), "🇳B", "!🇳B"),
        ("A🇨B", "🇳🇩🇬x", 2, (6, 2), "A🇨B", "A🇨!B"),
        ("AaB", "\u{301}x", 2, (1, 2), "AZxB", "AZ!xB"),
        ("AaB", "\u{301}x", 2, (2, 3), "AaB", "Aa!B"),
    ] {
        for cancel in [true, false] {
            let (id, mut p, mut s, mut ime) = session(input().password().value(base));
            let selection = if mark == "\u{301}x" {
                NSRange::new(0, 1)
            } else {
                NSRange::new(mark.encode_utf16().count(), 0)
            };
            s.set_marked_text(mark, selection, NSRange::new(at, 0))
                .unwrap();
            s.insert_text("Z", NSRange::new(start, len)).unwrap();
            if cancel {
                s.cancel_composition();
            } else {
                s.insert_text("!", not_found_range()).unwrap();
            }
            dispatch_session_events(&mut s, &mut p, &mut ime);
            assert_eq!(
                p.root().get_value(),
                if cancel { cancelled } else { continued }
            );
            let accepted = p.root().text_input_snapshot(id).unwrap();
            assert!(accepted.composition().is_none());
            assert!(accepted.text().chars().all(|ch| ch == '•'));
        }
    }
}

#[test]
fn committing_a_tentative_mark_leaves_the_caret_at_the_replaced_range() {
    let (_, mut p, mut s, mut ime) = session(input().password().value("ABCDEFG"));
    s.insert_text("x", NSRange::new(1, 0)).unwrap();
    s.set_marked_text("pq", NSRange::new(2, 0), NSRange::new(3, 1))
        .unwrap();
    s.insert_text("!", not_found_range()).unwrap();
    let selected = s.selected_range();
    s.insert_text("Z", NSRange::new(6, 0)).unwrap();
    let calls = dispatch_session_events(&mut s, &mut p, &mut ime);
    assert!(calls.iter().all(|result| result.0));
    assert_eq!(
        (selected, p.root().get_value()),
        (NSRange::new(4, 0), "AxB!DEZFG")
    );
}

#[test]
fn a_drained_commit_cannot_insert_into_a_newly_focused_field() {
    let (id, mut p, mut s, mut ime) = session(input().password().value("A"));
    s.insert_text("x", not_found_range()).unwrap();
    s.set_marked_text("pin", NSRange::new(3, 0), NSRange::new(1, 1))
        .unwrap();
    let first = s.drain_native_events();
    s.insert_text("拼", not_found_range()).unwrap();
    let last = s.drain_native_events();
    for packet in &first {
        assert!(dispatch_native_text_for_owner(&mut p, &mut ime, packet).0);
    }
    assert_eq!(p.root().get_value(), "Apin");

    let next = crate::core::ElementId::new();
    *p.root_mut() = input().id(next).password().value("new");
    p.set_focused_element(Some(next));
    assert_eq!(
        ime.cancel_owner_after_focus_change(Some(next), false),
        Some(id)
    );
    s.discard_marked_text();
    assert_eq!(last.len(), 1);
    dispatch_native_text_for_owner(&mut p, &mut ime, &last[0]);
    assert_eq!(p.root().get_value(), "new");
}

#[test]
fn an_invalid_replacement_cannot_hide_a_later_explicit_caret() {
    for update in [false, true] {
        let (_, mut p, mut s, mut ime) = session(input().password().value("X"));
        s.set_marked_text("abc💻", NSRange::new(1, 0), NSRange::new(1, 0))
            .unwrap();
        if update {
            s.set_marked_text("Q", NSRange::new(1, 0), NSRange::new(2, 1))
                .unwrap();
        } else {
            s.insert_text("Q", NSRange::new(2, 1)).unwrap();
        }
        // The first range splits the laptop's surrogate pair.
        let _ = s.insert_text("Z", NSRange::new(5, 1));
        s.insert_text("!", NSRange::new(6, 0)).unwrap();
        dispatch_session_events(&mut s, &mut p, &mut ime);
        assert_eq!(p.root().get_value(), "XaQc💻!");
    }
}

#[test]
fn a_rejected_out_of_bounds_commit_can_still_be_cancelled() {
    let (_, mut p, mut s, mut ime) = session(input().password().value("AB"));
    s.set_marked_text("x", NSRange::new(1, 0), NSRange::new(1, 0))
        .unwrap();
    s.insert_text("Z", NSRange::new(12, 1)).unwrap();
    s.cancel_composition();
    dispatch_session_events(&mut s, &mut p, &mut ime);
    assert_eq!(p.root().get_value(), "AB");
}

#[test]
fn refocus_before_draining_a_commit_does_not_reopen_a_cancelled_mark() {
    let (id, mut p, mut s, mut ime) = session(input().password().value("A"));
    s.insert_text("x", not_found_range()).unwrap();
    s.set_marked_text("pin", NSRange::new(3, 0), NSRange::new(1, 1))
        .unwrap();
    let first = s.drain_native_events();
    s.insert_text("拼", not_found_range()).unwrap();
    let last = s.drain_native_events();
    for packet in &first {
        assert!(dispatch_native_text_for_owner(&mut p, &mut ime, packet).0);
    }
    assert_eq!(p.root().get_value(), "Apin");
    p.set_focused_element(None);
    assert_eq!(ime.cancel_owner_after_focus_change(None, true), Some(id));
    s.discard_marked_text();
    *p.root_mut() = input().id(id).password().value("restored");
    p.set_focused_element(Some(id));
    dispatch_native_text_for_owner(&mut p, &mut ime, &last[0]);
    assert_eq!(p.root().get_value(), "restored");
}

#[test]
fn a_caret_echo_after_two_accepted_edits_respects_a_new_join() {
    for (base, x, erase, inserted, expected) in [
        ("👩💻ABC", 0, 0, "\u{200d}", "x👩‍💻ZABC"),
        ("👩💻ABC", 1, 1, "\u{200d}", "👩‍💻ZABC"),
        ("🇨 🇳ABC", 0, 1, "", "x🇨🇳ZABC"),
    ] {
        let (_, mut p, mut s, mut ime) = session(input().password().value(base));
        s.insert_text("x", NSRange::new(x, 0)).unwrap();
        s.insert_text(inserted, NSRange::new(2 - x, erase)).unwrap();
        s.insert_text("Z", s.selected_range()).unwrap();
        let result = dispatch_session_events(&mut s, &mut p, &mut ime);
        assert_eq!(p.root().get_value(), expected);
        assert!(result.iter().all(|call| call.0));
    }
}

#[test]
fn a_late_multiline_commit_from_a_password_cannot_reach_a_text_area() {
    use crate::core::{ElementId, Presenter, Size};
    let (id, mut p, mut s, mut ime) = session(input().password().value("A"));
    s.insert_text("x", not_found_range()).unwrap();
    s.set_marked_text("pin", NSRange::new(3, 0), NSRange::new(1, 1))
        .unwrap();
    let first = s.drain_native_events();
    s.insert_text("拼\n", not_found_range()).unwrap();
    let last = s.drain_native_events();
    for packet in &first {
        assert!(dispatch_native_text_for_owner(&mut p, &mut ime, packet).0);
    }
    let next = ElementId::new();
    let mut p = Presenter::with_root(
        Size::new(200., 80.),
        crate::elements::text_area().id(next).value("new"),
    );
    p.set_focused_element(Some(next));
    assert_eq!(
        ime.cancel_owner_after_focus_change(Some(next), false),
        Some(id)
    );
    s.discard_marked_text();
    dispatch_native_text_for_owner(&mut p, &mut ime, &last[0]);
    assert_eq!(p.root().value_text(), "new");
}

#[test]
fn rejected_edits_after_a_snapshot_keep_the_identity_of_the_existing_mark() {
    for (update, reuse) in [(true, true), (true, false), (false, true), (false, false)] {
        let (id, mut p, mut s, mut ime) = session(input().password().value("ABC"));
        s.set_marked_text("x", NSRange::new(1, 0), NSRange::new(1, 0))
            .unwrap();
        dispatch_session_events(&mut s, &mut p, &mut ime);
        sync_session_snapshot(&mut s, &p, id);
        if update {
            s.set_marked_text("xx", NSRange::new(2, 0), not_found_range())
                .unwrap();
        }
        let outside = NSRange::new(12, 1);
        s.insert_text("Q", outside).unwrap();
        let target = if update { NSRange::new(1, 2) } else { outside };
        s.set_marked_text("p", NSRange::new(1, 0), target).unwrap();
        let first = s.drain_native_events();
        s.insert_text("!", not_found_range()).unwrap();
        let last = s.drain_native_events();
        for packet in &first {
            dispatch_native_text_for_owner(&mut p, &mut ime, packet);
        }
        assert_eq!(p.root().get_value(), if update { "ApBC" } else { "AxBC" });
        p.set_focused_element(None);
        assert_eq!(ime.cancel_owner_after_focus_change(None, true), Some(id));
        s.discard_marked_text();
        let next = if reuse {
            id
        } else {
            crate::core::ElementId::new()
        };
        *p.root_mut() = input().id(next).value("restored");
        p.set_focused_element(Some(next));
        dispatch_native_text_for_owner(&mut p, &mut ime, &last[0]);
        assert_eq!(
            p.root().get_value(),
            "restored",
            "update={update}, reuse={reuse}"
        );
    }
}

#[test]
fn a_new_mark_after_a_lock_does_not_use_the_cancelled_batch() {
    let (_, mut p, mut s, mut ime) = session(input().password().value("A"));
    s.insert_text("x", not_found_range()).unwrap();
    s.set_marked_text("pin", NSRange::new(3, 0), NSRange::new(1, 1))
        .unwrap();
    let first = s.drain_native_events();
    s.insert_text("拼", not_found_range()).unwrap();
    s.set_marked_text("ni", NSRange::new(2, 0), not_found_range())
        .unwrap();
    let last = s.drain_native_events();
    for q in &first {
        assert!(dispatch_native_text_for_owner(&mut p, &mut ime, q).0);
    }
    *p.root_mut() = std::mem::take(p.root_mut())
        .read_only(true)
        .read_only(false);
    assert_eq!(p.root().get_value(), "Ax");
    for q in &last {
        dispatch_native_text_for_owner(&mut p, &mut ime, q);
    }
    assert_eq!(p.root().get_value(), "Axni");
}

#[test]
fn losing_focus_before_the_first_drain_drops_edits_to_a_previous_mark() {
    let (id, mut p, mut s, mut ime) = session(input().password().value("ABC"));
    s.set_marked_text("x", NSRange::new(1, 0), NSRange::new(1, 0))
        .unwrap();
    dispatch_session_events(&mut s, &mut p, &mut ime);
    sync_session_snapshot(&mut s, &p, id);
    let outside = NSRange::new(12, 1);
    s.insert_text("Q", outside).unwrap();
    s.set_marked_text("p", NSRange::new(1, 0), outside).unwrap();
    s.insert_text("!", not_found_range()).unwrap();
    let queued = s.drain_native_events();
    let next = crate::core::ElementId::new();
    *p.root_mut() = input().id(next).value("new");
    p.set_focused_element(Some(next));
    assert_eq!(
        ime.cancel_owner_after_focus_change(Some(next), false),
        Some(id)
    );
    s.discard_marked_text();
    for packet in &queued {
        dispatch_native_text_for_owner(&mut p, &mut ime, packet);
    }
    assert_eq!(p.root().get_value(), "new");
}

#[test]
fn old_mark_updates_after_refocus_cannot_begin_again() {
    for terminal in [false, true] {
        let (id, mut p, mut s, mut ime) = session(input().password().value("A"));
        s.insert_text("x", not_found_range()).unwrap();
        s.set_marked_text("pin", NSRange::new(3, 0), NSRange::new(1, 1))
            .unwrap();
        let first = s.drain_native_events();
        s.set_marked_text("pinyin", NSRange::new(6, 0), not_found_range())
            .unwrap();
        if terminal {
            s.insert_text("拼", not_found_range()).unwrap();
        }
        let last = s.drain_native_events();
        for q in &first {
            assert!(dispatch_native_text_for_owner(&mut p, &mut ime, q).0);
        }
        p.set_focused_element(None);
        assert_eq!(ime.cancel_owner_after_focus_change(None, true), Some(id));
        s.discard_marked_text();
        *p.root_mut() = input().id(id).password().value("restored");
        p.set_focused_element(Some(id));
        for q in &last {
            dispatch_native_text_for_owner(&mut p, &mut ime, q);
        }
        assert_eq!(p.root().get_value(), "restored");
    }
}

#[test]
fn a_dropped_commit_after_a_lock_preserves_the_next_character() {
    for synced in [false, true] {
        for update in [None, Some("pinyin"), Some("pin\n")] {
            for terminal in ["insert", "unmark", "cancel"] {
                let (id, mut p, mut s, mut ime) = session(input().password().value("A"));
                s.insert_text("x", not_found_range()).unwrap();
                s.set_marked_text("pin", NSRange::new(3, 0), NSRange::new(1, 1))
                    .unwrap();
                dispatch_session_events(&mut s, &mut p, &mut ime);
                if synced {
                    sync_session_snapshot(&mut s, &p, id);
                }
                *p.root_mut() = std::mem::take(p.root_mut())
                    .read_only(true)
                    .read_only(false);
                if let Some(text) = update {
                    s.set_marked_text(text, NSRange::new(text.len(), 0), not_found_range())
                        .unwrap();
                }
                match terminal {
                    "insert" => s.insert_text("拼", not_found_range()).unwrap(),
                    "unmark" => s.commit_marked_text(),
                    _ => s.cancel_composition(),
                }
                s.insert_text("z", not_found_range()).unwrap();
                dispatch_session_events(&mut s, &mut p, &mut ime);
                assert_eq!(
                    p.root().get_value(),
                    "Axz",
                    "synced={synced} update={update:?} terminal={terminal}"
                );
                assert!(!p.root().has_composition());
            }
        }
    }
}

#[test]
fn cancel_after_a_rejected_commit_honors_the_next_explicit_position() {
    for (base, mark, start, invalid, at, expected) in [
        ("ABCDE", "x", 1, 12, 2, "ABZCDE"),
        ("AaBCD", "\u{301}x", 2, 2, 3, "AaBZCD"),
        ("A\tBCD", "\u{301}x", 2, 2, 3, "A\tQZxBCD"),
        ("A\tBCD", "\u{301}x", 2, 2, 5, "A\tQxBZCD"),
    ] {
        for update in [false, true] {
            let (id, mut p, mut s, mut ime) = session(input().password().value(base));
            let sel = if start == 1 {
                NSRange::new(1, 0)
            } else {
                NSRange::new(0, 1)
            };
            s.set_marked_text(mark, sel, NSRange::new(start, 0))
                .unwrap();
            s.insert_text("Q", NSRange::new(invalid, 1)).unwrap();
            if update {
                s.set_marked_text(
                    "p",
                    NSRange::new(1, 0),
                    NSRange::new(start, mark.encode_utf16().count()),
                )
                .unwrap();
            }
            s.cancel_composition();
            let prior = s.selected_range();
            let edits = s.drain_native_events();
            s.insert_text("Z", NSRange::new(at, 0)).unwrap();
            for packet in &edits {
                dispatch_native_text_for_owner(&mut p, &mut ime, packet);
            }
            // The mask alone cannot say whether the accent joined the
            // preceding character. Confirm the editor's actual rollback.
            let snapshot = p.root().text_input_snapshot(id).unwrap();
            let (restored, mark, _) =
                crate::platform::mac::ime_state::text_input_ranges(&snapshot).unwrap();
            assert!(mark.is_none());
            let cursor = if base.contains('\t') { 3 } else { 5 };
            assert_eq!(restored, Utf16TextRange::new(cursor, 0).unwrap());
            let calls = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(calls[0].0);
            assert_eq!(
                p.root().get_value(),
                expected,
                "base={base:?} prior={prior:?} update={update} calls={calls:?}"
            );
            if invalid == 12 {
                assert_eq!(prior, NSRange::new(5, 0));
            }
        }
    }
}

#[test]
fn cancel_preserves_the_prior_joined_caret() {
    for (base, x, erase, inserted, expected) in [
        ("👩💻ABC", 0, 0, "\u{200d}", "x👩‍💻ZABC"),
        ("👩💻ABC", 1, 1, "\u{200d}", "👩‍💻ZABC"),
        ("🇨 🇳ABC", 0, 1, "", "x🇨🇳ZABC"),
    ] {
        for rejected in [None, Some(1), Some(12)] {
            let (_, mut p, mut s, mut ime) = session(input().password().value(base));
            s.insert_text("x", NSRange::new(x, 0)).unwrap();
            s.insert_text(inserted, NSRange::new(2 - x, erase)).unwrap();
            s.set_marked_text("q", NSRange::new(1, 0), s.selected_range())
                .unwrap();
            if let Some(index) = rejected {
                s.insert_text("Q", NSRange::new(index, 1)).unwrap();
            }
            s.cancel_composition();
            s.insert_text("Z", s.selected_range()).unwrap();
            let result = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert_eq!(
                p.root().get_value(),
                expected,
                "base={base:?} status={result:?} rejected={rejected:?}"
            );
        }
    }
}

#[test]
fn cancel_a_new_mark_after_unmarking_a_rejected_commit() {
    let (_, mut p, mut s, mut ime) = session(input().password().value("ABCDE"));
    s.set_marked_text("x", NSRange::new(1, 0), NSRange::new(1, 0))
        .unwrap();
    s.insert_text("Q", NSRange::new(12, 1)).unwrap();
    s.commit_marked_text();
    s.set_marked_text("n", NSRange::new(1, 0), not_found_range())
        .unwrap();
    s.cancel_composition();
    let caret = s.selected_range();
    s.insert_text("Z", caret).unwrap();
    dispatch_session_events(&mut s, &mut p, &mut ime);
    assert_eq!(
        (caret, p.root().get_value()),
        (NSRange::new(2, 0), "AxZBCDE")
    );
}

#[test]
fn cancel_a_new_mark_after_a_successful_partial_commit() {
    let (_, mut p, mut s, mut ime) = session(input().password().value("ABCDE"));
    s.set_marked_text("pq", NSRange::new(2, 0), NSRange::new(1, 1))
        .unwrap();
    s.insert_text("Q", NSRange::new(1, 1)).unwrap();
    s.set_marked_text("p", NSRange::new(1, 0), not_found_range())
        .unwrap();
    s.cancel_composition();
    s.insert_text("X", not_found_range()).unwrap();
    s.insert_text("Z", NSRange::new(6, 0)).unwrap();
    let calls = dispatch_session_events(&mut s, &mut p, &mut ime);
    assert_eq!(p.root().get_value(), "AQXqCDZE", "calls={calls:?}");
}

#[test]
fn a_commit_beyond_a_tentative_deletion_can_still_be_replaced() {
    for (index, expected) in [(4, "Aa\u{301}xZCD"), (5, "Aa\u{301}xBZD")] {
        for mark in [false, true] {
            let (_, mut p, mut s, mut ime) = session(input().password().value("AaBCD"));
            s.insert_text("\u{301}x", NSRange::new(2, 0)).unwrap();
            s.insert_text("", NSRange::new(2, 3)).unwrap();
            let r = NSRange::new(index, 1);
            s.set_marked_text("m", NSRange::new(1, 0), r).unwrap();
            s.insert_text("K", not_found_range()).unwrap();
            if mark {
                s.set_marked_text("n", NSRange::new(1, 0), r).unwrap();
                s.insert_text("Z", not_found_range()).unwrap();
            } else {
                s.insert_text("Z", r).unwrap();
            }
            let calls = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert!(!calls[1].0);
            assert_eq!(p.root().get_value(), expected, "mark={mark} {calls:?}");
        }
    }
}

#[test]
fn an_unmark_after_a_rejected_replacement_reports_the_accepted_caret() {
    for mark in ["\u{301}x", "\u{301}💻"] {
        for replacement in ["Q", "QQ", "QQQQ"] {
            let (id, mut p, mut s, mut ime) = session(input().password().value("AaB"));
            s.set_marked_text(mark, NSRange::new(0, 1), NSRange::new(2, 0))
                .unwrap();
            s.insert_text(replacement, NSRange::new(2, 1)).unwrap();
            s.commit_marked_text();
            s.insert_text("Z", s.selected_range()).unwrap();
            let calls = dispatch_session_events(&mut s, &mut p, &mut ime);
            assert_eq!(
                p.root().get_value(),
                format!("Aa{mark}ZB"),
                "{replacement:?} {calls:?}"
            );
            sync_session_snapshot(&mut s, &p, id);
            assert_eq!(s.selected_range(), NSRange::new(4, 0));
        }
    }
}
