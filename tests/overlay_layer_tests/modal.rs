use super::*;

#[test]
fn escape_dismisses_one_modal_before_background_cancel_handlers() {
    const INNER: ElementId = ElementId(41_301);
    let page_cancel = Rc::new(Cell::new(0));
    let mut session = mount(WINDOW, |_| {
        let page_cancel = Rc::clone(&page_cancel);
        let field = input()
            .id(SECOND)
            .accessibility_label("Title")
            .on_cancel(|| panic!("the dialog owns Escape"));
        let outer = div()
            .child(ui::button("Outer").id(FIRST))
            .child(ui::dialog("Inner", field).id(INNER));
        div().child(ui::dialog("Outer", outer).id(DIALOG)).child(
            div().on_action(StandardAction::Cancel, move || {
                page_cancel.set(page_cancel.get() + 1)
            }),
        )
    })
    .expect("mount dialogs");

    assert_eq!(session.focused_element(), Some(SECOND));
    assert_eq!(session.scene().overlays().len(), 2);
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(page_cancel.get(), 0, "the page cannot steal Escape");
    assert!(session.accessibility_tree().unwrap().find(INNER).is_none());
    assert_eq!(session.scene().overlays().len(), 1);
    assert_eq!(session.scene().overlays()[0].owner, DIALOG);
    assert_eq!(session.focused_element(), Some(FIRST));

    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(page_cancel.get(), 0);
    assert!(session.scene().overlays().is_empty());

    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(page_cancel.get(), 1, "the page handles Escape again");
}

fn check_toolbar_escape(disabled: bool, read_only: bool) {
    for wrapped in [false, true] {
        let dismissed = Rc::new(Cell::new(0));
        let mut session = mount(WINDOW, |_| {
            let dismissed = Rc::clone(&dismissed);
            let dialog = ui::dialog("Confirm", ui::button("Continue").id(FIRST))
                .id(DIALOG)
                .on_dismiss(move || dismissed.set(dismissed.get() + 1));
            let tools = ui::toolbar("Tools").disabled(disabled).read_only(read_only);
            let tools = if wrapped {
                tools.child(div().child(dialog).on_action(StandardAction::Cancel, || {
                    panic!("Cancel reached the wrapper inside the toolbar")
                }))
            } else {
                tools.child(dialog)
            };
            let section = div().child(tools).on_action(StandardAction::Cancel, || {
                panic!("Cancel reached the ancestor")
            });
            div().child(section).child(
                div().on_action(StandardAction::Cancel, || panic!("Cancel reached the page")),
            )
        })
        .expect("mount a dialog in a toolbar");
        assert_eq!(session.scene().overlays().len(), 1);
        assert_eq!(session.scene().overlays()[0].owner, DIALOG);

        let handled = session.dispatch_key_event(&key(KeyCode::Escape));
        if disabled || read_only {
            assert_eq!(dismissed.get(), 0, "Escape bypassed the inactive toolbar");
            assert_eq!(session.scene().overlays().len(), 1);
            assert_eq!(session.scene().overlays()[0].owner, DIALOG);
        } else {
            assert!(handled);
            assert_eq!(dismissed.get(), 1);
            assert!(session.scene().overlays().is_empty());
        }
    }
}

#[test]
fn escape_respects_a_disabled_toolbar_around_a_dialog() {
    check_toolbar_escape(true, false);
}

#[test]
fn escape_respects_a_read_only_toolbar_around_a_dialog() {
    check_toolbar_escape(false, true);
}

#[test]
fn escape_dismisses_a_dialog_in_an_enabled_toolbar_before_ancestor_cancel() {
    check_toolbar_escape(false, false);
}

fn open_details(id: ElementId) -> ui::Popover {
    ui::popover("Details", ui::button("Anchor"), ui::text("Info"))
        .id(id)
        .open(true)
}

#[test]
fn escape_closes_the_popover_in_a_modal_before_the_page_can_cancel() {
    let calls = Rc::new(Cell::new(0));
    let mut session = mount(WINDOW, |_| {
        let calls = Rc::clone(&calls);
        div()
            .child(ui::dialog("Outer", open_details(FIRST)).id(DIALOG))
            .child(div().on_action(StandardAction::Cancel, move || calls.set(calls.get() + 1)))
    })
    .expect("mount popover in dialog");
    assert_eq!(session.scene().overlays().len(), 2);
    assert_eq!(session.scene().overlays()[1].owner, FIRST);

    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(calls.get(), 0, "the page cannot steal Escape");
    assert_eq!(session.scene().overlays().len(), 1);
    assert_eq!(session.scene().overlays()[0].owner, DIALOG);
}

#[test]
fn escape_reaches_the_app_only_after_both_popovers_and_the_modal_close() {
    struct Cancel(Rc<Cell<u32>>);
    impl ActionHandler for Cancel {
        fn action_handler_name(&self) -> &str {
            "app"
        }

        fn run_action(&mut self, action: &ActionId) -> ActionOutcome {
            if *action != ActionId::Standard(StandardAction::Cancel) {
                return ActionOutcome::Ignored;
            }
            self.0.set(self.0.get() + 1);
            ActionOutcome::handled("app")
        }
    }

    let calls = Rc::new(Cell::new(0));
    let mut session = mount(WINDOW, |_| {
        let field = input()
            .id(BEHIND)
            .accessibility_label("Title")
            .on_cancel(|| panic!("the focused sibling cannot steal Escape"));
        let content = div()
            .child(field)
            .child(open_details(FIRST))
            .child(open_details(SECOND));
        ui::dialog("Outer", content).id(DIALOG)
    })
    .expect("mount two popovers");
    session
        .app_context_mut()
        .add_action_handler(Cancel(calls.clone()));
    assert_eq!(session.focused_element(), Some(BEHIND));
    assert_eq!(session.scene().overlays().len(), 3);
    for remaining in [&[DIALOG, FIRST][..], &[DIALOG][..], &[][..]] {
        assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
        assert_eq!(calls.get(), 0);
        let owners: Vec<_> = session.scene().overlays().iter().map(|o| o.owner).collect();
        assert_eq!(owners, remaining);
    }
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(calls.get(), 1);
}

#[test]
fn escape_keeps_focused_input_priority_without_a_modal() {
    let calls = Rc::new(Cell::new(0));
    let mut session = mount(WINDOW, |_| {
        let calls = Rc::clone(&calls);
        let field = input()
            .id(FIRST)
            .accessibility_label("Title")
            .on_cancel(move || calls.set(calls.get() + 1));
        div().child(field).child(open_details(SECOND))
    })
    .expect("mount non-modal page");
    session.request_focus(Some(FIRST));
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(calls.get(), 1);
    assert_eq!(session.scene().overlays().len(), 1);
}

#[test]
fn a_modal_preserves_an_explicit_escape_binding() {
    let clicks = Rc::new(Cell::new(0));
    let mut session = mount(WINDOW, |_| {
        let clicks = Rc::clone(&clicks);
        let button = ui::button("Save").on_click(move || clicks.set(clicks.get() + 1));
        ui::dialog("Confirm", button).id(DIALOG)
    })
    .expect("mount dialog");
    let mut bindings = Keymap::new();
    bindings
        .bind(KeyCode::Escape, Modifiers::none(), StandardAction::Activate)
        .expect("bind Escape");
    *session.app_context_mut().keymap_mut() = bindings;

    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(clicks.get(), 1);
    assert_eq!(session.scene().overlays()[0].owner, DIALOG);
}

#[test]
fn escape_closes_a_select_inside_a_virtual_row_before_its_dialog() {
    let handle = VirtualListHandle::new();
    let mut session = mount(WINDOW, |_| {
        let rows = virtual_list(&handle, 1, 40.0, |_| {
            ui::select("Fruit", fruits(), "apple").id(SELECT)
        })
        .w(200.0)
        .h(40.0);
        div()
            .child(ui::dialog("Settings", rows).id(DIALOG))
            .on_action(StandardAction::Cancel, || panic!("the page cannot cancel"))
    })
    .expect("mount a select in a virtual row");
    assert_eq!(session.focused_element(), Some(SELECT));
    assert!(session.dispatch_key_event(&key(KeyCode::Enter)));
    assert_eq!(session.scene().overlays().len(), 2);
    assert_eq!(session.scene().overlays()[1].owner, SELECT);

    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(
        session.scene().overlays().len(),
        1,
        "remaining overlays: {:?}",
        session.scene().overlays()
    );
    assert_eq!(session.scene().overlays()[0].owner, DIALOG);
    assert_eq!(session.focused_element(), Some(SELECT));
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert!(session.scene().overlays().is_empty());
}

#[test]
fn escape_reaches_a_popover_above_a_dialog_that_just_opened() {
    let open = Cell::new(false);
    let dismissed = Rc::new(Cell::new(0));
    let mut session = mount(WINDOW, |_| {
        let dismissed = Rc::clone(&dismissed);
        div()
            .flex_col()
            .child(
                ui::dialog("Confirm", ui::button("Continue").id(FIRST))
                    .id(DIALOG)
                    .open(open.get()),
            )
            .child(
                ui::popover(
                    "Panel",
                    ui::button("Open").id(BEHIND),
                    ui::button("Details"),
                )
                .id(SECOND)
                .open(true)
                .on_dismiss(move || dismissed.set(dismissed.get() + 1)),
            )
    })
    .unwrap();
    session.app_context_mut().focus(BEHIND);
    session.frame().unwrap();
    open.set(true);
    session.app_context_mut().request_rebuild();
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(dismissed.get(), 1);
    let layers = session.scene().overlays();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].owner, DIALOG);
}

#[test]
fn tab_and_shift_tab_enter_a_new_dialog_in_the_requested_direction() {
    for (modifiers, expected) in [(Modifiers::none(), FIRST), (Modifiers::shift(), SECOND)] {
        let open = Cell::new(false);
        let mut session = mount(WINDOW, |_| {
            let buttons = div()
                .child(ui::button("Continue").id(FIRST))
                .child(ui::button("Cancel").id(SECOND));
            div()
                .child(ui::button("Open").id(BEHIND))
                .child(ui::dialog("Confirm", buttons).id(DIALOG).open(open.get()))
        })
        .unwrap();
        session.app_context_mut().focus(BEHIND);
        session.frame().unwrap();
        open.set(true);
        session.app_context_mut().request_rebuild();
        assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Tab, modifiers)));
        assert_eq!(session.focused_element(), Some(expected));
        assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
        assert!(session.scene().overlays().is_empty());
        assert_eq!(session.focused_element(), Some(BEHIND));
    }
}

#[test]
fn escape_closes_a_select_in_a_list_without_dismissing_its_dialog() {
    let mut session = mount(WINDOW, |_| {
        let rows = rui::elements::list().item(ui::select("Fruit", fruits(), "apple").id(SELECT));
        ui::dialog("Settings", rows).id(DIALOG)
    })
    .expect("mount a select in a list");
    session.request_focus(Some(SELECT));
    assert!(session.dispatch_key_event(&key(KeyCode::Enter)));
    assert_eq!(session.scene().overlays().len(), 2);
    assert_eq!(session.scene().overlays()[1].owner, SELECT);
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(session.scene().overlays().len(), 1);
    assert_eq!(session.scene().overlays()[0].owner, DIALOG);
}

#[test]
fn a_dialog_in_a_list_intercepts_enter_before_the_previous_focus() {
    let open = Cell::new(false);
    let mut session = mount(WINDOW, |_| {
        let dialog = ui::dialog("Confirm", ui::button("Continue").id(FIRST))
            .id(DIALOG)
            .open(open.get());
        div()
            .child(
                ui::button("Remove")
                    .id(BEHIND)
                    .on_click(|| panic!("Enter reached the page behind the list")),
            )
            .child(rui::elements::list().item(dialog))
    })
    .expect("mount a dialog in a list");
    session.request_focus(Some(BEHIND));
    open.set(true);
    session.app_context_mut().request_rebuild();
    assert!(session.dispatch_key_event(&key(KeyCode::Enter)));
    assert_eq!(session.focused_element(), Some(FIRST));
}

#[test]
fn a_new_dialog_blocks_shortcuts_on_its_previously_focused_splitter() {
    for code in [KeyCode::Home, KeyCode::ArrowRight] {
        let open = Cell::new(false);
        let moved = Rc::new(Cell::new(None));
        let mut session = mount(WINDOW, |_| {
            let changed = moved.clone();
            ui::splitter(
                "Panes",
                ui::dialog("Confirm", ui::button("OK").id(FIRST)).open(open.get()),
                div(),
            )
            .id(BEHIND)
            .position(100.0)
            .w(320.0)
            .h(200.0)
            .on_change(move |x| changed.set(Some(x)))
        })
        .unwrap();
        session.request_focus(Some(BEHIND));
        assert_eq!(session.focused_element(), Some(BEHIND));
        open.set(true);
        session.app_context_mut().request_rebuild();
        session.dispatch_key_event(&key(code));
        assert_eq!(moved.get(), None);
        assert_eq!(session.focused_element(), Some(FIRST));
    }
}

#[test]
fn escape_finds_the_popover_in_a_different_variable_row() {
    use rui::elements::{VariableListHandle, variable_list};

    let handle = VariableListHandle::new();
    let ids = [ElementId(74_001), ElementId(74_002)];
    let mut session = mount(WINDOW, |_| {
        let rows = variable_list(&handle, ids, move |id| {
            let row = div().h(40.0);
            if id == ids[0] {
                row.child(ui::button("Focus").id(FIRST))
            } else {
                row.child(open_details(SECOND))
            }
        })
        .w(240.0)
        .h(100.0);
        ui::dialog("Settings", rows).id(DIALOG)
    })
    .unwrap();
    session.request_focus(Some(FIRST));
    assert_eq!(session.focused_element(), Some(FIRST));
    assert_eq!(session.scene().overlays().len(), 2);
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert_eq!(session.scene().overlays().len(), 1);
    assert_eq!(session.scene().overlays()[0].owner, DIALOG);
}
