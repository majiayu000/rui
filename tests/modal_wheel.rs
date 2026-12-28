use rui::advanced_ui::{Dialog, Popover, Splitter};
use rui::core::ElementId;
use rui::core::event::{Modifiers, ScrollEvent};
use rui::core::geometry::{Point, Size};
use rui::elements::{Element, ScrollView, div, list, scroll_view};
use rui::testing::mount;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[test]
fn a_closed_popover_keeps_its_visible_anchor_scrollable() {
    check_wheel(
        Point::new(80.0, 60.0),
        &[("dialog", 10.0)],
        |dialog, page| Popover::new("Panel", div().child(dialog).child(page), div()).open(false),
    );
}

#[test]
fn a_selection_scope_forwards_wheel_events_to_its_content() {
    check_wheel(
        Point::new(80.0, 60.0),
        &[("dialog", 10.0)],
        |dialog, page| rui::elements::selection_scope(div().child(dialog).child(page)),
    );
}

#[test]
fn only_the_topmost_visible_dialog_receives_the_wheel() {
    for nested in [false, true] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut session = mount(Size::new(160.0, 120.0), |_| {
            let pane = |name| {
                let log = Rc::clone(&log);
                scroll_view()
                    .size((120.0, 80.0))
                    .child(div().w(120.0).h(320.0))
                    .on_scroll(move |_, y| log.borrow_mut().push((name, y)))
            };
            let top = Dialog::new("Top", pane("top"));
            let bottom = pane("bottom");
            if nested {
                div().child(Dialog::new("Bottom", div().child(top).child(bottom)))
            } else {
                div().child(Dialog::new("Bottom", bottom)).child(top)
            }
        })
        .unwrap();
        assert_eq!(
            session
                .scene()
                .overlays()
                .iter()
                .filter(|o| o.modal)
                .count(),
            2
        );
        assert!(session.dispatch_scroll_event(&ScrollEvent {
            position: Point::new(80.0, 60.0),
            delta_x: 0.0,
            delta_y: 10.0,
            modifiers: Modifiers::none()
        }));
        assert_eq!(log.take(), [("top", 10.0)], "nested={nested}");
    }
}

fn check_wheel<E: Element>(
    position: Point,
    when_open: &[(&str, f32)],
    build: impl Fn(Dialog, ScrollView) -> E,
) {
    for open in [false, true] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut session = mount(Size::new(160.0, 120.0), |_| {
            let pane = |name| {
                let log = Rc::clone(&log);
                scroll_view()
                    .size((120.0, 80.0))
                    .child(div().w(120.0).h(320.0))
                    .on_scroll(move |_, y| log.borrow_mut().push((name, y)))
            };
            build(
                Dialog::new("Details", pane("dialog")).open(open),
                pane("page"),
            )
        })
        .expect("mount");
        assert_eq!(session.scene().overlays().iter().any(|o| o.modal), open);
        let handled = session.dispatch_scroll_event(&ScrollEvent {
            position,
            delta_x: 0.0,
            delta_y: 10.0,
            modifiers: Modifiers::none(),
        });
        let expected = if open { when_open } else { &[("page", 10.0)] };
        assert_eq!(log.take(), expected, "open={open}");
        assert_eq!(handled, !expected.is_empty(), "open={open}");
    }
}

#[test]
fn splitter_routes_wheel_to_modal_in_first_pane() {
    check_wheel(
        Point::new(80.0, 60.0),
        &[("dialog", 10.0)],
        |dialog, page| Splitter::new("Panes", dialog, page).position(40.0),
    );
}

#[test]
fn list_routes_wheel_to_modal_in_earlier_item() {
    check_wheel(
        Point::new(80.0, 60.0),
        &[("dialog", 10.0)],
        |dialog, page| list().item(dialog).item(page),
    );
}

#[test]
fn popover_content_cannot_scroll_past_modal_in_anchor() {
    check_wheel(
        Point::new(80.0, 60.0),
        &[("dialog", 10.0)],
        |dialog, page| Popover::new("Panel", div().w(40.0).h(20.0).child(dialog), page).open(true),
    );
}

#[test]
fn disabled_modal_in_popover_content_does_not_fall_through_to_anchor() {
    check_wheel(Point::new(20.0, 20.0), &[], |dialog, page| {
        let content = div().w(40.0).h(40.0).child(dialog.disabled(true));
        Popover::new("Panel", page, content).open(true)
    });
}

#[test]
fn a_dialog_in_one_list_row_blocks_wheel_input_to_other_rows_and_the_list() {
    use rui::elements::{VariableListHandle, VirtualListHandle, variable_list, virtual_list};
    let size = Size::new(160.0, 120.0);
    let wheel = |y| ScrollEvent {
        position: Point::new(80.0, y),
        delta_x: 0.0,
        delta_y: 10.0,
        modifiers: Modifiers::none(),
    };
    for variable in [false, true] {
        for disabled in [false, true] {
            let log = Rc::new(RefCell::new(Vec::new()));
            let fixed = VirtualListHandle::new();
            let measured = VariableListHandle::new();
            let open = Cell::new(true);
            let mut session = mount(size, |_| {
                let out = Rc::clone(&log);
                let visible = open.get();
                let row = move |i| {
                    let pane = |w, name| {
                        let out = Rc::clone(&out);
                        scroll_view()
                            .size((w, 40.0))
                            .child(div().w(w).h(200.0))
                            .on_scroll(move |_, y| out.borrow_mut().push((name, y)))
                    };
                    let row = div().w(160.0).h(40.0);
                    match i {
                        0 => row.child(
                            Dialog::new("Details", pane(80.0, "dialog"))
                                .open(visible)
                                .disabled(disabled),
                        ),
                        1 => row.child(pane(160.0, "page")),
                        _ => row,
                    }
                };
                let page = div().w(160.0).h(120.0);
                if variable {
                    page.child(
                        variable_list(&measured, (1..=10).map(ElementId), move |id| {
                            row((id.0 - 1) as usize)
                        })
                        .w(160.0)
                        .h(120.0),
                    )
                } else {
                    page.child(virtual_list(&fixed, 10, 40.0, row).w(160.0).h(120.0))
                }
            })
            .expect("mount list");
            session.dispatch_scroll_event(&wheel(60.0));
            session.dispatch_scroll_event(&wheel(10.0));
            session.frame().expect("modal wheel");
            let offset = || {
                if variable {
                    measured.offset()
                } else {
                    fixed.offset()
                }
            };
            assert_eq!(offset(), 0.0, "variable={variable} disabled={disabled}");
            if disabled {
                assert!(log.borrow().is_empty());
            } else {
                assert_eq!(log.take(), [("dialog", 10.0)]);
            }
            open.set(false);
            if variable {
                // Variable-height rows keep their content until invalidated.
                measured.invalidate(ElementId(1));
            }
            session.app_context_mut().request_rebuild();
            session.dispatch_scroll_event(&wheel(60.0));
            assert_eq!(log.take(), [("page", 10.0)]);
            session.dispatch_scroll_event(&wheel(10.0));
            session.frame().expect("scroll list");
            assert_eq!(offset(), 10.0);
        }
    }
}

#[test]
fn only_painted_fixed_rows_can_block_scrolling_with_a_dialog() {
    use rui::elements::{VirtualListHandle, virtual_list};
    for (start, owner, end) in [
        (0.0, 2, 10.0),
        (80.0, 0, 70.0),
        (0.0, 0, 0.0),
        (80.0, 2, 80.0),
    ] {
        let handle = VirtualListHandle::new();
        handle.scroll_to(start);
        let built = Rc::new(Cell::new(false));
        let mut session = mount(Size::new(160.0, 40.0), |_| {
            let built = Rc::clone(&built);
            virtual_list(&handle, 3, 40.0, move |index| {
                div().w(160.0).h(40.0).when(index == owner, |row| {
                    built.set(true);
                    row.child(Dialog::new("Details", div().w(80.0).h(20.0)))
                })
            })
            .w(160.0)
            .h(40.0)
        })
        .unwrap();
        assert!(built.get());
        assert_eq!(
            session.scene().overlays().iter().any(|o| o.modal),
            start == end
        );
        session.dispatch_scroll_event(&ScrollEvent {
            position: Point::new(80.0, 20.0),
            delta_x: 0.0,
            delta_y: if start == 0.0 { 10.0 } else { -10.0 },
            modifiers: Modifiers::none(),
        });
        session.frame().expect("scroll list");
        assert_eq!(handle.offset(), end);
    }
}

mod custom_modal {
    use super::*;
    use rui::advanced_ui::{button, menu, toolbar};
    use rui::core::event::{Event, FocusEvent, KeyCode, KeyEvent};
    use rui::core::style::Style;
    use rui::elements::AnyElement;
    use rui::elements::element::{EventContext, LayoutContext, PaintContext};
    use rui::renderer::Overlay;
    use taffy::NodeId;

    struct Modal {
        owner: ElementId,
        pane: AnyElement,
    }

    impl Element for Modal {
        fn id(&self) -> Option<ElementId> {
            Some(self.owner)
        }

        fn style(&self) -> &Style {
            self.pane.style()
        }

        fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
            self.pane.layout(cx)
        }

        fn paint(&mut self, cx: &mut PaintContext) {
            let bounds = cx.bounds();
            cx.paint_overlay(
                Overlay::dialog(self.owner, cx.window(), true),
                bounds,
                |overlay| {
                    self.pane.paint(overlay);
                },
            );
        }

        fn handle_scroll_event(&mut self, cx: &mut EventContext, event: &ScrollEvent) -> bool {
            let bounds = cx.layout_bounds();
            self.pane
                .handle_scroll_event(&mut cx.for_overlay(bounds), event)
        }

        fn children(&self) -> &[AnyElement] {
            std::slice::from_ref(&self.pane)
        }

        fn children_mut(&mut self) -> &mut [AnyElement] {
            std::slice::from_mut(&mut self.pane)
        }
    }

    fn focus_pane(transparent: bool, owner: ElementId, controls: impl Element) -> AnyElement {
        if transparent {
            Modal {
                owner,
                pane: controls.into(),
            }
            .into()
        } else {
            Dialog::new("Tools", controls).id(owner).into()
        }
    }

    #[test]
    fn first_paint_and_tab_stay_inside_the_modal_with_or_without_a_dialog_node() {
        for transparent in [false, true] {
            let [page, owner, first, actions] = std::array::from_fn(|_| ElementId::new());
            let mut session = mount(Size::new(320.0, 240.0), |_| {
                let controls = div()
                    .flex_col()
                    .child(button("First").id(first))
                    .child(menu("Actions", [("save", "Save"), ("open", "Open")]).id(actions));
                div()
                    .child(button("Page").id(page))
                    .child(focus_pane(transparent, owner, controls))
                    .child(button("After"))
            })
            .unwrap();
            assert_eq!(session.scene().overlays()[0].owner, owner);
            let tree = session.accessibility_tree().unwrap();
            assert_eq!(tree.find(owner).is_none(), transparent);
            assert_eq!(
                session.focused_element(),
                Some(first),
                "first paint, transparent={transparent}"
            );

            let tab = KeyEvent::new(KeyCode::Tab, Modifiers::none());
            let back = KeyEvent::new(KeyCode::Tab, Modifiers::shift());
            for (event, expected) in [
                (&tab, actions),
                (&tab, first),
                (&back, actions),
                (&back, first),
            ] {
                assert!(session.dispatch_key_event(event));
                assert_eq!(session.focused_element(), Some(expected));
            }
            let item = tree.find(actions).unwrap().a11y_children()[0].a11y_id();
            session.app_context_mut().focus(item);
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(item));
            session.app_context_mut().focus(page);
            session.frame().unwrap();
            assert_eq!(
                session.focused_element(),
                Some(item),
                "reject focus outside the modal"
            );
            assert!(session.dispatch_key_event(&tab));
            assert_eq!(session.focused_element(), Some(first));
        }
    }

    #[test]
    fn an_opening_modal_preserves_requested_focus_then_restores_its_opener() {
        for transparent in [false, true] {
            let [opener, owner, requested] = std::array::from_fn(|_| ElementId::new());
            let open = Cell::new(false);
            let mut session = mount(Size::new(320.0, 240.0), |_| {
                div()
                    .child(button("Open").id(opener))
                    .when(open.get(), |root| {
                        let controls = div()
                            .child(button("First"))
                            .child(button("Requested").id(requested));
                        root.child(focus_pane(transparent, owner, controls))
                    })
            })
            .unwrap();
            session.app_context_mut().focus(opener);
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(opener));
            open.set(true);
            session.app_context_mut().request_rebuild();
            session.app_context_mut().focus(requested);
            session.frame().unwrap();
            assert_eq!(session.scene().overlays()[0].owner, owner);
            assert_eq!(
                session.focused_element(),
                Some(requested),
                "opening, transparent={transparent}"
            );
            open.set(false);
            session.app_context_mut().request_rebuild();
            session.frame().unwrap();
            assert!(session.scene().overlays().is_empty());
            assert_eq!(session.focused_element(), Some(opener));
        }
    }

    fn check_focus_after_close(transparent: bool, retain: bool, replace: bool) {
        let [opener, next, old, inside, new, second] = std::array::from_fn(|_| ElementId::new());
        let active = Cell::new(None);
        let mut session = mount(Size::new(320.0, 240.0), |_| {
            let show = active.get() == Some(old);
            let controls = button("Inside").id(inside);
            let root = div()
                .child(button("Open").id(opener))
                .child(button("Next").id(next));
            let root = if !retain {
                root.when(show, |root| {
                    root.child(focus_pane(transparent, old, controls))
                })
            } else if transparent {
                // A closed popover retains the custom modal without painting it.
                let pane = focus_pane(true, old, controls);
                root.child(Popover::new("Panel", div(), pane).open(show))
            } else {
                root.child(Dialog::new("Old", controls).id(old).open(show))
            };
            root.when(active.get() == Some(new), |root| {
                let controls = div()
                    .child(button("First"))
                    .child(button("Second").id(second));
                root.child(focus_pane(transparent, new, controls))
            })
        })
        .unwrap();
        session.app_context_mut().focus(opener);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(opener));
        active.set(Some(old));
        session.app_context_mut().request_rebuild();
        session.frame().unwrap();
        assert_eq!(session.scene().overlays().last().unwrap().owner, old);
        assert_eq!(session.focused_element(), Some(inside));

        let target = if replace { second } else { next };
        active.set(replace.then_some(new));
        session.app_context_mut().request_rebuild();
        session.app_context_mut().focus(target);
        session.frame().unwrap();
        assert_eq!(
            session.scene().overlays().last().map(|o| o.owner),
            active.get()
        );
        assert_eq!(
            session.focused_element(),
            Some(target),
            "transparent={transparent} retain={retain} replace={replace}"
        );
        if replace {
            active.set(None);
            session.app_context_mut().request_rebuild();
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(opener));
        }
    }

    #[test]
    fn closing_a_modal_respects_a_same_frame_focus_request() {
        for transparent in [false, true] {
            for retain in [false, true] {
                check_focus_after_close(transparent, retain, false);
            }
        }
    }

    #[test]
    fn replacing_a_modal_respects_requested_focus_and_keeps_the_opener() {
        for transparent in [false, true] {
            for retain in [false, true] {
                check_focus_after_close(transparent, retain, true);
            }
        }
    }

    #[test]
    fn regaining_window_focus_as_a_modal_closes_restores_the_page_control() {
        for transparent in [false, true] {
            let [page, owner, inside] = std::array::from_fn(|_| ElementId::new());
            let open = Cell::new(false);
            let mut session = mount(Size::new(320.0, 240.0), |_| {
                div()
                    .child(button("Page").id(page))
                    .when(open.get(), |root| {
                        root.child(focus_pane(transparent, owner, button("Inside").id(inside)))
                    })
            })
            .unwrap();
            session.app_context_mut().focus(page);
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(page));
            session.dispatch_window_event(&Event::Blur(FocusEvent { focused: false }));
            assert_eq!(session.focused_element(), None);
            open.set(true);
            session.app_context_mut().request_rebuild();
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(inside));
            open.set(false);
            session.app_context_mut().request_rebuild();
            session.dispatch_window_event(&Event::Focus(FocusEvent { focused: true }));
            assert!(session.scene().overlays().is_empty());
            assert_eq!(session.focused_element(), Some(page));
        }
    }

    #[test]
    fn an_opening_modal_rejects_background_focus_before_callbacks_run() {
        for transparent in [false, true] {
            let [page, owner, inside] = std::array::from_fn(|_| ElementId::new());
            let open = Cell::new(false);
            let mut session = mount(Size::new(320.0, 240.0), |_| {
                let page = rui::elements::input()
                    .id(page)
                    .accessibility_label("Page")
                    .on_focus(|| panic!("the background gained focus"));
                div().child(page).when(open.get(), |root| {
                    root.child(focus_pane(transparent, owner, button("Inside").id(inside)))
                })
            })
            .unwrap();
            open.set(true);
            session.app_context_mut().request_rebuild();
            session.app_context_mut().focus(page);
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(inside));
        }
    }

    #[test]
    fn a_transparent_modal_with_no_enabled_controls_keeps_focus_off_the_page() {
        let owner = ElementId::new();
        let mut session = mount(Size::new(320.0, 240.0), |_| {
            let tools = toolbar("Tools").disabled(true).child(focus_pane(
                true,
                owner,
                button("Unavailable"),
            ));
            div().child(tools).child(button("Page"))
        })
        .unwrap();
        assert_eq!(session.scene().overlays()[0].owner, owner);
        assert_eq!(session.focused_element(), Some(owner));
        for modifiers in [Modifiers::none(), Modifiers::shift()] {
            session.dispatch_key_event(&KeyEvent::new(KeyCode::Tab, modifiers));
            assert_eq!(session.focused_element(), Some(owner));
        }
    }

    fn check_owner<E: Element>(open: bool, build: impl Fn(Modal, ScrollView) -> E) {
        let owner = ElementId::new();
        let log = Rc::new(RefCell::new(Vec::new()));
        let mut session = mount(Size::new(160.0, 120.0), |_| {
            let pane = |name| {
                let log = Rc::clone(&log);
                scroll_view()
                    .size((120.0, 80.0))
                    .child(div().w(120.0).h(320.0))
                    .on_scroll(move |_, y| log.borrow_mut().push((name, y)))
            };
            build(
                Modal {
                    owner,
                    pane: pane("modal").into(),
                },
                pane("page"),
            )
        })
        .expect("mount");
        assert_eq!(
            session.scene().overlays().last().map(|o| o.owner),
            open.then_some(owner)
        );
        let handled = session.dispatch_scroll_event(&ScrollEvent {
            position: Point::new(80.0, 60.0),
            delta_x: 0.0,
            delta_y: 10.0,
            modifiers: Modifiers::none(),
        });
        let target = if open { "modal" } else { "page" };
        assert_eq!(log.take(), [(target, 10.0)]);
        assert!(handled);
    }

    #[test]
    fn root_owner_forwards_wheel_to_its_content() {
        check_owner(true, |modal, _| modal);
    }

    #[test]
    fn nested_owner_forwards_wheel_without_scrolling_a_later_sibling() {
        for open in [false, true] {
            check_owner(open, |modal, page| {
                div()
                    .size((160.0, 120.0))
                    .when(open, |root| {
                        root.child(div().absolute().size((120.0, 80.0)).child(modal))
                    })
                    .child(page)
            });
        }
    }
}
