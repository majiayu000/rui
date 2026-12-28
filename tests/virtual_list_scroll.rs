use rui::Color;
use rui::core::{Point, Presenter, Size, event::ScrollEvent};
use rui::elements::{Element, VirtualListHandle, div, scroll_view, virtual_list};
use rui::renderer::Primitive;
use std::cell::Cell;
use std::rc::Rc;

fn check_shared_rows(primitives: &[Primitive], x: f32, first: u32, count: u32) {
    let painted = primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Quad {
                bounds, background, ..
            } if bounds.x() == x && bounds.width() == 160. && bounds.height() == 40. => {
                Some(*background)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let expected = (first..first + count)
        .map(|i| Color::hex(i).to_rgba())
        .collect::<Vec<_>>();
    assert_eq!(painted, expected);
}

fn shared_columns(
    handle: &VirtualListHandle,
    heights: [f32; 2],
    clicked: Rc<Cell<Option<usize>>>,
    fill: bool,
) -> rui::elements::Div {
    let list = |column: usize| {
        let clicked = clicked.clone();
        let rows = virtual_list(handle, 20, 40., move |i| {
            let clicked = clicked.clone();
            div()
                .w(160.)
                .bg(Color::hex(i as u32))
                .on_click(move || clicked.set(Some(i)))
        })
        .id(["left", "right"][column])
        .w(160.);
        let rows = if fill {
            rows.h_full()
        } else {
            rows.h(heights[column])
        };
        div().flex_col().w(160.).h(heights[column]).child(rows)
    };
    div().flex_row().child(list(0)).child(list(1))
}

fn column_scroll(x: f32, delta_y: f32) -> ScrollEvent {
    ScrollEvent {
        position: Point::new(x, 20.),
        delta_x: 0.,
        delta_y,
        modifiers: Default::default(),
    }
}

#[test]
fn siblings_share_wheel_paint_and_hits_before_another_layout() {
    use rui::core::event::MouseButton;
    use rui::elements::element::{PointerEvent, PointerEventKind};
    let handle = VirtualListHandle::new();
    let clicked = Rc::new(Cell::new(None));
    let size = Size::new(320., 120.);
    let mut p = Presenter::with_root(
        size,
        shared_columns(&handle, [120., 120.], clicked.clone(), true),
    );
    p.layout(size).unwrap();
    p.paint();
    assert!(
        p.with_event_context(|root, cx| root.handle_scroll_event(cx, &column_scroll(80., 40.)))
            .0
    );
    p.paint();
    for x in [0., 160.] {
        check_shared_rows(p.scene().primitives(), x, 1, 3);
    }
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        p.dispatch_pointer_event(&PointerEvent {
            kind,
            button: Some(MouseButton::Left),
            position: Point::new(240., 20.),
        });
    }
    assert_eq!(clicked.get(), Some(1));
    assert!(
        p.with_event_context(|root, cx| root.handle_scroll_event(cx, &column_scroll(240., -40.)))
            .0
    );
    assert_eq!(handle.offset(), 0.);
    p.paint();
    for x in [0., 160.] {
        check_shared_rows(p.scene().primitives(), x, 0, 3);
    }
}

#[test]
fn shared_columns_cover_both_heights_at_the_end() {
    for heights in [[240., 80.], [80., 240.]] {
        let handle = VirtualListHandle::new();
        handle.scroll_to_item(19);
        let mut app = rui::testing::mount(Size::new(320., 400.), |_| {
            shared_columns(&handle, heights, Default::default(), true)
        })
        .unwrap();
        let check_end = |primitives: &[Primitive]| {
            assert_eq!(handle.offset(), 560.);
            for (x, height) in [0., 160.].into_iter().zip(heights) {
                check_shared_rows(primitives, x, 14, (height / 40.) as u32);
            }
        };
        check_end(app.primitives());
        assert!(app.dispatch_scroll_event(&column_scroll(240., -40_000.)));
        assert!(app.dispatch_scroll_event(&column_scroll(80., 40_000.)));
        check_end(app.primitives());
        assert!(!app.dispatch_scroll_event(&column_scroll(240., 40.)));
        handle.scroll_to(320.);
        app.frame().unwrap();
        handle.scroll_to_item(19);
        app.frame().unwrap();
        check_end(app.primitives());
    }
}

#[test]
fn a_scroll_requested_on_click_wakes_exactly_one_idle_frame() {
    use rui::core::WindowOptions;
    for (target, first) in [(Some(40.), 1), (Some(2_000_000.), 17), (None, 17)] {
        let mut app = rui::testing::headless_app();
        let handle = VirtualListHandle::new();
        let other = VirtualListHandle::new();
        let window = app
            .open_window(WindowOptions::new().size(320., 120.), move |_| {
                let h = handle.clone();
                let list = virtual_list(&handle, 20, 40., move |i| {
                    let h = h.clone();
                    div()
                        .w(160.)
                        .bg(Color::hex(i as u32))
                        .on_click(move || match target {
                            Some(offset) => h.scroll_to(offset),
                            None => h.scroll_to_item(19),
                        })
                })
                .id("active")
                .w(160.)
                .h(120.);
                let hidden = virtual_list(&handle, 20, 40., |_| div()).id("hidden").h(0.);
                let mut column = div().flex_col().w(160.);
                if target.is_none() {
                    column = column.child(hidden);
                }
                div()
                    .flex_row()
                    .child(column.child(list))
                    .child(virtual_list(&other, 20, 40., |_| div()).w(160.).h(120.))
            })
            .unwrap();
        app.click(window, Point::new(80., 20.)).unwrap();
        check_shared_rows(app.scene(window).unwrap().primitives(), 0., 0, 3);
        assert_eq!(app.frame().unwrap(), [window]);
        check_shared_rows(app.scene(window).unwrap().primitives(), 0., first, 3);
        assert!(app.frame().unwrap().is_empty());
    }
}

#[test]
fn a_wheel_can_cancel_a_pending_scroll_without_moving_the_parent() {
    for (start, request, delta, inner, outer) in [
        (120., 160., -39., 121., 40.),
        (120., 160., -40., 120., 40.),
        (120., 160., -41., 119., 40.),
        (120., 80., 40., 120., 40.),
        (120., 0., -40., 0., 0.),
        (120., 680., 40., 680., 80.),
        (680., 2_000_000., 40., 680., 80.),
        (680., 2_000_000., -40., 640., 40.),
    ] {
        let handle = VirtualListHandle::new();
        handle.scroll_to(start);
        let list = virtual_list(&handle, 20, 40., |_| div()).w(160.).h(120.);
        let size = Size::new(160., 40.);
        let parent = scroll_view().size(size).offset(0., 40.).child(list);
        let mut p = Presenter::with_root(size, parent);
        p.layout(size).unwrap();
        p.paint();
        p.with_event_context(|parent, cx| {
            assert_eq!(parent.scroll_offset().1, 40.);
            handle.scroll_to(request);
            assert!(parent.handle_scroll_event(cx, &column_scroll(80., delta)));
            assert_eq!((handle.offset(), parent.scroll_offset().1), (inner, outer));
        });
        p.layout(size).unwrap();
        assert_eq!(handle.offset(), inner);
    }
}

#[test]
fn shared_items_use_the_tallest_viewport_even_when_the_first_is_hidden() {
    for heights in [[0., 120.], [120., 0.], [80., 120.], [120., 80.]] {
        for (item, first) in [(0, 0), (1, 0), (8, 6), (18, 16), (19, 17)] {
            let handle = VirtualListHandle::new();
            handle.scroll_to_item(item);
            let mut app = rui::testing::mount(Size::new(320., 120.), |_| {
                shared_columns(&handle, heights, Default::default(), false)
            })
            .unwrap();
            for _ in 0..2 {
                assert_eq!(handle.offset(), first as f32 * 40.);
                for (x, height) in [0., 160.].into_iter().zip(heights) {
                    check_shared_rows(app.primitives(), x, first, (height / 40.) as u32);
                }
                app.frame().unwrap();
            }
        }
    }
}

#[test]
fn a_shared_item_waits_until_a_hidden_column_can_be_measured() {
    for fill in [true, false] {
        let mut app = rui::testing::headless_app();
        let handle = VirtualListHandle::new();
        let lists = handle.clone();
        let height = Rc::new(Cell::new(0.));
        let visible = height.clone();
        let window = app
            .open_window(
                rui::core::WindowOptions::new().size(320., 400.),
                move |_| shared_columns(&lists, [0., visible.get()], Default::default(), fill),
            )
            .unwrap();
        handle.scroll_to_item(8);
        app.app_context_mut().request_redraw();
        app.frame().unwrap();
        assert!(app.frame().unwrap().is_empty());

        height.set(120.);
        app.app_context_mut().request_rebuild();
        app.frame().unwrap();
        check_shared_rows(app.scene(window).unwrap().primitives(), 160., 6, 3);
        assert!(app.frame().unwrap().is_empty());
    }
}

#[test]
fn a_growing_list_measures_scroll_targets_in_newly_visible_rows() {
    use rui::core::event::MouseButton;
    use rui::elements::element::{PointerEvent, PointerEventKind};

    for heights in [[40., 120.], [120., 40.], [0., 120.]] {
        for fill in [false, true] {
            let handle = VirtualListHandle::new();
            let inner = handle.clone();
            handle.scroll_to_item(8);
            let clicks = Rc::new(Cell::new(None));
            let clicked = clicks.clone();
            let list = virtual_list(&VirtualListHandle::new(), 20, 120., move |row| {
                if row == 3 {
                    shared_columns(&inner, heights, clicked.clone(), fill)
                } else {
                    div().w(320.).h(120.)
                }
            })
            .w(320.)
            .h_full();
            let initial = Size::new(320., 120.);
            let mut p = Presenter::with_root(initial, list);
            p.layout(initial).unwrap();
            p.paint();
            p.layout(Size::new(320., 480.)).unwrap();
            p.paint();
            let x = if heights[0] == 120. { 0. } else { 160. };
            check_shared_rows(p.scene().primitives(), x, 6, 3);
            assert_eq!(handle.offset(), 240.);
            for kind in [PointerEventKind::Down, PointerEventKind::Up] {
                p.dispatch_pointer_event(&PointerEvent {
                    kind,
                    button: Some(MouseButton::Left),
                    position: Point::new(x + 80., 380.),
                });
            }
            assert_eq!(clicks.get(), Some(6));
        }
    }
}

#[test]
fn simultaneous_column_resize_uses_the_newly_exposed_inner_viewports() {
    let outer = [VirtualListHandle::new(), VirtualListHandle::new()];
    let pair = [VirtualListHandle::new(), VirtualListHandle::new()];
    let pane = |column: usize, height: f32| {
        let handle = pair[column].clone();
        virtual_list(&outer[column], 20, 120., move |row| {
            if row == 3 {
                shared_columns(&handle, [40., 120.], Default::default(), false)
            } else {
                div().w(320.).h(120.)
            }
        })
        .id(["one", "two"][column])
        .w(320.)
        .h(height)
    };
    let root = |height| {
        div()
            .flex_row()
            .w(640.)
            .h(480.)
            .child(pane(0, height))
            .child(pane(1, 600. - height))
    };
    let size = Size::new(640., 480.);
    let mut p = Presenter::with_root(size, root(120.));
    p.layout(size).unwrap();
    p.paint();
    pair[0].scroll_to_item(8);
    *p.root_mut() = root(480.);
    p.layout(size).unwrap();
    p.paint();
    assert_eq!(pair[0].offset(), 240.);
    check_shared_rows(p.scene().primitives(), 160., 6, 3);
}

#[test]
fn empty_shared_lists_do_not_remeasure_unrelated_siblings() {
    use rui::core::style::Style;
    use rui::elements::element::{LayoutContext, PaintContext};
    use taffy::NodeId;
    struct Probe(rui::elements::Div, Rc<Cell<usize>>);
    impl Element for Probe {
        fn style(&self) -> &Style {
            self.0.style()
        }
        fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
            self.1.set(self.1.get() + 1);
            self.0.layout(cx)
        }
        fn paint(&mut self, cx: &mut PaintContext) {
            self.0.paint(cx)
        }
    }
    let handle = VirtualListHandle::new();
    let mut tree = div()
        .flex_col()
        .child(virtual_list(&handle, 0, 40., |_| div()).h(40.).id("short"))
        .child(virtual_list(&handle, 0, 40., |_| div()).h(120.).id("tall"));
    let layouts = Rc::new(Cell::new(0));
    for _ in 0..8 {
        tree = tree.child(virtual_list(&VirtualListHandle::new(), 1, 40., |_| div()).h(40.));
    }
    handle.scroll_to_item(8);
    let size = Size::new(320., 480.);
    let mut p = Presenter::with_root(size, Probe(tree, layouts.clone()));
    p.layout(size).unwrap();
    assert!(layouts.get() <= 2);
}

#[test]
fn a_nested_sibling_appears_and_disappears_during_the_scroll_request() {
    let handle = VirtualListHandle::new();
    let inner = handle.clone();
    let outer = virtual_list(&VirtualListHandle::new(), 20, 120., move |i| {
        let row = div().w(160.).h(120.);
        if i == 3 {
            row.child(virtual_list(&inner, 20, 40., |_| div()).id("tall").h(120.))
        } else {
            row
        }
    })
    .w(160.)
    .h_full();
    let short = virtual_list(&handle, 20, 40., |_| div())
        .id("short")
        .w(160.)
        .h(40.);
    let root = div().flex_row().w(320.).h_full().child(short).child(outer);
    let initial = Size::new(320., 120.);
    let mut p = Presenter::with_root(initial, root);
    p.layout(initial).unwrap();
    p.paint();
    // The tall sibling is outside the overscan of the short window.
    for (height, expected) in [(480., 240.), (120., 320.)] {
        handle.scroll_to(0.);
        handle.scroll_to_item(8);
        let size = Size::new(320., height);
        p.layout(size).unwrap();
        p.paint();
        assert_eq!(handle.offset(), expected);
        p.layout(size).unwrap();
        assert_eq!(handle.offset(), expected);
    }
}

#[test]
fn a_callback_during_layout_can_request_the_next_scroll() {
    let handle = VirtualListHandle::new();
    let request = handle.clone();
    let list = virtual_list(&handle, 20, 40., move |i| {
        if i == 0 {
            request.scroll_to(160.);
        }
        div()
    })
    .w(240.)
    .h(80.);
    let size = Size::new(240., 80.);
    let mut p = Presenter::with_root(size, list);
    p.layout(size).unwrap();
    p.paint();
    p.layout(size).unwrap();
    assert_eq!(handle.offset(), 160.);
}

#[test]
fn a_temporary_row_range_does_not_cancel_an_editor_or_consume_a_nested_request() {
    use rui::core::{ElementId, text_editing::TextInputCommand};
    use rui::elements::input;
    for (editor, jump) in [(false, false), (true, false), (true, true)] {
        let field = ElementId::named("draft");
        let handle = VirtualListHandle::new();
        let inner = handle.clone();
        let nested = VirtualListHandle::new();
        let other = nested.clone();
        let outer_handle = VirtualListHandle::new();
        let request = outer_handle.clone();
        let outer = virtual_list(&outer_handle, 20, 240., move |i| {
            if jump && i == 6 {
                request.scroll_to(720.);
            }
            let row = div().w(160.).h(240.);
            if i == 3 {
                row.child(virtual_list(&inner, 20, 40., |_| div()).id("tall").h(240.))
            } else {
                row
            }
        })
        .w(160.)
        .h_full();
        let short = virtual_list(&handle, 20, 40., move |i| {
            let row = div().w(160.).h(40.);
            if i != 3 {
                row
            } else if editor {
                row.child(input().id(field))
            } else {
                row.child(virtual_list(&other, 20, 40., |_| div()).h_full())
            }
        })
        .id("short")
        .w(160.)
        .h(40.);
        let size = Size::new(320., 240.);
        let root = div().flex_row().w(320.).h_full().child(short).child(outer);
        let mut p = Presenter::with_root(size, root);
        if editor {
            handle.scroll_to(120.);
        }
        p.layout(size).unwrap();
        p.paint();
        if editor {
            p.set_focused_element(Some(field));
            assert!(
                p.with_event_context(|r, cx| r.handle_text_input_command(
                    cx,
                    &TextInputCommand::BeginComposition("pin".into())
                ))
                .0
            );
        } else {
            nested.scroll_to_item(8);
        }
        handle.scroll_to_item(8);
        if jump {
            outer_handle.scroll_to(1920.);
            p.layout(size).unwrap();
        } else {
            p.layout(Size::new(320., 960.)).unwrap();
        }
        p.paint();
        assert_eq!(handle.offset(), 120.);
        if editor {
            assert_eq!(p.focused_element(), Some(field));
            assert!(
                p.with_event_context(|r, cx| r.handle_text_input_command(
                    cx,
                    &TextInputCommand::CommitComposition("拼".into())
                ))
                .0
            );
        } else {
            assert_eq!(nested.offset(), 320.);
        }
    }
}
