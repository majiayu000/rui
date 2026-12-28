use super::*;
use crate::core::frame_pipeline::FramePipeline;
use crate::core::{ElementId, Point, WindowId, WindowOptions};
use crate::elements::{div, input};
use crate::testing::{HeadlessApp, headless_app};
use std::cell::Cell;

#[test]
fn moving_a_variable_list_uses_the_new_outer_index() {
    for composing in [false, true] {
        use crate::core::event::{KeyCode, Modifiers};
        use crate::elements::{VariableListHandle, variable_list};
        let typed = KeyEvent::new(KeyCode::B, Modifiers::none()).with_char('b');
        let owner = ElementId::named("field");
        let mut app = headless_app();
        let outer = VirtualListHandle::new();
        let inner = VariableListHandle::new();
        let at = Rc::new(Cell::new(0usize));
        let index = at.clone();
        let model = Rc::new(RefCell::new([String::new(), String::new()]));
        let rows = model.clone();
        let window = app
            .open_window(WindowOptions::new().size(240.0, 160.0), move |_| {
                let inner = inner.clone();
                let index = index.get();
                let rows = rows.clone();
                virtual_list(&outer, 2, 80.0, move |i| -> AnyElement {
                    if i != index {
                        return div().id("space").w_full().into();
                    }
                    let rows = rows.clone();
                    variable_list(&inner, [ElementId::named("item")], move |_| {
                        let changed = rows.clone();
                        input()
                            .id("field")
                            .accessibility_label("Name")
                            .on_change(move |text| {
                                changed.borrow_mut()[i] = text.to_owned();
                            })
                    })
                    .id("inner")
                    .w(240.0)
                    .h(80.0)
                    .into()
                })
                .w(240.0)
                .h(160.0)
            })
            .unwrap();
        if composing {
            assert_eq!(begin_edit(&mut app, window), owner);
        } else {
            app.click(window, Point::new(80.0, 20.0)).unwrap();
            assert!(app.dispatch_key_event(window, &typed).unwrap());
        }
        let first = if composing { "pin" } else { "b" };
        assert_eq!(&model.borrow()[0], first);
        model.borrow_mut().swap(0, 1);
        at.set(1);
        app.app_context_mut().request_rebuild();
        app.frame().unwrap();
        assert_eq!(app.focused_element(window).unwrap(), Some(owner));
        if composing {
            assert!(commit_edit(&mut app, window));
        } else {
            assert!(app.dispatch_key_event(window, &typed).unwrap());
        }
        let expected = if composing { "拼" } else { "bb" };
        assert_eq!(*model.borrow(), [String::new(), expected.to_owned()]);
    }
}

#[test]
fn scrolling_to_a_row_taller_than_the_viewport_keeps_its_top_in_view() {
    for (height, index, expected) in [
        (300.0, 2, 600.0),
        (300.0, usize::MAX, 2700.0),
        (100.0, 2, 200.0),
        (40.0, 3, 60.0),
        (40.0, usize::MAX, 300.0),
    ] {
        let handle = VirtualListHandle::new();
        let mut list = virtual_list(&handle, 10, height, |_| div())
            .w(100.0)
            .h(100.0);
        let mut tree = taffy::TaffyTree::new();
        for _ in 0..3 {
            handle.scroll_to_item(index);
            FramePipeline::layout_root(&mut list, &mut tree, crate::Size::new(100.0, 100.0))
                .expect("layout");
            assert_eq!(handle.offset(), expected);
        }
    }
}

#[test]
fn composing_rows_replace_preedit_on_rebuild_and_cancel_it_on_eviction() {
    // A rebuild can remove the callback that received "pin". In that case
    // discard the editor without rewriting the last value sent to the app.
    for (scroll, rebuild, expected) in [(false, true, "拼"), (true, false, ""), (true, true, "pin")]
    {
        let mut app = headless_app();
        let handle = VirtualListHandle::new();
        let values = Rc::new(RefCell::new(vec![String::new(); 16]));
        let rows = values.clone();
        let list = handle.clone();
        let window = app
            .open_window(WindowOptions::new().size(240.0, 120.0), move |_| {
                let rows = rows.clone();
                virtual_list(&list, 16, 40.0, move |i| {
                    let changed = rows.clone();
                    input()
                        .accessibility_label("Draft")
                        .value(rows.borrow()[i].clone())
                        .on_change(move |value| changed.borrow_mut()[i] = value.to_owned())
                })
                .w(240.0)
                .h(120.0)
            })
            .unwrap();
        let owner = begin_edit(&mut app, window);
        assert_eq!(&values.borrow()[0], "pin");

        if scroll {
            handle.scroll_to(240.0);
        }
        if rebuild {
            app.app_context_mut().request_rebuild();
        } else {
            app.app_context_mut().request_redraw();
        }
        app.frame().unwrap();
        assert_eq!(app.focused_element(window).unwrap().is_none(), scroll);
        assert_eq!(commit_edit(&mut app, window), !scroll);
        assert_eq!(&values.borrow()[0], expected);
        assert!(values.borrow()[1..].iter().all(String::is_empty));
        if scroll {
            handle.scroll_to(0.0);
            app.app_context_mut().request_redraw();
            app.frame().unwrap();
            let tree = app.accessibility_tree(window).unwrap();
            let editor = tree.find(owner).unwrap();
            assert!(!editor.a11y_focused());
            assert!(editor.a11y_text_composition().is_none());
            assert_eq!(editor.a11y_value(), Some(expected));
        }
    }
}

fn begin_edit(app: &mut HeadlessApp, window: WindowId) -> ElementId {
    app.click(window, Point::new(80.0, 20.0)).unwrap();
    assert!(
        app.dispatch_text_input_event(window, &TextInputEvent::BeginComposition("pin".into()))
            .unwrap()
    );
    app.focused_element(window).unwrap().unwrap()
}

fn commit_edit(app: &mut HeadlessApp, window: WindowId) -> bool {
    app.dispatch_text_input_event(window, &TextInputEvent::CommitComposition("拼".into()))
        .unwrap()
}

#[test]
fn reordering_or_removing_a_keyed_editor_cannot_transfer_preedit_to_its_neighbor() {
    for (direct, keyed_container) in [(true, false), (false, true), (false, false)] {
        for next in [[1, 0], [1, 2]] {
            let mut app = headless_app();
            let list = VirtualListHandle::new();
            let values = Rc::new(RefCell::new([String::new(), String::new(), String::new()]));
            let rows = values.clone();
            let order = Rc::new(Cell::new([0, 1]));
            let keys = order.clone();
            let window = app
                .open_window(WindowOptions::new().size(240.0, 80.0), move |_| {
                    let rows = rows.clone();
                    let keys = keys.get();
                    virtual_list(&list, 2, 40.0, move |i| -> AnyElement {
                        let key = keys[i];
                        let id = ElementId(400 + key as u64);
                        let changed = rows.clone();
                        let field = input()
                            .accessibility_label(["A", "B", "C"][key])
                            .on_change(move |s| changed.borrow_mut()[key] = s.to_owned());
                        if keyed_container {
                            return div().id(id).w_full().child(field).into();
                        }
                        let field = field.id(id).value(rows.borrow()[key].clone());
                        if direct {
                            field.into()
                        } else {
                            div().w_full().child(field).into()
                        }
                    })
                    .w(240.0)
                    .h(80.0)
                })
                .unwrap();
            app.click(window, Point::new(80.0, 60.0)).unwrap();
            let b = app.focused_element(window).unwrap().unwrap();
            let a = begin_edit(&mut app, window);
            order.set(next);
            app.app_context_mut().request_rebuild();
            app.frame().unwrap();

            let retained = next.contains(&0);
            let tree = app.accessibility_tree(window).unwrap();
            let neighbor = tree.find(b).unwrap();
            assert!(neighbor.a11y_text_composition().is_none());
            assert_eq!(neighbor.a11y_value(), Some(""));
            assert_eq!(app.focused_element(window).unwrap(), retained.then_some(a));
            if retained {
                let editor = tree.find(a).unwrap();
                assert!(editor.a11y_focused());
                assert!(editor.a11y_text_composition().is_some());
                assert_eq!(editor.a11y_value(), Some("pin"));
            }
            assert_eq!(commit_edit(&mut app, window), retained);
            assert_eq!(values.borrow()[0], if retained { "拼" } else { "pin" });
            assert!(values.borrow()[1..].iter().all(String::is_empty));
        }
    }
}

#[test]
fn measured_viewport_keeps_a_visible_edit_and_rejects_a_recycled_offscreen_id() {
    check_measured_editor(false);
}

#[test]
fn a_keyed_row_matches_its_implicit_editor_across_viewport_changes() {
    check_measured_editor(true);
}

fn check_measured_editor(keyed_row: bool) {
    for (initial, grow, reorder, replacement) in [
        (80.0, false, false, None),
        (80.0, true, false, None),
        (80.0, false, true, None),
        (240.0, false, true, None),
        (80.0, false, true, Some("server")),
        (240.0, false, true, Some("server")),
    ] {
        let mut app = headless_app();
        let handle = VirtualListHandle::new();
        let list = handle.clone();
        let height = Rc::new(Cell::new(initial));
        let viewport = height.clone();
        let order = Rc::new(Cell::new([0, 1, 2, 3, 4, 5]));
        let keys = order.clone();
        let values = Rc::new(RefCell::new(vec![String::new(); 6]));
        let rows = values.clone();
        let window = app
            .open_window(WindowOptions::new().size(240.0, 240.0), move |_| {
                let rows = rows.clone();
                let keys = keys.get();
                virtual_list(&list, 6, 40.0, move |index| -> AnyElement {
                    let changed = rows.clone();
                    let i = keys[index];
                    let key = if !grow && !reorder && i == 5 { 0 } else { i };
                    let id = ElementId(400 + key as u64);
                    let field = input()
                        .accessibility_label("Draft")
                        .value(rows.borrow()[i].clone())
                        .on_change(move |s| changed.borrow_mut()[i] = s.to_owned());
                    if keyed_row {
                        div().id(id).w_full().child(field).into()
                    } else {
                        field.id(id).into()
                    }
                })
                .w(240.0)
                .h(viewport.get())
            })
            .unwrap();

        let owner = begin_edit(&mut app, window);
        if let Some(value) = replacement {
            values.borrow_mut()[0] = value.to_owned();
        }
        if reorder {
            order.set([5, 1, 2, 3, 4, 0]);
        }
        height.set(if grow { 240.0 } else { 80.0 });
        handle.scroll_to_item(5);
        app.app_context_mut().request_rebuild();
        app.frame().unwrap();
        assert_eq!(handle.offset(), if grow { 0.0 } else { 160.0 });
        let retained = (grow || reorder) && replacement.is_none();
        let focused = app.focused_element(window).unwrap();
        if !retained {
            use crate::core::event::{KeyCode, KeyEvent, Modifiers};
            let key = KeyEvent::new(KeyCode::B, Modifiers::none()).with_char('b');
            assert!(!app.dispatch_key_event(window, &key).unwrap());
        }
        assert_eq!(focused, retained.then_some(owner));
        assert_eq!(commit_edit(&mut app, window), retained);
        // A rejected handoff must not call the obsolete editor to rewrite the model.
        let expected = if retained {
            "拼"
        } else {
            replacement.unwrap_or("pin")
        };
        assert_eq!(values.borrow()[0], expected);
        assert!(values.borrow()[1..].iter().all(String::is_empty));
    }
}

#[test]
fn shrinking_the_viewport_evicts_editors_before_dispatch() {
    for index in [3, 4, 5] {
        let mut app = headless_app();
        let list = VirtualListHandle::new();
        let height = Rc::new(Cell::new(240.0));
        let viewport = height.clone();
        let values = Rc::new(RefCell::new(vec![String::new(); 6]));
        let rows = values.clone();
        let window = app
            .open_window(WindowOptions::new().size(240.0, 240.0), move |_| {
                let rows = rows.clone();
                virtual_list(&list, 6, 40.0, move |i| {
                    let changed = rows.clone();
                    input()
                        .id(ElementId(400 + i as u64))
                        .value(rows.borrow()[i].clone())
                        .on_change(move |s| changed.borrow_mut()[i] = s.to_owned())
                })
                .w(240.0)
                .h(viewport.get())
            })
            .unwrap();
        app.click(window, Point::new(80.0, 20.0 + index as f32 * 40.0))
            .unwrap();
        assert!(
            app.dispatch_text_input_event(window, &TextInputEvent::BeginComposition("pin".into()))
                .unwrap()
        );
        assert_eq!(values.borrow()[index], "pin");

        height.set(80.0);
        app.app_context_mut().request_rebuild();
        // Dispatch immediately. Two visible rows plus two overscan rows remain.
        let retained = index < 4;
        assert_eq!(commit_edit(&mut app, window), retained);
        assert_eq!(values.borrow()[index], if retained { "拼" } else { "" });
    }
}

#[test]
fn jumps_paint_all_visible_rows_in_the_dispatch_frame() {
    let handle = VirtualListHandle::new();
    let mut app = crate::testing::mount(crate::Size::new(160.0, 160.0), |_| {
        let target = handle.clone();
        virtual_list(&handle, 100_000, 40.0, move |i| {
            let target = target.clone();
            div()
                .w(160.0)
                .bg(Color::hex(i as u32))
                .on_click(move || target.scroll_to(2_000_000.0))
        })
        .w(160.0)
        .h(160.0)
    })
    .unwrap();
    let check = |scene: &[Primitive], first: u32, count: u32| {
        let rows = scene
            .iter()
            .filter_map(|p| match p {
                Primitive::Quad {
                    bounds, background, ..
                } if bounds.width() == 160.0 => Some(*background),
                _ => None,
            })
            .collect::<Vec<_>>();
        let expected = (first..first + count)
            .map(|i| Color::hex(i).to_rgba())
            .collect::<Vec<_>>();
        assert_eq!(rows, expected);
    };

    // One pixel past the two overscan rows, then both ends without an idle frame.
    for (delta_y, first, count) in [(81.0, 2, 5), (4_000_000.0, 99_996, 4), (-4_000_000.0, 0, 4)] {
        assert!(app.dispatch_scroll_event(&ScrollEvent {
            position: Point::new(20.0, 20.0),
            delta_x: 0.0,
            delta_y,
            modifiers: Default::default(),
        }));
        check(app.primitives(), first, count);
    }
    let track = Point::new(156.0, 100.0);
    app.pointer_down(track);
    check(app.primitives(), 4, 4);
    app.pointer_up(Point::new(180.0, 100.0));

    // A callback requests a new position after layout. Keep the old rows
    // until the requested ones have been laid out.
    let cell = Point::new(20.0, 20.0);
    app.pointer_down(cell);
    app.pointer_up(cell);
    check(app.primitives(), 4, 4);
    app.frame().unwrap();
    check(app.primitives(), 50_000, 4);
}

#[test]
fn releasing_a_track_press_cannot_click_the_row_it_scrolled_to() {
    for x in [156.0, 45.0, 180.0] {
        let handle = VirtualListHandle::new();
        let clicked = Rc::new(Cell::new(None));
        let mut app = crate::testing::mount(crate::Size::new(160.0, 160.0), |_| {
            let clicked = clicked.clone();
            virtual_list(&handle, 20, 40.0, move |i| {
                let clicked = clicked.clone();
                div().w(160.0).on_click(move || clicked.set(Some(i)))
            })
            .w(160.0)
            .h(160.0)
        })
        .unwrap();
        app.pointer_down(Point::new(156.0, 100.0));
        assert_eq!(handle.offset(), 160.0);
        assert!(!handle.is_dragging());
        app.pointer_up(Point::new(x, 100.0));
        assert_eq!(clicked.get(), None);
        let row = Point::new(45.0, 100.0);
        app.pointer_down(row);
        app.pointer_up(row);
        assert_eq!(clicked.get(), Some(6));
    }
}

fn rebuild_without_the_edited_row(clear: bool, replace_list: bool) {
    let mut app = headless_app();
    let handle = VirtualListHandle::new();
    let list = handle.clone();
    let count = if clear { 1 } else { 16 };
    let values = Rc::new(RefCell::new(vec![String::new(); count]));
    let rows = values.clone();
    let changes = Rc::new(Cell::new(0));
    let events = changes.clone();
    let window = app
        .open_window(WindowOptions::new().size(240.0, 120.0), move |_| {
            let rows = rows.clone();
            let count = rows.borrow().len();
            let events = events.clone();
            let list = if replace_list {
                VirtualListHandle::new()
            } else {
                list.clone()
            };
            virtual_list(&list, count, 40.0, move |i| {
                let changed = rows.clone();
                let events = events.clone();
                input()
                    .id(ElementId(400 + i as u64))
                    .value(rows.borrow()[i].clone())
                    .on_change(move |s| {
                        events.set(events.get() + 1);
                        changed.borrow_mut()[i] = s.to_owned();
                    })
            })
            .w(240.0)
            .h(120.0)
        })
        .unwrap();
    begin_edit(&mut app, window);
    assert_eq!(values.borrow()[0], "pin");
    if clear {
        values.borrow_mut().clear();
    } else {
        values.borrow_mut()[0] = "server".into();
        handle.scroll_to(240.0);
    }
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    assert_eq!(app.focused_element(window).unwrap(), None);
    assert!(!commit_edit(&mut app, window));
    if clear {
        assert!(values.borrow().is_empty());
    } else {
        assert_eq!(handle.offset(), 240.0);
        assert_eq!(values.borrow()[0], "server");
        assert!(values.borrow()[1..].iter().all(String::is_empty));
    }
    assert_eq!(changes.get(), 1);
}

#[test]
fn rebuilt_list_never_overwrites_an_offscreen_controlled_update() {
    rebuild_without_the_edited_row(false, false);
}

#[test]
fn rebuilt_list_never_calls_an_editor_after_its_row_is_deleted() {
    rebuild_without_the_edited_row(true, false);
    rebuild_without_the_edited_row(true, true);
}

#[test]
fn closing_a_dialog_only_keeps_the_current_virtual_editor_addressable() {
    check_hidden_editor(false);
}

#[test]
fn closing_a_popover_only_keeps_the_current_virtual_editor_addressable() {
    check_hidden_editor(true);
}

fn check_hidden_editor(in_popover: bool) {
    use crate::advanced_ui::{dialog, popover};
    use crate::core::event::{KeyCode, Modifiers};
    use crate::core::presenter::Presenter;
    use crate::core::{AppContext, Size};
    use crate::elements::element::element_by_id_mut;

    let field = ElementId(501);
    let handle = VirtualListHandle::new();
    let values = Rc::new(RefCell::new(vec![String::new()]));
    let view = |open| {
        let rows = values.clone();
        let count = rows.borrow().len();
        let list = virtual_list(&handle, count, 40.0, move |i| {
            let changed = rows.clone();
            input()
                .id(field)
                .value(rows.borrow()[i].clone())
                .on_change(move |s| changed.borrow_mut()[i] = s.to_owned())
        })
        .w(240.0)
        .h(120.0);
        if in_popover {
            div().child(popover("Edit", div().w(40.0).h(40.0), list).open(open))
        } else {
            div().child(dialog("Edit", list).open(open))
        }
    };
    let size = Size::new(480.0, 400.0);
    for rebuild in [false, true] {
        let mut p = Presenter::with_root(size, view(true));
        p.layout(size).unwrap();
        p.paint();
        p.set_focused_element(Some(field));
        assert!(
            p.with_event_context(|root, cx| {
                root.handle_text_input_command(
                    cx,
                    &TextInputCommand::BeginComposition("pin".into()),
                )
            })
            .0
        );
        assert_eq!(values.borrow()[0], "pin");
        let mut app = AppContext::new();
        if rebuild {
            values.borrow_mut().clear();
            app.request_rebuild();
            p.rebuild_if_needed(&mut app, &mut |_| view(false));
        } else {
            let escape = KeyEvent::new(KeyCode::Escape, Modifiers::none());
            assert!(p.dispatch_key_event(&mut app, &escape).0);
        }
        p.layout(size).unwrap();
        assert_eq!(p.focused_element(), None);
        assert!(p.root().text_input_snapshot(field).is_none());
        // On blur the platform looks for the old owner even inside a closed overlay.
        if rebuild {
            assert!(element_by_id_mut(p.root_mut(), field).is_none());
            assert!(values.borrow().is_empty());
        } else {
            p.with_event_context(|root, cx| {
                let editor = element_by_id_mut(root, field).unwrap();
                let focused = cx.focused.replace(field);
                assert!(editor.handle_text_input_command(cx, &TextInputCommand::CancelComposition));
                *cx.focused = focused;
            });
            assert_eq!(values.borrow()[0], "");
        }
    }
}

#[test]
fn a_nested_list_keeps_its_editor_across_rebuilds() {
    check_nested_editor(|list| list.into());
}

#[test]
fn a_nested_list_in_a_keyed_row_keeps_its_editor_across_rebuilds() {
    check_nested_editor(|list| div().id("row").w_full().child(list).into());
}

#[test]
fn a_nested_list_in_an_unkeyed_row_keeps_its_editor_across_rebuilds() {
    check_nested_editor(|list| div().w_full().child(list).into());
}

fn check_nested_editor(wrap: fn(VirtualList) -> AnyElement) {
    use crate::core::event::{KeyCode, Modifiers};
    let typed = KeyEvent::new(KeyCode::B, Modifiers::none()).with_char('b');
    let enter = KeyEvent::new(KeyCode::Enter, Modifiers::none());
    let same = (Some("field"), "inner", false);
    for composing in [false, true] {
        for next in [
            (None, "inner", false),
            (Some("replacement"), "inner", false),
            same,
            (Some("field"), "inner", true),
            (Some("field"), "other", false),
        ] {
            let mut app = headless_app();
            let outer = VirtualListHandle::new();
            let inner = VirtualListHandle::new();
            let state = Rc::new(Cell::new(same));
            let editor = state.clone();
            let value = Rc::new(RefCell::new(String::new()));
            let changes = value.clone();
            let submits = Rc::new(Cell::new(0));
            let submitted = submits.clone();
            let window = app
                .open_window(WindowOptions::new().size(240.0, 80.0), move |_| {
                    let (field, key, replace_handle) = editor.get();
                    let inner = if replace_handle {
                        VirtualListHandle::new()
                    } else {
                        inner.clone()
                    };
                    let changes = changes.clone();
                    let submitted = submitted.clone();
                    virtual_list(&outer, 1, 80.0, move |_| -> AnyElement {
                        let changes = changes.clone();
                        let submitted = submitted.clone();
                        let list =
                            virtual_list(&inner, usize::from(field.is_some()), 40.0, move |_| {
                                let changes = changes.clone();
                                let submitted = submitted.clone();
                                input()
                                    .id(field.unwrap())
                                    .accessibility_label("Name")
                                    .on_change(move |s| *changes.borrow_mut() = s.to_owned())
                                    .on_submit(move |_| submitted.set(submitted.get() + 1))
                            })
                            .id(key)
                            .w(240.0)
                            .h(80.0);
                        wrap(list)
                    })
                    .w(240.0)
                    .h(80.0)
                })
                .unwrap();
            let owner = ElementId::from("field");
            if composing {
                assert_eq!(begin_edit(&mut app, window), owner);
            } else {
                app.click(window, Point::new(80.0, 20.0)).unwrap();
                assert_eq!(app.focused_element(window).unwrap(), Some(owner));
                assert!(app.dispatch_key_event(window, &typed).unwrap());
            }
            let first = if composing { "pin" } else { "b" };
            assert_eq!(&*value.borrow(), first);
            state.set(next);
            app.app_context_mut().request_rebuild();
            app.frame().unwrap();
            let retained = next == same;
            assert_eq!(
                app.focused_element(window).unwrap(),
                retained.then_some(owner),
                "next={next:?}"
            );
            if retained {
                let tree = app.accessibility_tree(window).unwrap();
                let editor = tree.find(owner).unwrap();
                assert!(editor.a11y_focused());
                assert_eq!(editor.a11y_value(), Some(first));
                assert_eq!(editor.a11y_text_composition().is_some(), composing);
            }
            let handled = if composing {
                commit_edit(&mut app, window)
            } else {
                app.dispatch_key_event(window, &typed).unwrap()
            };
            assert_eq!(handled, retained);
            assert_eq!(app.dispatch_key_event(window, &enter).unwrap(), retained);
            assert_eq!(submits.get(), usize::from(retained));
            let final_text = if composing { "拼" } else { "bb" };
            assert_eq!(&*value.borrow(), if retained { final_text } else { first });
        }
    }
}

#[test]
fn a_variable_list_inside_a_fixed_row_keeps_its_editor_across_rebuilds() {
    use crate::core::event::{KeyCode, Modifiers};
    use crate::elements::{VariableListHandle, variable_list};
    let mut app = headless_app();
    let outer = VirtualListHandle::new();
    let inner = VariableListHandle::new();
    let window = app
        .open_window(WindowOptions::new().size(240.0, 80.0), move |_| {
            let inner = inner.clone();
            virtual_list(&outer, 1, 80.0, move |_| {
                variable_list(&inner, [ElementId::named("item")], |_| {
                    input().id("field").accessibility_label("Name")
                })
                .id("inner")
                .w(240.0)
                .h(80.0)
            })
            .w(240.0)
            .h(80.0)
        })
        .unwrap();
    let typed = KeyEvent::new(KeyCode::B, Modifiers::none()).with_char('b');
    let owner = ElementId::named("field");
    app.click(window, Point::new(80.0, 20.0)).unwrap();
    assert!(app.dispatch_key_event(window, &typed).unwrap());
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    assert_eq!(app.focused_element(window).unwrap(), Some(owner));
    let preedit = TextInputEvent::BeginComposition("pin".into());
    assert!(app.dispatch_text_input_event(window, &preedit).unwrap());
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    assert!(commit_edit(&mut app, window));
    let tree = app.accessibility_tree(window).unwrap();
    let field = tree.find(owner).unwrap();
    assert!(field.a11y_focused());
    assert_eq!(field.a11y_value(), Some("b拼"));
    assert!(field.a11y_text_composition().is_none());
}

#[test]
fn moving_a_nested_editor_checks_the_new_value_and_stable_handle() {
    for keyed in [false, true] {
        for reset in [false, true] {
            check_moving_nested_editor(keyed, reset, |list| list.into());
            check_moving_nested_editor(keyed, reset, |list| div().w_full().child(list).into());
        }
    }
}

fn check_moving_nested_editor(keyed: bool, reset: bool, wrap: fn(VirtualList) -> AnyElement) {
    let mut app = headless_app();
    let outer = VirtualListHandle::new();
    let inner = [VirtualListHandle::new(), VirtualListHandle::new()];
    let order = Rc::new(Cell::new([0usize, 1]));
    let keys = order.clone();
    let model = Rc::new(RefCell::new([String::new(), String::new()]));
    let rows = model.clone();
    let window = app
        .open_window(WindowOptions::new().size(240.0, 160.0), move |_| {
            let inner = inner.clone();
            let order = keys.get();
            let rows = rows.clone();
            virtual_list(&outer, 2, 80.0, move |i| {
                let item = order[i];
                let rows = rows.clone();
                let list = virtual_list(&inner[item], 1, 40.0, move |_| {
                    let changed = rows.clone();
                    input()
                        .id(["field-A", "field-B"][item])
                        .accessibility_label("Name")
                        .value(rows.borrow()[item].clone())
                        .on_change(move |text| changed.borrow_mut()[item] = text.to_owned())
                })
                .w(240.0)
                .h(80.0);
                wrap(if keyed {
                    list.id(["inner-A", "inner-B"][item])
                } else {
                    list
                })
            })
            .w(240.0)
            .h(160.0)
        })
        .unwrap();
    let owner = begin_edit(&mut app, window);
    assert_eq!(owner, ElementId::named("field-A"));
    assert_eq!(model.borrow()[0], "pin");
    if reset {
        model.borrow_mut()[0] = "server".into();
    }
    order.set([1, 0]);
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    let focused = app.focused_element(window).unwrap();
    let committed = commit_edit(&mut app, window);
    assert_eq!(focused, (!reset).then_some(owner));
    assert_eq!(committed, !reset);
    assert_eq!(model.borrow()[0], if reset { "server" } else { "拼" });
    assert_eq!(model.borrow()[1], "");
}
