use rui::advanced_ui::{SplitAxis, splitter};
use rui::core::color::Color;
use rui::core::event::{KeyCode, KeyEvent, Modifiers, ScrollEvent};
use rui::core::{Bounds, ElementId, Point, Size};
use rui::elements::{canvas, div, scroll_view};
use rui::renderer::Primitive;
use rui::testing::mount;
use std::cell::Cell;
use std::rc::Rc;

const BAR: ElementId = ElementId(43_001);

#[test]
fn panes_fit_the_current_extent_on_first_paint_and_resize() {
    for axis in [SplitAxis::Horizontal, SplitAxis::Vertical] {
        let horizontal = axis == SplitAxis::Horizontal;
        let extent = Rc::new(Cell::new(0.0));
        let mut session = mount(Size::new(100.0, 100.0), |_| {
            let extent = extent.clone();
            let pane = canvas(move |bounds, _| {
                extent.set(if horizontal {
                    bounds.width()
                } else {
                    bounds.height()
                });
            })
            .w_full()
            .h_full();
            splitter("Files", pane, div()).id(BAR).axis(axis)
        })
        .unwrap();

        let observed = [100.0, 320.0, 120.0].map(|size| {
            if size != 100.0 {
                session.resize(Size::new(size, size));
                session.frame().unwrap();
            }
            let tree = session.accessibility_tree().unwrap();
            let at = tree.find(BAR).unwrap().a11y_numeric_value().unwrap().now() as f32;
            let grab = if horizontal {
                Point::new(at + 3.0, 10.0)
            } else {
                Point::new(10.0, at + 3.0)
            };
            assert_eq!(session.scene().hit_test(grab), Some(BAR));
            (extent.get(), at)
        });
        assert_eq!(
            observed,
            [(94.0, 94.0), (200.0, 200.0), (114.0, 114.0)],
            "{axis:?}"
        );
    }
}

#[test]
fn keyboard_and_drag_resize_the_pane_in_the_input_frame() {
    let width = Rc::new(Cell::new(0.0));
    let mut session = mount(Size::new(400.0, 100.0), |_| {
        let width = width.clone();
        let first = canvas(move |bounds, _| width.set(bounds.width()))
            .w_full()
            .h_full();
        splitter("Files", first, div()).id(BAR).position(120.0)
    })
    .unwrap();
    session.request_focus(Some(BAR));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::ArrowRight, Modifiers::none())));
    let after_key = width.get();
    assert!(session.pointer_down(Point::new(133.0, 10.0)));
    assert!(session.pointer_move(Point::new(163.0, 10.0)));
    assert_eq!((after_key, width.get()), (130.0, 160.0));
}

#[test]
fn oversized_pane_content_is_clipped_for_paint_and_hit_testing() {
    let pressed = Rc::new(Cell::new(0));
    let mut session = mount(Size::new(320.0, 80.0), |_| {
        let pressed = pressed.clone();
        let first = canvas(|bounds, painter| painter.fill(bounds, Color::BLACK))
            .w(180.0)
            .h(60.0)
            .id("preview")
            .on_pointer(move |_| pressed.set(pressed.get() + 1));
        splitter("Files", first, div()).id(BAR).position(80.0)
    })
    .unwrap();
    let inside = Point::new(20.0, 20.0);
    let outside = Point::new(120.0, 20.0);
    let clip = Bounds::from_xywh(0.0, 0.0, 80.0, 80.0);
    let clipped = matches!(session.primitives().first(), Some(Primitive::PushClip { bounds, .. }) if *bounds == clip);
    assert_eq!(session.scene().current_clip(), None);
    assert_eq!(session.scene().hit_test(inside), Some("preview".into()));
    let hit = session.scene().hit_test(outside);
    session.pointer_down(outside);
    session.pointer_up(outside);
    assert_eq!((clipped, hit, pressed.get()), (true, None, 0));
    assert!(session.pointer_down(inside));
    session.pointer_up(outside);
    assert_eq!(
        pressed.get(),
        2,
        "a captured release still reaches the canvas"
    );
}

#[test]
fn pane_hit_clip_limits_unregistered_clicks_and_wheel_events() {
    let clicks = Rc::new(Cell::new(0));
    let mut session = mount(Size::new(320.0, 80.0), |_| {
        let clicks = clicks.clone();
        let first = div()
            .w(180.0)
            .h(80.0)
            .on_click(move || clicks.set(clicks.get() + 1))
            .child(
                scroll_view()
                    .w(180.0)
                    .h(80.0)
                    .child(div().w(180.0).h(300.0)),
            );
        splitter("Files", first, div()).position(80.0)
    })
    .unwrap();
    let actions = [120.0, 20.0].map(|x| {
        let position = Point::new(x, 30.0);
        session.pointer_down(position);
        session.pointer_up(position);
        let scroll = session.dispatch_scroll_event(&ScrollEvent {
            position,
            delta_x: 0.0,
            delta_y: 10.0,
            modifiers: Modifiers::none(),
        });
        (clicks.get(), scroll)
    });
    assert_eq!(actions, [(0, false), (1, true)]);
}

#[test]
fn dragging_a_nested_splitter_updates_the_hit_clip_with_the_pane() {
    let mut session = mount(Size::new(400.0, 120.0), |_| {
        let first = canvas(|_, _| {})
            .id("preview")
            .w(180.0)
            .h(80.0)
            .on_pointer(|_| {});
        let split = splitter("Files", first, div())
            .id(BAR)
            .position(150.0)
            .limits(60.0, 180.0);
        div().w(240.0).h(100.0).p(10.0).child(split)
    })
    .unwrap();
    let at = |x| Point::new(x, 20.0);
    assert_eq!(session.scene().hit_test(at(140.0)), Some("preview".into()));
    assert!(session.pointer_down(at(163.0)));
    session.pointer_move(at(20.0));
    // The pane starts at 10 and its 60pt minimum keeps the divider at 70.
    assert_eq!(session.scene().hit_test(at(68.0)), Some("preview".into()));
    assert_eq!(session.scene().hit_test(at(73.0)), Some(BAR));
    assert_eq!(session.scene().hit_test(at(140.0)), None);
}

#[test]
fn splitter_click_in_another_pane_dismisses_a_popover_once() {
    use rui::advanced_ui::popover;
    use rui::elements::AnyElement;

    let observed =
        [(true, false), (false, false), (true, true), (false, true)].map(|(left, hit)| {
            let dismissals = Rc::new(Cell::new(0));
            let events = Rc::new(Cell::new(0));
            let mut session = mount(Size::new(320.0, 160.0), |_| {
                let dismissals = dismissals.clone();
                let events = events.clone();
                let popup = popover("Details", div().w(20.0).h(20.0), div().w(40.0).h(20.0))
                    .open(true)
                    .on_dismiss(move || dismissals.set(dismissals.get() + 1));
                let other: AnyElement = if hit {
                    canvas(|_, _| {})
                        .w_full()
                        .h_full()
                        .id("other")
                        .on_pointer(move |_| events.set(events.get() + 1))
                        .into()
                } else {
                    div().into()
                };
                if left {
                    splitter("Files", popup, other)
                } else {
                    splitter("Files", other, popup)
                }
                .position(80.0)
            })
            .unwrap();
            let point = Point::new(if left { 240.0 } else { 32.0 }, 120.0);
            assert_eq!(session.focused_element(), None);
            assert_eq!(session.scene().overlays().len(), 1);
            assert_eq!(
                session.scene().hit_test(point),
                hit.then(|| ElementId::named("other"))
            );
            session.pointer_down(point);
            let after_down = dismissals.get();
            session.pointer_up(point);
            (
                after_down,
                dismissals.get(),
                session.scene().overlays().len(),
                events.get(),
            )
        });
    assert_eq!(
        observed,
        [(1, 1, 0, 0), (1, 1, 0, 0), (1, 1, 0, 2), (1, 1, 0, 2)]
    );
}

#[test]
fn splitter_clips_the_anchor_but_keeps_its_floating_content_interactive() {
    use rui::advanced_ui::popover;

    let mut session = mount(Size::new(320.0, 160.0), |_| {
        let anchor = canvas(|_, _| {})
            .w(180.0)
            .h(20.0)
            .on_pointer(|_| panic!("press reached a clipped anchor"));
        let panel = canvas(|_, _| {})
            .w(160.0)
            .h(40.0)
            .id("panel")
            .on_pointer(|_| {});
        let popup = popover("Details", anchor, panel).open(true);
        splitter("Files", popup, div()).position(80.0)
    })
    .unwrap();

    let inside = Point::new(120.0, session.scene().overlays()[0].bounds.y() + 10.0);
    assert_eq!(session.scene().hit_test(inside), Some("panel".into()));
    assert!(session.pointer_down(inside));
    session.pointer_up(inside);
    assert_eq!(session.scene().overlays().len(), 1);

    let clipped = Point::new(120.0, 10.0);
    assert_eq!(session.scene().hit_test(clipped), None);
    session.pointer_down(clipped);
    session.pointer_up(clipped);
    assert!(session.scene().overlays().is_empty());
}
