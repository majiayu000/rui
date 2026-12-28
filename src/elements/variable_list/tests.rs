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
