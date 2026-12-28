use rui::{
    core::{
        ElementId, Point, WindowOptions,
        accessibility::AccessibilityTextRange,
        event::{KeyCode, KeyEvent, Modifiers},
        text_editing::TextInputEvent,
    },
    elements::{
        TextArea, VariableListHandle, VirtualListHandle, div, element::AnyElement, variable_list,
        virtual_list,
    },
    renderer::Primitive,
    testing::{HeadlessApp, headless_app},
};
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy)]
enum Editor {
    Direct,
    Variable,
    Fixed,
}

fn move_composing_row(editor: Editor, target: usize) {
    let a = ElementId(1);
    let owner = ElementId(101);
    let echo = !matches!(editor, Editor::Direct);
    let mut rows: Vec<_> = (0..=target)
        .map(|i| (ElementId(i as u64 + 1), "B".to_owned()))
        .collect();
    rows[0].1 = "original".into();
    let rows = Rc::new(RefCell::new(rows));
    let changes = Rc::new(RefCell::new(Vec::new()));
    let outer = VariableListHandle::new();
    let inner = VariableListHandle::new();
    let fixed = VirtualListHandle::new();
    let (list, data, log) = (outer.clone(), rows.clone(), changes.clone());
    let mut app = headless_app();
    let window = app
        .open_window(WindowOptions::new().size(240., 120.), move |_| {
            let ids = data.borrow().iter().map(|row| row.0).collect::<Vec<_>>();
            let (data, log) = (data.clone(), log.clone());
            let (inner, fixed) = (inner.clone(), fixed.clone());
            variable_list(&list, ids, move |id| -> AnyElement {
                if id != a {
                    return div().h(40.).into();
                }
                let i = data.borrow().iter().position(|r| r.0 == a).unwrap();
                let (data, log) = (data.clone(), log.clone());
                let field = move || {
                    let (data, log) = (data.clone(), log.clone());
                    let value = data.borrow()[i].1.clone();
                    TextArea::new()
                        .id(owner)
                        .accessibility_label("A")
                        .h(40.)
                        .value(value)
                        .on_change(move |s| {
                            log.borrow_mut().push(s.to_owned());
                            // The direct editor reports changes without echoing its marked text.
                            if echo {
                                data.borrow_mut()[i].1 = s.to_owned();
                            }
                        })
                };
                match editor {
                    Editor::Direct => field().into(),
                    Editor::Variable => variable_list(&inner, [ElementId(201)], move |_| field())
                        .id(ElementId(202))
                        .w(240.)
                        .h(40.)
                        .into(),
                    Editor::Fixed => virtual_list(&fixed, 1, 40., move |_| field())
                        .id(ElementId(202))
                        .w(240.)
                        .h(40.)
                        .into(),
                }
            })
            .w(240.)
            .h(120.)
        })
        .unwrap();
    let state = |app: &HeadlessApp| {
        let tree = app.accessibility_tree(window).unwrap();
        let field = tree.find(owner)?;
        Some((
            field.a11y_value()?.to_owned(),
            field.a11y_text_composition(),
        ))
    };
    app.click(window, Point::new(30., 20.)).unwrap();
    assert!(
        app.dispatch_key_event(window, &KeyEvent::new(KeyCode::A, Modifiers::meta()))
            .unwrap()
    );
    assert!(
        app.dispatch_text_input_event(window, &TextInputEvent::BeginComposition("pin".into()))
            .unwrap()
    );
    let marked = Some(("pin".into(), Some(AccessibilityTextRange::new(0, 3))));
    assert_eq!(state(&app), marked);

    rows.borrow_mut().swap(0, target);
    outer.scroll_to_item(rows.borrow()[0].0);
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    let moved = state(&app);
    let accepted = app
        .dispatch_text_input_event(window, &TextInputEvent::CommitComposition("拼".into()))
        .unwrap();
    // Bring a parked editor back into the viewport to verify its actual paint.
    outer.scroll_to_item(a);
    app.app_context_mut().request_redraw();
    app.frame().unwrap();
    let scene = app.scene(window).unwrap();
    let painted = scene.primitives().iter().find_map(|p| match p {
        Primitive::Text {
            bounds, content, ..
        } if (0.0..40.0).contains(&bounds.y()) => Some(content.as_ref()),
        _ => None,
    });
    let data = rows.borrow();
    let writes = (data[target].1.as_str(), data[0].1.as_str());
    assert_eq!(
        (moved, accepted, painted),
        (marked, true, Some("拼")),
        "callbacks={:?}, A/B={writes:?}",
        changes.borrow()
    );
    assert_eq!(state(&app), Some(("拼".into(), None)));
    assert_eq!(*changes.borrow(), ["pin", "拼"]);
    assert_eq!(writes, (if echo { "拼" } else { "original" }, "B"));
}

#[test]
fn moving_an_editor_does_not_reset_its_unacknowledged_mark() {
    move_composing_row(Editor::Direct, 1);
}

#[test]
fn moving_an_outer_row_rebinds_an_unchanged_variable_row() {
    move_composing_row(Editor::Variable, 1);
}

#[test]
fn moving_a_fixed_list_offscreen_preserves_its_mark_and_rebinds_its_editor() {
    move_composing_row(Editor::Fixed, 15);
}

#[test]
fn a_variable_list_changing_sibling_position_uses_the_current_handler() {
    use rui::elements::input;
    use std::cell::Cell;
    let mut app = headless_app();
    let outer = VirtualListHandle::new();
    let inner = VariableListHandle::new();
    let position = Rc::new(Cell::new(0usize));
    let data = Rc::new(RefCell::new([String::new(), String::new()]));
    let (at, rows) = (position.clone(), data.clone());
    let window = app
        .open_window(WindowOptions::new().size(240., 160.), move |_| {
            let (pos, inner, rows) = (at.get(), inner.clone(), rows.clone());
            virtual_list(&outer, 1, 160., move |_| {
                let rows = rows.clone();
                let content = variable_list(&inner, [ElementId::named("item")], move |_| {
                    let dst = rows.clone();
                    input()
                        .id("field")
                        .value(rows.borrow()[pos].clone())
                        .on_change(move |v| dst.borrow_mut()[pos] = v.to_owned())
                })
                .id("inner")
                .w(240.)
                .h(80.);
                let sibling = div().id("space").h(80.);
                let row = div().id("row").flex_col();
                if pos == 0 {
                    row.child(content).child(sibling)
                } else {
                    row.child(sibling).child(content)
                }
            })
            .w(240.)
            .h(160.)
        })
        .unwrap();
    let typed = KeyEvent::new(KeyCode::B, Modifiers::none()).with_char('b');
    app.click(window, Point::new(80., 20.)).unwrap();
    assert!(app.dispatch_key_event(window, &typed).unwrap());
    position.set(1);
    data.borrow_mut().swap(0, 1);
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    assert!(app.dispatch_key_event(window, &typed).unwrap());
    assert_eq!(*data.borrow(), ["", "bb"]);
}

#[test]
fn unkeyed_sibling_lists_keep_distinct_editors_when_their_handles_move() {
    use rui::elements::input;
    use std::cell::Cell;
    let mut app = headless_app();
    let handles = [VirtualListHandle::new(), VirtualListHandle::new()];
    let swapped = Rc::new(Cell::new(false));
    let data = Rc::new(RefCell::new([String::new(), String::new()]));
    let (order, rows) = (swapped.clone(), data.clone());
    let window = app
        .open_window(WindowOptions::new().size(240., 160.), move |_| {
            let list = |i: usize| {
                let rows = rows.clone();
                virtual_list(&handles[i], 1, 80., move |_| {
                    let dst = rows.clone();
                    input()
                        .id(ElementId(101 + i as u64))
                        .value(rows.borrow()[i].clone())
                        .on_change(move |v| dst.borrow_mut()[i] = v.to_owned())
                })
                .w(240.)
                .h(80.)
            };
            let first = usize::from(order.get());
            div().flex_col().child(list(first)).child(list(1 - first))
        })
        .unwrap();
    let typed = KeyEvent::new(KeyCode::B, Modifiers::none()).with_char('b');
    app.click(window, Point::new(80., 20.)).unwrap();
    assert!(app.dispatch_key_event(window, &typed).unwrap());
    swapped.set(true);
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    assert_eq!(app.focused_element(window).unwrap(), Some(ElementId(101)));
    assert!(app.dispatch_key_event(window, &typed).unwrap());
    assert_eq!(*data.borrow(), ["bb", ""]);
}

#[test]
fn a_moved_sibling_list_does_not_claim_another_lists_positional_editor() {
    use rui::elements::input;
    use std::cell::Cell;
    let handles = [VirtualListHandle::new(), VirtualListHandle::new()];
    let swapped = Rc::new(Cell::new(false));
    let data = Rc::new(RefCell::new([String::new(), String::new()]));
    let (order, rows) = (swapped.clone(), data.clone());
    let mut app = headless_app();
    let window = app
        .open_window(WindowOptions::new().size(240., 160.), move |_| {
            let list = |i: usize| {
                let rows = rows.clone();
                virtual_list(&handles[i], 1, 80., move |_| {
                    let dst = rows.clone();
                    input()
                        .accessibility_label(["A", "B"][i])
                        .value(rows.borrow()[i].clone())
                        .on_change(move |v| dst.borrow_mut()[i] = v.to_owned())
                })
                .w(240.)
                .h(80.)
            };
            let first = usize::from(order.get());
            div().flex_col().child(list(first)).child(list(1 - first))
        })
        .unwrap();
    app.click(window, Point::new(80., 100.)).unwrap();
    assert!(
        app.dispatch_text_input_event(window, &TextInputEvent::BeginComposition("pin".into()))
            .unwrap()
    );
    swapped.set(true);
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    assert_eq!(app.focused_element(window).unwrap(), None);
    assert!(
        !app.dispatch_text_input_event(window, &TextInputEvent::CommitComposition("拼".into()))
            .unwrap()
    );
    app.click(window, Point::new(80., 20.)).unwrap();
    assert!(
        app.dispatch_text_input_event(window, &TextInputEvent::InsertText("x".into()))
            .unwrap()
    );
    assert!(data.borrow()[0].is_empty());
    assert!(data.borrow()[1].contains('x'));
}

#[test]
fn a_replacement_list_cannot_receive_the_old_editors_commit() {
    for variable in [false, true] {
        for keyed_field in [false, true] {
            check_replaced_editor(variable, keyed_field, false);
        }
    }
}

#[test]
fn a_sibling_moving_into_a_removed_lists_slot_cannot_claim_its_focus() {
    check_replaced_editor(false, false, true);
}

fn check_replaced_editor(variable: bool, keyed_field: bool, collapse: bool) {
    use rui::elements::input;
    use std::cell::Cell;
    let mut app = headless_app();
    let fixed = [VirtualListHandle::new(), VirtualListHandle::new()];
    let dynamic = [VariableListHandle::new(), VariableListHandle::new()];
    let removed = Rc::new(Cell::new(false));
    let values = Rc::new(RefCell::new([String::new(), "server".to_owned()]));
    let (show_next, rows) = (removed.clone(), values.clone());
    let window = app
        .open_window(WindowOptions::new().size(240., 160.), move |_| {
            let list = |i: usize| -> AnyElement {
                let rows = rows.clone();
                let editor = move || {
                    let dst = rows.clone();
                    let field = input()
                        .accessibility_label("Name")
                        .value(rows.borrow()[i].clone())
                        .on_change(move |s| dst.borrow_mut()[i] = s.to_owned());
                    if keyed_field {
                        field.id("field")
                    } else {
                        field
                    }
                };
                if variable {
                    variable_list(&dynamic[i], [ElementId::named("item")], move |_| editor())
                        .w(240.)
                        .h(80.)
                        .into()
                } else {
                    virtual_list(&fixed[i], 1, 80., move |_| editor())
                        .w(240.)
                        .h(80.)
                        .into()
                }
            };
            let root = div().flex_col();
            if show_next.get() {
                root.child(list(1))
            } else if collapse {
                root.child(list(0)).child(list(1))
            } else {
                root.child(list(0))
            }
        })
        .unwrap();
    app.click(window, Point::new(80., 20.)).unwrap();
    let preedit = TextInputEvent::BeginComposition("pin".into());
    assert!(app.dispatch_text_input_event(window, &preedit).unwrap());
    removed.set(true);
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    let focused = app.focused_element(window).unwrap();
    let commit = TextInputEvent::CommitComposition("拼".into());
    let accepted = app.dispatch_text_input_event(window, &commit).unwrap();
    assert_eq!(*values.borrow(), ["pin", "server"]);
    assert_eq!(focused, None);
    assert!(!accepted);

    if keyed_field {
        let target = ElementId::named("field");
        app.app_context_mut().focus(target);
        app.frame().unwrap();
        assert_eq!(app.focused_element(window).unwrap(), Some(target));
    } else {
        app.click(window, Point::new(80., 20.)).unwrap();
    }
    let insert = TextInputEvent::InsertText("x".into());
    assert!(app.dispatch_text_input_event(window, &insert).unwrap());
    assert_eq!(*values.borrow(), ["pin", "serverx"]);
}
