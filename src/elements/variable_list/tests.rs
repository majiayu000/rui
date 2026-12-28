use super::*;
use crate::core::{Point, Size, event::Modifiers, presenter::Presenter};
use crate::elements::element::reconcile;

fn wheel(delta_y: f32) -> ScrollEvent {
    ScrollEvent {
        position: Point::new(20.0, 20.0),
        delta_x: 0.0,
        delta_y,
        modifiers: Modifiers::none(),
    }
}

fn painted_row(primitives: &[Primitive], id: u32) -> Bounds {
    primitives
        .iter()
        .find_map(|primitive| match primitive {
            Primitive::Quad {
                bounds, background, ..
            } if *background == Color::hex(id).to_rgba() => Some(*bounds),
            _ => None,
        })
        .expect("painted row")
}

#[test]
fn wheel_paints_the_new_position_before_the_next_rebuild() {
    let handle = VariableListHandle::new();
    let start = std::cell::Cell::new(101u64);
    let mut session = crate::testing::mount(Size::new(240.0, 300.0), |_| {
        variable_list(&handle, (start.get()..200).map(ElementId::from), |id| {
            div()
                .h(if id.0 == 101 { 20.0 } else { 80.0 })
                .bg(Color::hex(id.0 as u32))
        })
        .w(240.0)
        .h(300.0)
    })
    .unwrap();
    assert!(session.dispatch_scroll_event(&wheel(26.0)));
    assert_eq!(painted_row(session.primitives(), 102).y(), -6.0);
    start.set(1);
    session.app_context_mut().request_rebuild();
    session.frame().unwrap();
    assert_eq!(handle.anchor(), Some((ElementId::from(102u64), 6.0)));
    assert!(session.dispatch_scroll_event(&wheel(4.5)));
    let row = painted_row(session.primitives(), 102);
    assert_eq!((row.y(), row.height()), (-10.5, 80.0));
    assert_eq!(row.max_y(), painted_row(session.primitives(), 103).y());
}

#[test]
fn wheel_tracks_the_reading_anchor_across_history_updates() {
    let viewport = Size::new(240.0, 300.0);
    let handle = VariableListHandle::new();
    let list = |start: u64| {
        variable_list(&handle, (start..100_101).map(ElementId::from), |id| {
            div().h(if id.0.is_multiple_of(2) { 20.0 } else { 80.0 })
        })
        .w(240.0)
        .h(300.0)
    };
    let mut p = Presenter::with_root(viewport, list(101));
    handle.scroll_to_item(ElementId::from(90_000u64));
    p.layout(viewport).unwrap();
    let scroll = |p: &mut Presenter<VariableList>, delta_y| {
        p.with_event_context(|root, cx| root.handle_scroll_event(cx, &wheel(delta_y)))
            .0
    };

    for (start, deltas, expected, within) in [
        (1, [7.0, 19.0], 90_001u64, 6.0),
        (101, [-3.0, -10.0], 90_000, 13.0),
        (101, [0.0625, 0.0625], 90_000, 13.125),
    ] {
        for delta in deltas {
            assert!(scroll(&mut p, delta));
        }
        let mut next = list(start);
        reconcile(&mut next, p.root_mut());
        *p.root_mut() = next;
        p.layout(viewport).unwrap();

        let id = ElementId::from(expected);
        assert_eq!(handle.anchor(), Some((id, within)));
        let root = p.root();
        let index = root
            .built_items()
            .iter()
            .position(|key| *key == id)
            .unwrap();
        assert_eq!(root.geometry[index].0, -within);
        assert!(root.built_items().len() < 30);
    }

    // A pending explicit pixel jump still uses absolute coordinates.
    handle.scroll_to(0.0);
    assert!(!scroll(&mut p, -10.0));
    assert!(scroll(&mut p, 15.0));
    p.layout(viewport).unwrap();
    assert_eq!(handle.anchor(), Some((ElementId::from(101u64), 15.0)));

    assert!(scroll(&mut p, 10.0));
    let mut empty = list(100_101);
    reconcile(&mut empty, p.root_mut());
    *p.root_mut() = empty;
    p.layout(viewport).unwrap();
    assert_eq!(handle.anchor(), None);
    assert_eq!(handle.offset(), 0.0);
}

#[test]
fn wheel_up_measures_the_previous_row_from_its_bottom() {
    let h = VariableListHandle::new();
    h.scroll_to_item(ElementId(3));
    let mut session = crate::testing::mount(Size::new(240.0, 100.0), |_| {
        variable_list(&h, (1..=3).map(ElementId), |id| {
            div()
                .h(if id.0 == 2 { 80.0 } else { 200.0 })
                .bg(Color::hex(id.0 as u32))
        })
        .w(240.0)
        .h(100.0)
    })
    .unwrap();
    assert!(session.dispatch_scroll_event(&wheel(-81.0)));
    assert_eq!(h.anchor(), Some((ElementId(1), 199.0)));
    for (id, y) in [(1, -199.0), (2, 1.0), (3, 81.0)] {
        assert_eq!(painted_row(session.primitives(), id).y(), y);
    }
}

#[test]
fn wheel_walks_short_unmeasured_rows_in_both_directions() {
    let mut observed = Vec::new();
    for (start, delta) in [(10, -107.0), (1, 227.0)] {
        let h = VariableListHandle::new();
        h.scroll_to_item(ElementId(start));
        let mut session = crate::testing::mount(Size::new(240.0, 100.0), |_| {
            variable_list(&h, (1..=10).map(ElementId), |id| {
                div().h(match id.0 {
                    1 | 10 => 200.0,
                    9 => 80.0,
                    _ => 10.0,
                })
            })
            .w(240.0)
            .h(100.0)
        })
        .unwrap();
        assert!(session.dispatch_scroll_event(&wheel(delta)));
        observed.push(h.anchor().unwrap());
    }
    assert_eq!(observed, [(ElementId(6), 3.0), (ElementId(4), 7.0)]);
}

#[test]
fn wheel_keeps_the_measured_anchor_when_heights_are_invalidated() {
    let viewport = Size::new(240.0, 300.0);
    let mut observed = Vec::new();
    for width in [200.0, 240.0] {
        let h = VariableListHandle::new();
        let list = |w| {
            variable_list(&h, (1..=100).map(ElementId), |_| div().h(100.0))
                .w(w)
                .h(300.0)
        };
        let mut presenter = Presenter::with_root(viewport, list(240.0));
        presenter.layout(viewport).unwrap();
        h.scroll_to(60.0);
        presenter.layout(viewport).unwrap();
        assert_eq!(h.anchor(), Some((ElementId(1), 60.0)));
        assert!(
            presenter
                .with_event_context(|root, cx| root.handle_scroll_event(cx, &wheel(1.0)))
                .0
        );
        if width == 240.0 {
            h.invalidate(ElementId(1));
        }
        let mut next = list(width);
        reconcile(&mut next, presenter.root_mut());
        *presenter.root_mut() = next;
        presenter.layout(viewport).unwrap();
        observed.push(h.anchor().unwrap());
    }
    assert_eq!(observed, [(ElementId(1), 61.0); 2]);
}

#[test]
fn wheel_can_travel_farther_than_unmeasured_estimates() {
    let mut observed = Vec::new();
    for (start, delta) in [(3, -181.0), (1, 210.0)] {
        let h = VariableListHandle::new();
        h.scroll_to_item(ElementId(start));
        let mut session = crate::testing::mount(Size::new(240.0, 100.0), |_| {
            variable_list(&h, (1..=3).map(ElementId), |id| {
                div().h(if id.0 == 2 { 80.0 } else { 200.0 })
            })
            .w(240.0)
            .h(100.0)
        })
        .unwrap();
        assert!(session.dispatch_scroll_event(&wheel(delta)));
        observed.push(h.anchor().unwrap());
    }
    assert_eq!(observed, [(ElementId(1), 99.0), (ElementId(2), 10.0)]);
}

#[test]
fn wheel_clamps_the_old_intra_row_offset_before_moving_after_shrink() {
    let view = Size::new(240.0, 300.0);
    let h = VariableListHandle::new();
    let list = |first| {
        variable_list(&h, (1..=100).map(ElementId), move |id| {
            div().h(if id.0 == 1 { first } else { 100.0 })
        })
        .w(240.0)
        .h(300.0)
    };
    let mut p = Presenter::with_root(view, list(100.0));
    p.layout(view).unwrap();
    h.scroll_to(60.0);
    p.layout(view).unwrap();
    assert_eq!(h.anchor(), Some((ElementId(1), 60.0)));
    assert!(
        p.with_event_context(|root, cx| root.handle_scroll_event(cx, &wheel(-1.0)))
            .0
    );
    h.invalidate(ElementId(1));
    let mut next = list(20.0);
    reconcile(&mut next, p.root_mut());
    *p.root_mut() = next;
    p.layout(view).unwrap();
    assert_eq!(h.anchor(), Some((ElementId(1), 20.0 - 0.001 - 1.0)));
}

fn check_distant_wheel(start: u64, delta: f32, expected: u64) {
    use std::cell::Cell;
    struct CountedRow {
        child: AnyElement,
        measures: Rc<Cell<usize>>,
    }
    impl Element for CountedRow {
        fn style(&self) -> &Style {
            self.child.style()
        }
        fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
            self.measures.set(self.measures.get() + 1);
            assert!(
                self.measures.get() < 30,
                "measured 30 rows for a distant wheel jump"
            );
            self.child.layout(cx)
        }
        fn paint(&mut self, cx: &mut PaintContext) {
            self.child.paint(cx)
        }
    }
    let h = VariableListHandle::new();
    let builds = Rc::new(Cell::new(0));
    let measures = Rc::new(Cell::new(0));
    let (b, m) = (builds.clone(), measures.clone());
    let view = Size::new(240.0, 300.0);
    let list = variable_list(&h, (0..100_000).map(ElementId), move |id| {
        b.set(b.get() + 1);
        CountedRow {
            child: div()
                .h(if id.0.is_multiple_of(2) { 20.0 } else { 80.0 })
                .into(),
            measures: m.clone(),
        }
    })
    .w(240.0)
    .h(300.0);
    h.scroll_to_item(ElementId(start));
    let mut p = Presenter::with_root(view, list);
    p.layout(view).unwrap();
    builds.set(0);
    measures.set(0);
    assert!(
        p.with_event_context(|root, cx| root.handle_scroll_event(cx, &wheel(delta)))
            .0
    );
    p.layout(view).unwrap();
    assert_eq!(h.anchor(), Some((ElementId(expected), 0.0)));
    assert!(builds.get() < 30 && measures.get() < 30);
    println!(
        "delta={delta} built={} measured={}",
        builds.get(),
        measures.get()
    );
}

#[test]
fn wheel_jumps_forward_without_building_intervening_rows() {
    check_distant_wheel(0, 2_500_000.0, 62_498);
}

#[test]
fn wheel_jumps_backward_without_building_intervening_rows() {
    check_distant_wheel(90_000, -2_500_000.0, 27_501);
}

fn check_composing_rebuild(
    mut edit: impl FnMut(&mut Vec<(u64, String)>, &VariableListHandle),
    retained: bool,
) {
    use crate::{
        core::WindowOptions,
        elements::{TextArea, input},
    };
    for multiline in [false, true] {
        let handle = VariableListHandle::new();
        let list = handle.clone();
        let rows = Rc::new(RefCell::new(
            (1..=16).map(|id| (id, String::new())).collect::<Vec<_>>(),
        ));
        let data = rows.clone();
        let mut app = crate::testing::headless_app();
        let window = app
            .open_window(WindowOptions::new().size(240., 120.), move |_| {
                let data = data.clone();
                let ids = data
                    .borrow()
                    .iter()
                    .map(|(id, _)| ElementId(*id))
                    .collect::<Vec<_>>();
                variable_list(&list, ids, move |id| -> AnyElement {
                    let i = data.borrow().iter().position(|row| row.0 == id.0).unwrap();
                    let value = data.borrow()[i].1.clone();
                    let target = data.clone();
                    let change = move |text: &str| target.borrow_mut()[i].1 = text.to_owned();
                    let owner = ElementId(100 + id.0);
                    if multiline {
                        TextArea::new()
                            .id(owner)
                            .h(40.)
                            .value(value)
                            .on_change(change)
                            .into()
                    } else {
                        input().id(owner).value(value).on_change(change).into()
                    }
                })
                .w(240.)
                .h(120.)
            })
            .unwrap();
        app.click(window, Point::new(30., 20.)).unwrap();
        assert_eq!(app.focused_element(window).unwrap(), Some(ElementId(101)));
        assert!(
            app.dispatch_text_input_event(window, &TextInputEvent::BeginComposition("pin".into()))
                .unwrap()
        );
        assert_eq!(rows.borrow()[0].1, "pin");

        edit(&mut rows.borrow_mut(), &handle);
        let mut expected = rows.borrow().clone();
        app.app_context_mut().request_rebuild();
        app.frame().unwrap();
        assert_eq!(
            *rows.borrow(),
            expected,
            "rebuild must not write through the detached editor"
        );
        assert_eq!(
            app.focused_element(window).unwrap(),
            retained.then_some(ElementId(101))
        );
        assert_eq!(
            app.dispatch_text_input_event(window, &TextInputEvent::CommitComposition("拼".into()))
                .unwrap(),
            retained
        );
        if retained {
            expected.iter_mut().find(|row| row.0 == 1).unwrap().1 = "拼".into();
        }
        assert_eq!(
            *rows.borrow(),
            expected,
            "commit must only reach the current owner"
        );
    }
}

#[test]
fn clearing_composing_rows_does_not_call_the_removed_editor() {
    check_composing_rebuild(|rows, _| rows.clear(), false);
}

#[test]
fn removing_a_composing_row_preserves_the_replacement_value() {
    check_composing_rebuild(
        |rows, _| {
            rows.remove(0);
            rows[0].1 = "replacement".into();
        },
        false,
    );
}

#[test]
fn invalidating_a_composing_row_preserves_the_supplied_value() {
    check_composing_rebuild(
        |rows, handle| {
            rows[0].1 = "fresh".into();
            handle.invalidate(ElementId(1));
        },
        false,
    );
}

#[test]
fn a_moved_composition_writes_to_the_new_position_even_offscreen() {
    for target in [1, 15] {
        check_composing_rebuild(
            |rows, handle| {
                rows[target].1 = "other".into();
                rows.swap(0, target);
                handle.scroll_to_item(ElementId(rows[0].0));
            },
            true,
        );
    }
}

#[test]
fn reorder_only_rebuilds_moved_rows_needed_by_layout() {
    let view = Size::new(240., 300.);
    let handle = VariableListHandle::new();
    let built = Rc::new(RefCell::new(Vec::new()));
    let list = |ids: &[ElementId]| {
        let built = built.clone();
        variable_list(&handle, ids.iter().copied(), move |id| {
            built.borrow_mut().push(id.0);
            div().h(if id.0.is_multiple_of(2) { 20. } else { 80. })
        })
        .w(240.)
        .h(300.)
    };
    let mut ids = (0..100_000).map(ElementId).collect::<Vec<_>>();
    let mut p = Presenter::with_root(view, list(&ids));
    p.layout(view).unwrap();
    assert_eq!(built.take(), (0..8).collect::<Vec<_>>());
    for (a, b, expected) in [
        (90_000, 90_001, vec![]),
        (1, 2, vec![2, 1]),
        (0, 90_002, vec![90_002]),
    ] {
        ids.swap(a, b);
        handle.scroll_to_item(ids[0]);
        let mut next = list(&ids);
        reconcile(&mut next, p.root_mut());
        *p.root_mut() = next;
        p.layout(view).unwrap();
        assert_eq!(built.take(), expected);
        p.layout(view).unwrap();
        assert!(built.take().is_empty());
    }
}

#[test]
fn a_closing_dialog_exposes_only_the_current_callback_for_ime_cancellation() {
    use crate::advanced_ui::dialog;
    use crate::core::AppContext;
    use crate::elements::{element::element_by_id_mut, input};

    let size = Size::new(480., 300.);
    let owner = ElementId(101);
    for deleted in [false, true] {
        let handle = VariableListHandle::new();
        let data = Rc::new(RefCell::new(vec![
            (ElementId(10), String::new()),
            (ElementId(20), String::from("B")),
        ]));
        let view = |open| {
            let data = data.clone();
            let ids = data.borrow().iter().map(|row| row.0).collect::<Vec<_>>();
            let list = variable_list(&handle, ids, move |id| -> AnyElement {
                if id != ElementId(10) {
                    return div().h(40.).into();
                }
                let pos = data.borrow().iter().position(|row| row.0 == id).unwrap();
                let value = data.borrow()[pos].1.clone();
                let rows = data.clone();
                input()
                    .id(owner)
                    .value(value)
                    .on_change(move |s| rows.borrow_mut()[pos].1 = s.to_owned())
                    .into()
            })
            .w(240.)
            .h(120.);
            div().child(dialog("Edit", list).open(open))
        };
        let mut p = Presenter::with_root(size, view(true));
        p.layout(size).unwrap();
        p.paint();
        p.set_focused_element(Some(owner));
        assert!(
            p.with_event_context(|root, cx| root
                .handle_text_input_command(cx, &TextInputCommand::BeginComposition("pin".into())))
                .0
        );
        assert_eq!(data.borrow()[0].1, "pin");

        let mut app = AppContext::new();
        if deleted {
            data.borrow_mut().clear();
        } else {
            data.borrow_mut().swap(0, 1);
        }
        app.request_rebuild();
        p.rebuild_if_needed(&mut app, &mut |_| view(false));
        p.layout(size).unwrap();
        assert!(p.focused_element().is_none());
        // Native cancellation can find an editor behind a closed dialog even
        // when no new row was laid out.
        if deleted {
            assert!(element_by_id_mut(p.root_mut(), owner).is_none());
            assert!(data.borrow().is_empty());
        } else {
            p.with_event_context(|root, cx| {
                let editor = element_by_id_mut(root, owner).unwrap();
                let focused = cx.focused.replace(owner);
                assert!(editor.handle_text_input_command(cx, &TextInputCommand::CancelComposition));
                *cx.focused = focused;
            });
            assert_eq!(data.borrow()[0].1, "B");
            assert_eq!(data.borrow()[1].1, "");
        }
    }
}

#[test]
fn extensions_keep_only_live_invalidations() {
    let view = Size::new(240.0, 100.0);
    for (range, new) in [(0..100, 0), (1..101, 100)] {
        let h = VariableListHandle::new();
        let list = |ids: std::ops::Range<u64>| {
            variable_list(&h, ids.map(ElementId), |_| div().h(60.0))
                .w(240.0)
                .h(100.0)
        };
        h.scroll_to_item(ElementId(50));
        let mut p = Presenter::with_root(view, list(1..100));
        p.layout(view).unwrap();
        for id in [0, 1, 100] {
            h.invalidate(ElementId(id));
        }
        let mut next = list(range);
        reconcile(&mut next, p.root_mut());
        *p.root_mut() = next;
        p.layout(view).unwrap();
        assert_eq!(h.anchor(), Some((ElementId(50), 0.0)));
        assert_eq!(
            h.0.borrow().invalid,
            HashSet::from([ElementId(1), ElementId(new)])
        );
    }
}

#[test]
fn extensions_reject_duplicate_and_ephemeral_ids() {
    let h = VariableListHandle::new();
    let view = Size::new(240.0, 100.0);
    let list = |ids: &[ElementId]| {
        variable_list(&h, ids.iter().copied(), |_| div().h(60.0))
            .w(240.0)
            .h(100.0)
    };
    let (a, b) = (ElementId(1), ElementId(2));
    Presenter::with_root(view, list(&[a, b]))
        .layout(view)
        .unwrap();
    for id in [a, ElementId::new()] {
        for ids in [[id, a, b], [a, id, b], [a, b, id]] {
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| list(&ids))).is_err());
        }
    }
}

#[test]
fn estimates_follow_ordered_fractional_heights_after_offscreen_edits_and_resize() {
    let view = Size::new(240.0, 300.0);
    let h = VariableListHandle::new();
    let list = |width| {
        variable_list(&h, (1..=1000).map(ElementId), |id| {
            div().h(if id.0.is_multiple_of(2) { 80.3 } else { 20.1 })
        })
        .w(width)
        .h(300.0)
    };
    let mut p = Presenter::with_root(view, list(240.0));
    p.layout_surfaces_mut().0.disable_rounding();
    let check = |p: &mut Presenter<VariableList>| {
        p.layout(view).unwrap();
        let (first, within) = h.anchor().unwrap();
        let s = h.0.borrow();
        let mut sum = 0.0;
        for id in &s.ids {
            if *id == first {
                assert_eq!(h.offset(), sum + within);
            }
            sum += s.heights.get(id).copied().unwrap_or(ESTIMATE);
        }
        assert_eq!(h.estimated_total_height(), sum);
    };
    check(&mut p);
    assert_ne!(h.0.borrow().heights[&ElementId(1)].fract(), 0.0);
    h.scroll_to_item(ElementId(700));
    check(&mut p);
    assert!(
        p.with_event_context(|root, cx| root.handle_scroll_event(cx, &wheel(0.125)))
            .0
    );
    check(&mut p);
    let before = h.offset();
    h.invalidate(ElementId(1));
    check(&mut p);
    assert!(h.offset() > before);
    check(&mut p);
    let mut next = list(160.0);
    reconcile(&mut next, p.root_mut());
    *p.root_mut() = next;
    check(&mut p);
    assert_eq!(h.anchor(), Some((ElementId(700), 0.125)));
    assert!(!h.0.borrow().heights.contains_key(&ElementId(2)));
    p.layout_surfaces_mut().0.enable_rounding();
    check(&mut p);
    assert_eq!(h.0.borrow().heights[&ElementId(700)].fract(), 0.0);
}
