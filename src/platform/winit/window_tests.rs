use super::*;
use crate::core::drag::ExternalPaths;
use crate::core::event::{Modifiers, MouseButton};
use crate::elements::element::PointerEvent;
use crate::elements::{Div, div, input};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn dead_key_text_reaches_the_editor_as_one_insertion() {
    use winit::event::ElementState;
    use winit::keyboard::Key;

    let id = ElementId(1);
    let edits = Rc::new(RefCell::new(Vec::new()));
    let seen = edits.clone();
    let field = input().id(id).value("例").on_change(move |value| {
        seen.borrow_mut().push(value.to_owned());
    });
    let mut presenter = Presenter::with_root(Size::new(200.0, 100.0), field);
    presenter.set_focused_element(Some(id));
    let mut app = AppContext::new();
    let state = InputState::new(1.0);
    for (text, repeated, expected) in [("´q", false, "例´q"), ("e\u{301}", true, "例´qe\u{301}")]
    {
        let key = state.keyboard_input(
            &Key::Character("q".into()),
            Some(&text.into()),
            ElementState::Pressed,
            repeated,
        );
        let OrderedInputEvent::WinitKeyText(event, full) = key else {
            panic!("expected a key with its full text");
        };
        assert_eq!(event.is_repeat, repeated);
        assert_eq!(event.char, text.chars().next());
        assert!(dispatch_winit_key(&mut presenter, &mut app, true, &event, Some(&full)).0);
        assert_eq!(
            presenter.root().text_input_snapshot(id).unwrap().text(),
            expected
        );
    }
    assert_eq!(*edits.borrow(), ["例´q", "例´qe\u{301}"]);
    for expected in ["例´q", "例"] {
        assert!(dispatch_text_input_event_to(&mut presenter, id, &TextInputCommand::Undo).0);
        assert_eq!(
            presenter.root().text_input_snapshot(id).unwrap().text(),
            expected
        );
    }
}

#[test]
fn key_text_preserves_shortcuts_and_non_editor_bindings() {
    use crate::core::action::ActionId;
    use crate::core::event::KeyCode;
    use winit::event::ElementState;
    use winit::keyboard::{Key, ModifiersState};

    let id = ElementId(1);
    let calls = Rc::new(Cell::new(0));
    let seen = calls.clone();
    let action = ActionId::custom("app.q");
    let panel = ElementId(2);
    let root = div()
        .id(panel)
        .on_action(action.clone(), move || seen.set(seen.get() + 1))
        .child(input().id(id).value("a"));
    let mut p = Presenter::with_root(Size::new(200.0, 100.0), root);
    let mut app = AppContext::new();
    let mut state = InputState::new(1.0);
    for modifiers in [Modifiers::none(), Modifiers::ctrl(), Modifiers::meta()] {
        app.keymap_mut()
            .bind(KeyCode::Q, modifiers, action.clone())
            .unwrap();
    }
    for (native, focus, expected, value) in [
        (ModifiersState::empty(), panel, 1, "a"),
        (ModifiersState::CONTROL, id, 2, "a"),
        (ModifiersState::SUPER, id, 3, "a"),
        (ModifiersState::empty(), id, 3, "a´q"),
    ] {
        p.set_focused_element(Some(focus));
        state.translate(&WindowEvent::ModifiersChanged(native.into()));
        let key = state.keyboard_input(
            &Key::Character("q".into()),
            Some(&"´q".into()),
            ElementState::Pressed,
            false,
        );
        let OrderedInputEvent::WinitKeyText(event, full) = key else {
            panic!("expected a key with its full text");
        };
        assert!(dispatch_winit_key(&mut p, &mut app, true, &event, Some(&full)).0);
        assert_eq!(calls.get(), expected);
        assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), value);
    }
}

#[test]
fn single_scalar_and_key_release_keep_their_original_routes() {
    use winit::event::ElementState::{Pressed, Released};
    use winit::keyboard::{Key, NamedKey};

    let id = ElementId(1);
    let submits = Rc::new(Cell::new(0));
    let seen = submits.clone();
    let field = input().id(id).on_submit(move |_| seen.set(seen.get() + 1));
    let mut p = Presenter::with_root(Size::new(200.0, 100.0), field);
    p.set_focused_element(Some(id));
    let mut app = AppContext::new();
    let state = InputState::new(1.0);
    for (logical, text, pressed, ch) in [
        (Key::Character("💻".into()), "💻", Pressed, Some('💻')),
        (Key::Character("q".into()), "´q", Released, Some('´')),
        (Key::Named(NamedKey::Enter), "\r", Pressed, None),
    ] {
        let key = state.keyboard_input(&logical, Some(&text.into()), pressed, false);
        let OrderedInputEvent::Key { is_down, event } = key else {
            panic!("expected a regular key event");
        };
        assert_eq!(is_down, pressed.is_pressed());
        assert_eq!(event.char, ch);
        dispatch_winit_key(&mut p, &mut app, is_down, &event, None);
        assert_eq!(p.root().text_input_snapshot(id).unwrap().text(), "💻");
    }
    assert_eq!(submits.get(), 1);
}

#[test]
fn composition_updates_then_commits_once_in_the_focused_input() {
    let id = ElementId(1);
    let mut presenter = Presenter::with_root(Size::new(200.0, 100.0), input().id(id).value("例"));
    presenter.set_focused_element(Some(id));
    let mut session = ImeSession::Waiting(id);
    session.dispatch(&mut presenter, &Ime::Enabled);
    let mut ordered = Vec::new();
    for event in [
        Ime::Preedit("p".into(), None),
        Ime::Preedit("pin".into(), None),
        Ime::Preedit(String::new(), None),
        Ime::Commit("拼".into()),
    ] {
        append_winit_ime(event, &mut ordered);
    }
    assert_eq!(ordered.len(), 3);
    for (event, (expected, composing)) in
        ordered
            .iter()
            .zip([("例p", true), ("例pin", true), ("例拼", false)])
    {
        let OrderedInputEvent::WinitIme(event) = event else {
            panic!("composition should reach the text input");
        };
        assert!(session.dispatch(&mut presenter, event).0);
        let text = presenter
            .root()
            .text_input_snapshot(id)
            .expect("text field");
        assert_eq!(text.text(), expected);
        assert_eq!(text.composition().is_some(), composing);
    }
    assert!(
        session
            .dispatch(&mut presenter, &Ime::Preedit("音".into(), None))
            .0
    );
    assert!(
        session
            .dispatch(&mut presenter, &Ime::Preedit(String::new(), None))
            .0
    );
    let text = presenter
        .root()
        .text_input_snapshot(id)
        .expect("text field");
    assert_eq!(text.text(), "例拼");
    assert!(text.composition().is_none());
}

#[test]
fn a_native_drop_delivers_all_paths_together_to_the_target_at_its_position() {
    let paths = vec![PathBuf::from("first.txt"), PathBuf::from("second.txt")];
    let output = Rc::new(RefCell::new(Vec::new()));
    let hover = Rc::new(RefCell::new(Vec::new()));
    let root = div()
        .w(200.0)
        .h(100.0)
        .flex_row()
        .child(
            div()
                .w(100.0)
                .h(100.0)
                .on_drag_over::<ExternalPaths>({
                    let hover = Rc::clone(&hover);
                    move |over| hover.borrow_mut().push(over)
                })
                .on_drop_files(|_| {
                    panic!("a drop on the second target must not reach the first target")
                }),
        )
        .child(div().w(100.0).h(100.0).on_drop_files({
            let output = Rc::clone(&output);
            move |paths| output.borrow_mut().push(paths.to_vec())
        }));
    let size = Size::new(200.0, 100.0);
    let mut presenter = Presenter::with_root(size, root);
    presenter.layout(size).expect("drop targets lay out");
    presenter.paint();
    let dispatch = |presenter: &mut Presenter<Div>, events: &mut Vec<QueuedEvent>| {
        for event in events.drain(..) {
            let QueuedEvent::FileDrag(event) = event else {
                panic!("expected a file drag event");
            };
            presenter.dispatch_winit_file_drag(&event);
        }
    };
    let mut drag = NativeFileDrag::default();
    let mut events = Vec::new();
    let left = Point::new(50.0, 50.0);
    for cancel in [true, false] {
        for path in &paths {
            drag.push(
                &WindowEvent::HoveredFile(path.clone()),
                || Some(left),
                &mut events,
            );
        }
        dispatch(&mut presenter, &mut events);
        // A normal mouse release at the old target can precede either a
        // cancellation or the actual native drop at another target.
        let release = PointerEvent {
            kind: PointerEventKind::Up,
            position: left,
            button: Some(MouseButton::Left),
        };
        presenter.dispatch_winit_pointer(&release, Modifiers::none());
        assert!(presenter.is_dragging());
        if cancel {
            drag.push(&WindowEvent::HoveredFileCancelled, || None, &mut events);
            dispatch(&mut presenter, &mut events);
            assert!(!presenter.is_dragging());
            assert!(output.borrow().is_empty());
        }
    }
    assert_eq!(*hover.borrow(), [true, false, true]);

    let mut location = Some(Point::new(150.0, 50.0));
    for path in &paths {
        drag.push(
            &WindowEvent::DroppedFile(path.clone()),
            || Some(location.take().expect("sample the drop position once")),
            &mut events,
        );
    }
    drag.finish_drop(&mut events);
    dispatch(&mut presenter, &mut events);
    assert_eq!(*hover.borrow(), [true, false, true, false]);
    assert_eq!(*output.borrow(), [paths]);
}

#[test]
fn a_native_drop_without_position_cancels_hover_without_delivering_paths() {
    let size = Size::new(200.0, 100.0);
    let root = div()
        .w(200.0)
        .h(100.0)
        .on_drop_files(|_| panic!("a drop without a native position must not reach a target"));
    let mut presenter = Presenter::with_root(size, root);
    presenter.layout(size).expect("drop target lays out");
    presenter.paint();
    let paths = vec![PathBuf::from("first.txt"), PathBuf::from("second.txt")];
    presenter.dispatch_file_drag(&FileDragEvent::Entered {
        position: Point::new(50.0, 50.0),
        paths: paths.clone(),
    });

    let mut drag = NativeFileDrag::default();
    let mut events = Vec::new();
    for path in paths {
        drag.push(&WindowEvent::DroppedFile(path), || None, &mut events);
    }
    drag.finish_drop(&mut events);
    assert!(matches!(
        events.as_slice(),
        [QueuedEvent::FileDrag(FileDragEvent::Exited)]
    ));
    presenter.dispatch_file_drag(&FileDragEvent::Exited);
    // A later release at the last hovered point cannot deliver the old drag.
    presenter.dispatch_file_drag(&FileDragEvent::Dropped {
        position: Point::new(50.0, 50.0),
    });
}

#[test]
fn a_cancelled_hover_cannot_supply_paths_for_the_next_drop() {
    let mut drag = NativeFileDrag::default();
    let mut events = Vec::new();
    let position = || Some(Point::new(20.0, 30.0));
    for event in [
        WindowEvent::HoveredFile("cancelled".into()),
        WindowEvent::HoveredFileCancelled,
        WindowEvent::DroppedFile("first".into()),
        WindowEvent::DroppedFile("second".into()),
        WindowEvent::HoveredFile("next".into()),
    ] {
        drag.push(&event, position, &mut events);
    }
    assert!(matches!(
        events.as_slice(),
        [
            QueuedEvent::FileDrag(FileDragEvent::Entered { .. }),
            QueuedEvent::FileDrag(FileDragEvent::Exited),
            QueuedEvent::FileDrag(FileDragEvent::Entered { paths, .. }),
            QueuedEvent::FileDrag(FileDragEvent::Dropped { .. }),
            QueuedEvent::FileDrag(FileDragEvent::Entered { paths: next, .. }),
        ] if paths == &[PathBuf::from("first"), PathBuf::from("second")]
            && next == &[PathBuf::from("next")]
    ));
}

#[test]
fn a_drop_survives_focus_changes_or_an_early_release_outside_the_window() {
    for blur in [true, false] {
        let output = Rc::new(RefCell::new(Vec::new()));
        let root = div().w(100.0).h(100.0).on_drop_files({
            let output = Rc::clone(&output);
            move |paths| output.borrow_mut().push(paths.to_vec())
        });
        let size = Size::new(100.0, 100.0);
        let mut presenter = Presenter::with_root(size, root);
        presenter.layout(size).expect("drop target lays out");
        presenter.paint();
        let mut drag = NativeFileDrag::default();
        let mut events = Vec::new();
        let position = || Some(Point::new(50.0, 50.0));
        drag.push(&WindowEvent::HoveredFile("a".into()), position, &mut events);
        let QueuedEvent::FileDrag(hover) = events.pop().unwrap() else {
            unreachable!()
        };
        presenter.dispatch_winit_file_drag(&hover);
        assert!(presenter.is_dragging());

        if blur {
            for focused in [false, true] {
                assert!(!drag.push(&WindowEvent::Focused(focused), position, &mut events));
                presenter.handle_window_focus(focused);
            }
        } else {
            let release = PointerEvent {
                kind: PointerEventKind::Up,
                position: Point::new(-1.0, -1.0),
                button: Some(MouseButton::Left),
            };
            presenter.dispatch_winit_pointer(&release, Modifiers::none());
        }
        assert_eq!(presenter.is_dragging(), !blur);
        drag.push(&WindowEvent::DroppedFile("a".into()), position, &mut events);
        drag.finish_drop(&mut events);
        for event in events {
            let QueuedEvent::FileDrag(event) = event else {
                unreachable!()
            };
            presenter.dispatch_winit_file_drag(&event);
        }
        assert_eq!(*output.borrow(), [vec![PathBuf::from("a")]], "blur={blur}");
    }
}

#[test]
fn a_late_file_hover_after_cancellation_cannot_swallow_clicks() {
    use winit::event::{DeviceId, ElementState};

    let clicks = Rc::new(Cell::new(0));
    let button = div().w(100.0).h(100.0).on_click({
        let clicks = Rc::clone(&clicks);
        move || clicks.set(clicks.get() + 1)
    });
    let size = Size::new(100.0, 100.0);
    let mut presenter = Presenter::with_root(size, button);
    presenter.layout(size).expect("button lays out");
    presenter.paint();

    let mut drag = NativeFileDrag::default();
    let mut events = Vec::new();
    let position = Point::new(50.0, 50.0);
    for event in [
        WindowEvent::HoveredFileCancelled,
        WindowEvent::HoveredFile("late".into()),
    ] {
        drag.push(&event, || Some(position), &mut events);
    }
    for _ in 0..2 {
        for (state, kind) in [
            (ElementState::Pressed, PointerEventKind::Down),
            (ElementState::Released, PointerEventKind::Up),
        ] {
            let event = WindowEvent::MouseInput {
                device_id: DeviceId::dummy(),
                state,
                button: winit::event::MouseButton::Left,
            };
            assert!(!drag.push(&event, || None, &mut events));
            for event in events.drain(..) {
                let QueuedEvent::FileDrag(event) = event else {
                    unreachable!()
                };
                presenter.dispatch_winit_file_drag(&event);
            }
            let pointer = PointerEvent {
                kind,
                position,
                button: Some(MouseButton::Left),
            };
            presenter.dispatch_winit_pointer(&pointer, Modifiers::none());
        }
    }
    assert_eq!(clicks.get(), 2);
    assert!(!presenter.is_dragging());
}

#[test]
fn text_input_stays_inside_a_new_modal_before_paint() {
    use crate::advanced_ui::dialog;
    use crate::core::event::KeyCode;
    use crate::core::text_editing::ClipboardItem;

    const PAGE: ElementId = ElementId(401);
    const FIELD: ElementId = ElementId(402);
    const SIZE: Size = Size::new(480.0, 240.0);

    fn frame(
        p: &mut Presenter<Div>,
        app: &mut AppContext,
        open: bool,
        dispatch: impl FnOnce(&mut Presenter<Div>, &mut AppContext),
    ) {
        app.request_window_rebuild();
        FramePipeline::run_frame(
            app,
            p,
            &mut |_| {
                div()
                    .child(input().id(PAGE).accessibility_label("Page"))
                    .child(dialog("Edit", input().id(FIELD).accessibility_label("Name")).open(open))
            },
            SIZE,
            IdlePolicy::AlwaysDraw,
            |p, app| {
                dispatch(p, app);
                Ok(())
            },
            |_, _| Ok(FramePresentation::Presented(None)),
        )
        .unwrap();
    }

    let text = |p: &Presenter<Div>, id| p.root().text_input_snapshot(id).unwrap().text().to_owned();
    let typed = KeyEvent::new(KeyCode::X, Modifiers::none()).with_char('x');
    let paste = KeyEvent::new(KeyCode::V, Modifiers::meta()).with_char('v');
    for (composing, focus_requested) in [(false, false), (true, false), (true, true)] {
        let mut app = AppContext::new();
        app.write_to_clipboard(ClipboardItem::new_string("paste"))
            .unwrap();
        let mut p = Presenter::with_root(SIZE, div());
        app.focus(PAGE);
        frame(&mut p, &mut app, false, |_, _| {});
        let mut session = ImeSession::Waiting(PAGE);
        session.dispatch(&mut p, &Ime::Enabled);
        if composing {
            assert!(session.dispatch(&mut p, &Ime::Preedit("p".into(), None)).0);
        }
        if focus_requested {
            app.focus(FIELD);
        }
        frame(&mut p, &mut app, true, |p, app| {
            assert!(p.scene().overlays().is_empty());
            if focus_requested {
                assert_eq!(p.focused_element(), Some(FIELD));
                // Late events cannot commit to the old editor or spill into the new one.
                assert!(!session.dispatch(p, &Ime::Commit("迟".into())).0);
                assert!(session.release_if_focus_changed(p, Some(FIELD)).0);
                assert_eq!(text(p, PAGE), "");
                assert_eq!(p.focused_element(), Some(FIELD));
                assert!(dispatch_winit_key(p, app, true, &typed, None).0);
                assert_eq!(text(p, FIELD), "x");
            } else {
                assert_eq!(p.focused_element(), Some(PAGE));
                let before = if composing { "p" } else { "" };
                assert!(!dispatch_winit_key(p, app, true, &typed, None).0);
                dispatch_winit_key(p, app, true, &paste, None);
                assert!(
                    !session
                        .dispatch(p, &Ime::Preedit("pin".into(), Some((0, 1))))
                        .0
                );
                assert_eq!(text(p, PAGE), before);
                assert!(!session.dispatch(p, &Ime::Commit("拼".into())).0);
                assert_eq!(text(p, PAGE), before);
                assert_eq!(text(p, FIELD), "");
            }
        });
        assert_eq!(p.focused_element(), Some(FIELD));
        session.release_if_focus_changed(&mut p, Some(FIELD));
        assert_eq!(text(&p, PAGE), "");

        let mut fresh = ImeSession::Waiting(FIELD);
        fresh.dispatch(&mut p, &Ime::Enabled);
        assert!(fresh.dispatch(&mut p, &Ime::Commit("好".into())).0);
        assert_eq!(text(&p, FIELD), if focus_requested { "x好" } else { "好" });
        frame(&mut p, &mut app, false, |_, _| {});
        assert_eq!(p.focused_element(), Some(PAGE));
        assert!(dispatch_winit_key(&mut p, &mut app, true, &typed, None).0);
        assert_eq!(text(&p, PAGE), "x");
    }
}

fn check_inactive_toolbar_input(read_only: bool) {
    use crate::advanced_ui::{dialog, toolbar};
    use crate::core::action::StandardAction;
    use crate::core::event::KeyCode;
    use crate::core::text_editing::ClipboardItem;

    let field = ElementId::new();
    let view = |inactive: bool| {
        toolbar("Tools")
            .disabled(inactive && !read_only)
            .read_only(inactive && read_only)
            .child(dialog(
                "Edit",
                input().id(field).accessibility_label("Name").value(""),
            ))
    };
    let size = Size::new(480.0, 240.0);
    let mut p = Presenter::with_root(size, view(false));
    p.layout(size).unwrap();
    p.paint();
    p.sync_modal_focus(None);
    assert_eq!(p.focused_element(), Some(field));

    let mut app = AppContext::new();
    app.write_to_clipboard(ClipboardItem::new_string("paste"))
        .unwrap();
    let key = KeyEvent::new(KeyCode::X, Modifiers::none()).with_char('x');
    let mut ime = ImeSession::Waiting(field);
    ime.dispatch(&mut p, &Ime::Enabled);

    // The dialog stays open and the focused editor keeps the same ID.
    let [blocked, enabled] = [true, false].map(|inactive| {
        app.request_window_rebuild();
        p.rebuild_if_needed(&mut app, &mut |_| view(inactive));
        p.layout(size).unwrap();
        assert_eq!(p.focused_element(), Some(field));
        // Check the dialog directly even when the toolbar hides it from the IME.
        let text = |p: &Presenter<crate::advanced_ui::Toolbar>| {
            p.root().children()[0]
                .text_input_snapshot(field)
                .unwrap()
                .text()
                .to_owned()
        };
        app.queue_menu_action(StandardAction::Paste.into());
        p.dispatch_menu_actions(&mut app);
        let pasted = text(&p);
        dispatch_winit_key(&mut p, &mut app, true, &key, None);
        let typed = text(&p);
        ime.dispatch(&mut p, &Ime::Preedit("p".into(), Some((0, 1))));
        let composing = text(&p);
        ime.dispatch(&mut p, &Ime::Commit("拼".into()));
        let committed = text(&p);
        p.paint();
        p.sync_modal_focus(Some(field));
        assert_eq!(p.focused_element(), Some(field));
        [pasted, typed, composing, committed]
    });

    assert_eq!(enabled, ["paste", "pastex", "pastexp", "pastex拼"]);
    assert_eq!(blocked, ["", "", "", ""]);
}

#[test]
fn disabled_toolbar_blocks_input_to_its_focused_dialog() {
    check_inactive_toolbar_input(false);
}

#[test]
fn read_only_toolbar_blocks_input_to_its_focused_dialog() {
    check_inactive_toolbar_input(true);
}

#[test]
fn a_dialog_inside_selectable_text_can_cancel_the_same_preedit_it_received() {
    use crate::advanced_ui::dialog;
    use crate::elements::selection_scope;

    for cancel in [Ime::Disabled, Ime::Preedit(String::new(), None)] {
        let field = ElementId::new();
        let root = selection_scope(dialog("Edit", input().id(field).value("A")));
        let size = Size::new(480.0, 240.0);
        let mut p = Presenter::with_root(size, root);
        p.layout(size).unwrap();
        p.set_focused_element(Some(field));
        p.paint();
        let mut ime = ImeSession::Waiting(field);
        ime.dispatch(&mut p, &Ime::Enabled);
        assert!(ime.dispatch(&mut p, &Ime::Preedit("拼".into(), None)).0);
        assert_eq!(p.root().text_input_snapshot(field).unwrap().text(), "A拼");
        ime.dispatch(&mut p, &cancel);
        let snapshot = p.root().text_input_snapshot(field).unwrap();
        assert_eq!(snapshot.text(), "A");
        assert!(snapshot.composition().is_none());
    }
}

#[test]
fn disabling_an_ancestor_cannot_trap_preedit_in_a_dialog() {
    check_inactive_toolbar(|tools| tools.disabled(true), true);
}

#[test]
fn an_inactive_toolbar_releases_preedit_without_an_ime_disabled_event() {
    check_inactive_toolbar(|tools| tools.disabled(true), false);
    check_inactive_toolbar(|tools| tools.read_only(true), false);
}

fn check_inactive_toolbar(
    deactivate: impl Fn(crate::advanced_ui::Toolbar) -> crate::advanced_ui::Toolbar,
    send_disabled: bool,
) {
    use crate::advanced_ui::{dialog, toolbar};
    use crate::elements::element::element_by_id_mut;
    use crate::elements::selection_scope;

    let field = ElementId::new();
    let view = |inactive| {
        let tools = toolbar("Tools");
        let tools = if inactive { deactivate(tools) } else { tools };
        selection_scope(tools.child(dialog(
            "Edit",
            input().id(field).accessibility_label("Name"),
        )))
    };
    let size = Size::new(480.0, 240.0);
    let mut p = Presenter::with_root(size, view(false));
    p.layout(size).unwrap();
    p.paint();
    p.sync_modal_focus(None);
    let mut ime = ImeSession::Waiting(field);
    ime.dispatch(&mut p, &Ime::Enabled);
    assert!(ime.dispatch(&mut p, &Ime::Preedit("拼".into(), None)).0);
    let mut app = AppContext::new();
    app.request_window_rebuild();
    p.rebuild_if_needed(&mut app, &mut |_| view(true));
    p.layout(size).unwrap();
    assert_eq!(p.focused_element(), Some(field));
    // The editor retains its mark until the platform cancels it.
    let editor = element_by_id_mut(p.root_mut(), field).unwrap();
    assert_eq!(editor.text_input_snapshot(field).unwrap().text(), "拼");
    let owner = p
        .focused_element()
        .filter(|id| p.root().text_input_snapshot(*id).is_some());
    if send_disabled {
        assert!(ime.dispatch(&mut p, &Ime::Disabled).0);
    } else {
        assert_eq!(ime.release_if_focus_changed(&mut p, owner), (true, true));
    }

    app.request_window_rebuild();
    p.rebuild_if_needed(&mut app, &mut |_| view(false));
    p.layout(size).unwrap();
    assert!(!ime.dispatch(&mut p, &Ime::Commit("迟".into())).0);
    let snapshot = p.root().text_input_snapshot(field).unwrap();
    assert_eq!(snapshot.text(), "");
    assert!(snapshot.composition().is_none());
}

#[test]
fn hidden_editors_drop_their_mark_before_reopening() {
    let id = ElementId::new();
    reopen_editor(|| input().id(id).accessibility_label("Name").into());
}

#[test]
fn hidden_input_with_a_derived_id_drops_its_mark() {
    reopen_editor(|| input().accessibility_label("Name").into());
}

#[test]
fn hidden_text_area_with_a_derived_id_drops_its_mark() {
    reopen_editor(|| {
        crate::elements::text_area()
            .accessibility_label("Notes")
            .into()
    });
}

fn reopen_editor(editor: impl Fn() -> crate::elements::AnyElement) {
    use crate::advanced_ui::{Tooltip, dialog};
    use crate::elements::selection_scope;

    for (close_dialog, disable_ime) in [(true, false), (false, true), (false, false)] {
        let view = |hidden: bool| {
            let child = dialog("Edit", editor())
                .id("edit")
                .open(!hidden || !close_dialog);
            selection_scope(Tooltip::new(child, "Help").disabled(hidden && !close_dialog))
        };
        let size = Size::new(480.0, 240.0);
        let mut p = Presenter::with_root(size, view(false));
        p.layout(size).unwrap();
        p.paint();
        p.sync_modal_focus(None);
        let field = p.focused_element().expect("dialog focuses its editor");
        let mut ime = ImeSession::Waiting(field);
        ime.dispatch(&mut p, &Ime::Enabled);
        assert!(ime.dispatch(&mut p, &Ime::Preedit("拼".into(), None)).0);
        let mut app = AppContext::new();
        for hidden in [true, false] {
            app.request_window_rebuild();
            p.rebuild_if_needed(&mut app, &mut |_| view(hidden));
            p.layout(size).unwrap();
            p.paint();
            if hidden {
                assert!(p.root().text_input_snapshot(field).is_none());
                if disable_ime {
                    ime.dispatch(&mut p, &Ime::Disabled);
                } else {
                    ime.release_if_focus_changed(&mut p, None);
                }
                assert!(!ime.dispatch(&mut p, &Ime::Commit("迟".into())).0);
            }
        }
        let snapshot = p.root().text_input_snapshot(field).unwrap();
        assert_eq!(snapshot.text(), "");
        assert!(snapshot.composition().is_none());
    }
}

#[test]
fn hiding_an_editor_without_a_mark_does_not_cancel_or_redraw() {
    use crate::advanced_ui::dialog;
    let id = ElementId::new();
    let view = |hidden| dialog("Edit", input().id(id).disabled(hidden)).open(!hidden);
    let size = Size::new(480.0, 240.0);
    let mut p = Presenter::with_root(size, view(false));
    p.layout(size).unwrap();
    p.paint();
    p.set_focused_element(Some(id));
    let mut ime = ImeSession::Waiting(id);
    ime.dispatch(&mut p, &Ime::Enabled);
    let mut app = AppContext::new();
    app.request_window_rebuild();
    p.rebuild_if_needed(&mut app, &mut |_| view(true));
    p.layout(size).unwrap();
    p.paint();
    assert!(p.root().text_input_snapshot(id).is_none());
    assert_eq!(ime.dispatch(&mut p, &Ime::Disabled), (false, false));
    assert_eq!(ime.release_if_focus_changed(&mut p, None), (true, false));
}
