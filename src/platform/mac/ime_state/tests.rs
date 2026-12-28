use super::*;
use crate::core::Size;
use crate::core::text_editing::{TextRange, TextSelection};
use crate::elements::{div, input};

#[test]
fn a_modal_taking_focus_after_dispatch_cancels_background_preedit() {
    use crate::advanced_ui::dialog;
    use crate::core::app::AppContext;

    let page = ElementId::new();
    let field = ElementId::new();
    let view = |open| {
        div()
            .child(input().id(page).accessibility_label("Page"))
            .child(dialog("Edit", input().id(field).accessibility_label("Name")).open(open))
    };
    let size = Size::new(480., 240.);
    let mut p = Presenter::with_root(size, view(false));
    p.layout(size).unwrap();
    p.paint();
    p.set_focused_element(Some(page));
    let mut state = NativeImeState::default();
    let begin = TextInputCommand::BeginComposition("p".into());
    assert!(dispatch_text_input_event_for_owner(&mut p, &mut state, &begin).0);
    let mut app = AppContext::new();
    app.request_window_rebuild();
    p.rebuild_if_needed(&mut app, &mut |_| view(true));
    p.layout(size).unwrap();
    let commit = TextInputCommand::CommitComposition("拼".into());
    assert!(!dispatch_text_input_event_for_owner(&mut p, &mut state, &commit).0);
    assert_eq!(p.focused_element(), Some(page));
    assert_eq!(state.composition_owner, Some(page));
    p.paint();
    p.sync_modal_focus(Some(page));
    assert_eq!(p.focused_element(), Some(field));
    let mut discarded = false;
    let (snapshot, redraw) = snapshot_for_sync(&mut p, &mut state, || discarded = true);
    assert_eq!(snapshot.unwrap().text(), "");
    let original = p.root().text_input_snapshot(page).unwrap();
    assert_eq!(original.text(), "");
    assert!(original.composition().is_none());
    assert!(discarded && redraw);
    assert_eq!(state.composition_owner, None);
    let (_, redraw) = snapshot_for_sync(&mut p, &mut state, || panic!("already cancelled"));
    assert!(!redraw);
}

#[test]
fn a_disabled_wrapper_hides_the_editor_without_changing_focus() {
    use crate::advanced_ui::Tooltip;
    use crate::core::app::AppContext;

    let field = ElementId::new();
    let view = |disabled| Tooltip::new(input().id(field), "Name").disabled(disabled);
    let size = Size::new(480., 240.);
    let mut p = Presenter::with_root(size, view(false));
    p.layout(size).unwrap();
    p.set_focused_element(Some(field));
    let mut state = NativeImeState::default();
    let begin = TextInputCommand::BeginComposition("p".into());
    assert!(dispatch_text_input_event_for_owner(&mut p, &mut state, &begin).0);
    let mut app = AppContext::new();
    for disabled in [true, false] {
        app.request_window_rebuild();
        p.rebuild_if_needed(&mut app, &mut |_| view(disabled));
        p.layout(size).unwrap();
        assert_eq!(p.focused_element(), Some(field));
        let mut discarded = false;
        let (snapshot, redraw) = snapshot_for_sync(&mut p, &mut state, || discarded = true);
        assert_eq!((discarded, redraw), (disabled, disabled));
        if disabled {
            assert!(snapshot.is_none());
        } else {
            assert_eq!(snapshot.unwrap().text(), "");
        }
    }
}

#[test]
fn snapshot_ranges_are_document_absolute_utf16_offsets() {
    let snapshot =
        TextInputSnapshot::new("a😀z", TextSelection::new(1, 5), TextRange::new(1, 6).ok());

    let (selected, marked, caret) =
        text_input_ranges(&snapshot).expect("snapshot ranges should convert");

    assert_eq!(selected, Utf16TextRange::new(1, 2).expect("valid range"));
    assert_eq!(marked, Utf16TextRange::new(1, 3).ok());
    assert_eq!(caret, Utf16TextRange::new(3, 0).expect("valid caret"));
}

#[test]
fn rebuild_that_removes_the_owner_clears_stale_focus_and_composition() {
    let owner = ElementId::new();
    let viewport = Size::new(200.0, 80.0);
    let mut presenter = Presenter::with_root(viewport, div().child(input().id(owner)));
    presenter.set_focused_element(Some(owner));
    let mut ime_state = NativeImeState::default();
    assert_eq!(
        ime_state.target_for_event(
            &TextInputCommand::BeginComposition("marked".to_string()),
            Some(owner)
        ),
        Some(owner)
    );

    *presenter.root_mut() = div();

    assert_eq!(
        take_lost_composition_owner(&mut presenter, &mut ime_state),
        Some(owner)
    );
    assert_eq!(presenter.focused_element(), None);
    assert_eq!(
        ime_state.target_for_event(
            &TextInputCommand::UpdateComposition("stale".to_string()),
            None
        ),
        None
    );
}

#[test]
fn failed_begin_composition_clears_owner_and_requires_marked_text_discard() {
    let focused = ElementId::new();
    let viewport = Size::new(200.0, 80.0);
    // A focused Div rejects text-input commands, so begin returns handled=false.
    let mut presenter = Presenter::with_root(viewport, div().id(focused));
    presenter.set_focused_element(Some(focused));
    let mut ime_state = NativeImeState::default();
    let begin = TextInputCommand::BeginComposition("draft".to_string());

    let Some(target) = ime_state.target_for_event(&begin, presenter.focused_element()) else {
        panic!("begin should claim the focused element");
    };
    let (handled, redraw_requested) = dispatch_text_input_event_to(&mut presenter, target, &begin);
    assert!(!handled);
    assert!(!redraw_requested);
    assert!(
        clear_owner_after_rejected_begin(&mut ime_state, handled, &begin, target),
        "rejected begin must clear the owner and signal native marked-text discard"
    );
    assert_eq!(
        ime_state.target_for_event(
            &TextInputCommand::UpdateComposition("stale".to_string()),
            Some(focused),
        ),
        None
    );
    assert_eq!(
        ime_state.target_for_event(
            &TextInputCommand::CommitComposition("stale".to_string()),
            Some(focused),
        ),
        None
    );
    // Without an owner, focus-loss cancel cannot reach discard_marked_text; the failed-begin
    // path must have already requested that discard (asserted true above).
    assert_eq!(
        take_lost_composition_owner(&mut presenter, &mut ime_state),
        None
    );
}

#[test]
fn failed_begin_composition_replacing_also_requires_marked_text_discard() {
    let focused = ElementId::new();
    let viewport = Size::new(200.0, 80.0);
    let mut presenter = Presenter::with_root(viewport, div().id(focused));
    presenter.set_focused_element(Some(focused));
    let mut ime_state = NativeImeState::default();
    let begin = TextInputCommand::BeginCompositionReplacing {
        text: "draft".to_string(),
        replacement_range: Utf16TextRange::new(0, 0).expect("valid range"),
    };

    let Some(target) = ime_state.target_for_event(&begin, presenter.focused_element()) else {
        panic!("begin-replacing should claim the focused element");
    };
    let (handled, _) = dispatch_text_input_event_to(&mut presenter, target, &begin);
    assert!(!handled);
    assert!(clear_owner_after_rejected_begin(
        &mut ime_state,
        handled,
        &begin,
        target
    ));
    assert_eq!(
        ime_state.target_for_event(
            &TextInputCommand::UpdateComposition("stale".to_string()),
            Some(focused),
        ),
        None
    );
}

#[test]
fn successful_begin_composition_keeps_composition_owner_without_discard() {
    let owner = ElementId::new();
    let viewport = Size::new(200.0, 80.0);
    let mut presenter = Presenter::with_root(viewport, input().id(owner));
    presenter.set_focused_element(Some(owner));
    let mut ime_state = NativeImeState::default();
    let begin = TextInputCommand::BeginComposition("draft".to_string());

    let Some(target) = ime_state.target_for_event(&begin, presenter.focused_element()) else {
        panic!("begin should claim the focused input");
    };
    let (handled, _) = dispatch_text_input_event_to(&mut presenter, target, &begin);
    assert!(handled);
    assert!(!clear_owner_after_rejected_begin(
        &mut ime_state,
        handled,
        &begin,
        target
    ));
    assert_eq!(
        ime_state.target_for_event(
            &TextInputCommand::UpdateComposition("draft2".to_string()),
            Some(owner),
        ),
        Some(owner)
    );
}

#[test]
fn failed_insert_replacing_preserves_owner_and_marked_text_for_recovery() {
    let owner = ElementId::new();
    let mut presenter =
        Presenter::with_root(Size::new(200.0, 80.0), input().id(owner).value("hello"));
    presenter.set_focused_element(Some(owner));
    let mut ime_state = NativeImeState::default();
    let begin = TextInputCommand::BeginComposition("e\u{301}".to_string());
    let target = ime_state
        .target_for_event(&begin, presenter.focused_element())
        .expect("begin should claim the focused input");
    assert!(dispatch_text_input_event_to(&mut presenter, target, &begin).0);
    let before = presenter.root().text_input_snapshot(owner);
    assert_eq!(
        before.as_ref().expect("input snapshot").text(),
        "helloe\u{301}"
    );
    assert!(
        before
            .as_ref()
            .expect("input snapshot")
            .composition()
            .is_some()
    );

    let insert = TextInputCommand::InsertTextReplacing {
        text: "x".to_string(),
        replacement_range: Utf16TextRange::new(5, 1).expect("valid UTF-16 range"),
    };
    let target = ime_state
        .target_for_event(&insert, presenter.focused_element())
        .expect("insert should target the focused input");
    assert_eq!(
        dispatch_text_input_event_to(&mut presenter, target, &insert),
        (false, false)
    );
    assert_eq!(ime_state.composition_owner, Some(owner));
    assert_eq!(presenter.root().text_input_snapshot(owner), before);

    let update = TextInputCommand::UpdateComposition("updated".to_string());
    let target = ime_state
        .target_for_event(&update, presenter.focused_element())
        .expect("update should retain its composition owner");
    assert!(dispatch_text_input_event_to(&mut presenter, target, &update).0);
    assert_eq!(
        presenter
            .root()
            .text_input_snapshot(owner)
            .expect("input snapshot")
            .text(),
        "helloupdated"
    );
    let cancel = TextInputCommand::CancelComposition;
    let target = ime_state
        .target_for_event(&cancel, presenter.focused_element())
        .expect("cancel should reach the composition owner");
    assert!(dispatch_text_input_event_to(&mut presenter, target, &cancel).0);
    assert_eq!(ime_state.composition_owner, None);
    let restored = presenter
        .root()
        .text_input_snapshot(owner)
        .expect("input snapshot");
    assert_eq!(restored.text(), "hello");
    assert!(restored.composition().is_none());
}

#[test]
fn rejected_commit_keeps_focus_loss_cancellation_reachable() {
    let owner = ElementId::new();
    let mut presenter =
        Presenter::with_root(Size::new(200.0, 80.0), input().id(owner).value("hello"));
    presenter.set_focused_element(Some(owner));
    let mut ime_state = NativeImeState::default();
    assert!(
        dispatch_text_input_event_for_owner(
            &mut presenter,
            &mut ime_state,
            &TextInputCommand::BeginComposition("draft".into())
        )
        .0
    );
    assert_eq!(
        dispatch_text_input_event_for_owner(
            &mut presenter,
            &mut ime_state,
            &TextInputCommand::CommitCompositionReplacing {
                text: "rejected".into(),
                replacement_range: Utf16TextRange::new(100, 1).expect("range"),
            }
        ),
        (false, false, false)
    );
    assert_eq!(ime_state.accepted_mark.as_deref(), Some("draft"));
    presenter.set_focused_element(None);
    let lost_owner = take_lost_composition_owner(&mut presenter, &mut ime_state)
        .expect("focus loss must still find the composition owner");
    assert_eq!(lost_owner, owner);
    assert!(ime_state.accepted_mark.is_none());
    assert!(
        dispatch_text_input_event_to(
            &mut presenter,
            lost_owner,
            &TextInputCommand::CancelComposition
        )
        .0
    );
    assert_eq!(ime_state.composition_owner, None);
    let restored = presenter
        .root()
        .text_input_snapshot(owner)
        .expect("snapshot");
    assert_eq!(restored.text(), "hello");
    assert!(restored.composition().is_none());
}

#[test]
fn rejected_begin_cancels_the_still_active_editor_composition() {
    let owner = ElementId::new();
    let mut presenter =
        Presenter::with_root(Size::new(200.0, 80.0), input().id(owner).value("hello"));
    presenter.set_focused_element(Some(owner));
    let mut ime_state = NativeImeState::default();
    assert!(
        dispatch_text_input_event_for_owner(
            &mut presenter,
            &mut ime_state,
            &TextInputCommand::BeginComposition("draft".into())
        )
        .0
    );
    assert_eq!(
        dispatch_text_input_event_for_owner(
            &mut presenter,
            &mut ime_state,
            &TextInputCommand::CommitCompositionReplacing {
                text: "rejected".into(),
                replacement_range: Utf16TextRange::new(100, 1).expect("range"),
            }
        ),
        (false, false, false)
    );
    assert_eq!(
        dispatch_text_input_event_for_owner(
            &mut presenter,
            &mut ime_state,
            &TextInputCommand::BeginComposition("next".into())
        ),
        (false, true, true)
    );
    assert_eq!(ime_state.composition_owner, None);
    let restored = presenter
        .root()
        .text_input_snapshot(owner)
        .expect("snapshot");
    assert_eq!(restored.text(), "hello");
    assert!(restored.composition().is_none());
    assert!(
        dispatch_text_input_event_for_owner(
            &mut presenter,
            &mut ime_state,
            &TextInputCommand::BeginComposition("resume".into())
        )
        .0
    );
}

#[test]
fn invalid_snapshot_discard_cancels_logical_composition_owner() {
    let owner = ElementId::new();
    let viewport = Size::new(200.0, 80.0);
    let mut presenter = Presenter::with_root(viewport, div().child(input().id(owner)));
    presenter.set_focused_element(Some(owner));
    let mut ime_state = NativeImeState::default();
    let begin = TextInputCommand::BeginComposition("marked".to_string());

    let Some(target) = ime_state.target_for_event(&begin, presenter.focused_element()) else {
        panic!("begin should claim the focused input");
    };
    let (begin_handled, _) = dispatch_text_input_event_to(&mut presenter, target, &begin);
    assert!(begin_handled);
    assert_eq!(ime_state.composition_owner, Some(owner));
    assert!(
        presenter
            .root()
            .text_input_snapshot(owner)
            .and_then(|snapshot| snapshot.composition())
            .is_some()
    );

    let redraw_requested =
        cancel_logical_composition_after_native_discard(&mut presenter, &mut ime_state);

    assert!(
        redraw_requested,
        "CancelComposition after invalid snapshot must request a redraw"
    );
    assert_eq!(ime_state.composition_owner, None);
    assert!(
        presenter
            .root()
            .text_input_snapshot(owner)
            .and_then(|snapshot| snapshot.composition())
            .is_none()
    );
    let resume = TextInputCommand::BeginComposition("resume".to_string());
    let Some(resume_target) = ime_state.target_for_event(&resume, presenter.focused_element())
    else {
        panic!("resume begin should claim the focused input");
    };
    let (rebegin_handled, _) = dispatch_text_input_event_to(&mut presenter, resume_target, &resume);
    assert!(rebegin_handled);
    assert_eq!(ime_state.composition_owner, Some(owner));
}
