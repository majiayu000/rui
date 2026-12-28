use super::support::*;

// ==================== Padding ====================

#[test]
fn test_div_p() {
    let d = Div::new().p(20.0);
    assert_eq!(d.style.padding, Edges::all(20.0));
}

#[test]
fn test_div_px() {
    let d = Div::new().px(10.0);
    assert_eq!(d.style.padding.left, 10.0);
    assert_eq!(d.style.padding.right, 10.0);
    assert_eq!(d.style.padding.top, 0.0);
    assert_eq!(d.style.padding.bottom, 0.0);
}

#[test]
fn test_div_py() {
    let d = Div::new().py(15.0);
    assert_eq!(d.style.padding.top, 15.0);
    assert_eq!(d.style.padding.bottom, 15.0);
    assert_eq!(d.style.padding.left, 0.0);
    assert_eq!(d.style.padding.right, 0.0);
}

#[test]
fn test_div_pt() {
    let d = Div::new().pt(5.0);
    assert_eq!(d.style.padding.top, 5.0);
}

#[test]
fn test_div_pb() {
    let d = Div::new().pb(8.0);
    assert_eq!(d.style.padding.bottom, 8.0);
}

#[test]
fn test_div_pl() {
    let d = Div::new().pl(12.0);
    assert_eq!(d.style.padding.left, 12.0);
}

#[test]
fn test_div_pr() {
    let d = Div::new().pr(7.0);
    assert_eq!(d.style.padding.right, 7.0);
}

#[test]
fn test_div_padding_combined() {
    let d = Div::new().p(10.0).pt(20.0).pr(5.0);
    assert_eq!(d.style.padding.top, 20.0);
    assert_eq!(d.style.padding.right, 5.0);
    assert_eq!(d.style.padding.bottom, 10.0);
    assert_eq!(d.style.padding.left, 10.0);
}

// ==================== Margin ====================

#[test]
fn test_div_m() {
    let d = Div::new().m(16.0);
    assert_eq!(d.style.margin, Edges::all(16.0));
}

#[test]
fn test_div_mx() {
    let d = Div::new().mx(24.0);
    assert_eq!(d.style.margin.left, 24.0);
    assert_eq!(d.style.margin.right, 24.0);
    assert_eq!(d.style.margin.top, 0.0);
    assert_eq!(d.style.margin.bottom, 0.0);
}

#[test]
fn test_div_my() {
    let d = Div::new().my(32.0);
    assert_eq!(d.style.margin.top, 32.0);
    assert_eq!(d.style.margin.bottom, 32.0);
    assert_eq!(d.style.margin.left, 0.0);
    assert_eq!(d.style.margin.right, 0.0);
}

// ==================== Background ====================

#[test]
fn test_div_bg_color() {
    let d = Div::new().bg(Color::RED);
    match d.style.background {
        Background::Solid(color) => assert_eq!(color, Color::RED),
        _ => panic!("Expected solid background"),
    }
}

#[test]
fn test_div_bg_hex() {
    let d = Div::new().bg(Color::hex(0xFF00FF));
    match d.style.background {
        Background::Solid(_) => {}
        _ => panic!("Expected solid background"),
    }
}

#[test]
fn test_div_bg_gradient() {
    let d = Div::new().bg_gradient(Color::RED, Color::BLUE, 45.0);
    match d.style.background {
        Background::LinearGradient { start, end, angle } => {
            assert_eq!(start, Color::RED);
            assert_eq!(end, Color::BLUE);
            assert_eq!(angle, 45.0);
        }
        _ => panic!("Expected linear gradient background"),
    }
}

// ==================== Border ====================

#[test]
fn test_div_border() {
    let d = Div::new().border(2.0, Color::BLACK);
    assert_eq!(d.style.border.width, Edges::all(2.0));
    assert_eq!(d.style.border.color, Color::BLACK);
}

#[test]
fn test_div_border_color() {
    let d = Div::new().border_color(Color::GREEN);
    assert_eq!(d.style.border.color, Color::GREEN);
}

#[test]
fn test_div_border_width() {
    let d = Div::new().border_width(3.0);
    assert_eq!(d.style.border.width, Edges::all(3.0));
}

#[test]
fn test_div_rounded() {
    let d = Div::new().rounded(8.0);
    assert_eq!(d.style.border.radius, Corners::all(8.0));
}

#[test]
fn test_div_rounded_t() {
    let d = Div::new().rounded_t(12.0);
    assert_eq!(d.style.border.radius.top_left, 12.0);
    assert_eq!(d.style.border.radius.top_right, 12.0);
    assert_eq!(d.style.border.radius.bottom_left, 0.0);
    assert_eq!(d.style.border.radius.bottom_right, 0.0);
}

#[test]
fn test_div_rounded_b() {
    let d = Div::new().rounded_b(10.0);
    assert_eq!(d.style.border.radius.bottom_left, 10.0);
    assert_eq!(d.style.border.radius.bottom_right, 10.0);
    assert_eq!(d.style.border.radius.top_left, 0.0);
    assert_eq!(d.style.border.radius.top_right, 0.0);
}

#[test]
fn test_div_rounded_full() {
    let d = Div::new().rounded_full();
    assert_eq!(d.style.border.radius, Corners::all(9999.0));
}

// ==================== Shadow ====================

#[test]
fn test_div_shadow() {
    let shadow = Shadow::new(2.0, 4.0, 8.0, Color::rgba(0.0, 0.0, 0.0, 0.2));
    let d = Div::new().shadow(shadow);
    assert!(d.style.shadow.is_some());
    let s = d.style.shadow.unwrap();
    assert_eq!(s.offset_x, 2.0);
    assert_eq!(s.offset_y, 4.0);
    assert_eq!(s.blur_radius, 8.0);
}

#[test]
fn test_div_shadow_sm() {
    let d = Div::new().shadow_sm();
    assert!(d.style.shadow.is_some());
    let s = d.style.shadow.unwrap();
    assert_eq!(s.offset_x, 0.0);
    assert_eq!(s.offset_y, 1.0);
    assert_eq!(s.blur_radius, 2.0);
}

#[test]
fn test_div_shadow_md() {
    let d = Div::new().shadow_md();
    assert!(d.style.shadow.is_some());
    let s = d.style.shadow.unwrap();
    assert_eq!(s.offset_x, 0.0);
    assert_eq!(s.offset_y, 4.0);
    assert_eq!(s.blur_radius, 6.0);
}

#[test]
fn test_div_shadow_lg() {
    let d = Div::new().shadow_lg();
    assert!(d.style.shadow.is_some());
    let s = d.style.shadow.unwrap();
    assert_eq!(s.offset_x, 0.0);
    assert_eq!(s.offset_y, 10.0);
    assert_eq!(s.blur_radius, 15.0);
}

#[test]
fn test_div_no_shadow_by_default() {
    let d = Div::new();
    assert!(d.style.shadow.is_none());
}

// ==================== Opacity ====================

#[test]
fn test_div_opacity() {
    let d = Div::new().opacity(0.5);
    assert_eq!(d.style.opacity, 0.5);
}

#[test]
fn test_div_opacity_full() {
    let d = Div::new().opacity(1.0);
    assert_eq!(d.style.opacity, 1.0);
}

#[test]
fn test_div_opacity_zero() {
    let d = Div::new().opacity(0.0);
    assert_eq!(d.style.opacity, 0.0);
}

// ==================== Overflow ====================

#[test]
fn test_div_overflow_hidden() {
    let d = Div::new().overflow_hidden();
    assert_eq!(d.style.overflow_x, Overflow::Hidden);
    assert_eq!(d.style.overflow_y, Overflow::Hidden);
}

#[test]
fn test_div_overflow_scroll() {
    let d = Div::new().overflow_scroll();
    assert_eq!(d.style.overflow_x, Overflow::Scroll);
    assert_eq!(d.style.overflow_y, Overflow::Scroll);
}

#[test]
fn test_div_overflow_default() {
    let d = Div::new();
    assert_eq!(d.style.overflow_x, Overflow::Visible);
    assert_eq!(d.style.overflow_y, Overflow::Visible);
}

#[test]
fn overflow_hidden_shrinks_flex_item_and_clips_child_hits() {
    use crate::elements::canvas;
    use crate::renderer::Primitive;

    let mut session = crate::testing::mount(Size::new(180.0, 100.0), |_| {
        div()
            .w(100.0)
            .h(40.0)
            .child(
                div().h(40.0).overflow_hidden().child(
                    canvas(|bounds, painter| painter.fill(bounds, Color::RED))
                        .id("wide")
                        .w(120.0)
                        .h(40.0)
                        .on_pointer(|_| {}),
                ),
            )
            .child(div().w(40.0).h(40.0).flex_shrink(0.0).bg(Color::BLUE))
    })
    .expect("layout");

    let scene = session.scene();
    assert_eq!(scene.hit_test(Point::new(20.0, 20.0)), Some("wide".into()));
    assert_eq!(scene.hit_test(Point::new(80.0, 20.0)), None);
    let hit = &scene.layers()[0].hit_regions()[0];
    assert_eq!(hit.bounds.width(), 120.0);
    assert_eq!(hit.visible_bounds, Bounds::from_xywh(0.0, 0.0, 60.0, 40.0));
    assert!(matches!(scene.primitives(), [
        Primitive::PushClip { bounds: clip, .. }, .., Primitive::PopClip,
        Primitive::Quad { bounds: sibling, .. },
    ] if *clip == hit.visible_bounds && sibling.x() == 60.0));
    // Captured releases still reach the canvas to clear its pressed state.
    let outside = Point::new(80.0, 20.0);
    assert!(!session.pointer_down(outside));
    assert!(session.pointer_down(Point::new(20.0, 20.0)));
    assert!(session.pointer_up(outside));
    assert!(!session.pointer_up(outside));
}

#[test]
fn overflow_hidden_masks_clicks_and_preserves_hover_cleanup() {
    use std::cell::Cell;
    use std::rc::Rc;

    for hidden in [false, true] {
        let hovered = Rc::new(Cell::new(false));
        let mut session = crate::testing::mount(Size::new(120.0, 100.0), |_| {
            let hovered = Rc::clone(&hovered);
            div()
                .w(80.0)
                .h(40.0)
                .when(hidden, Div::overflow_hidden)
                .child(
                    div()
                        .w(80.0)
                        .h(80.0)
                        .on_hover(move |inside| hovered.set(inside))
                        .on_click(|| {}),
                )
        })
        .expect("layout");
        let inside = Point::new(10.0, 15.0);
        let outside = Point::new(10.0, 60.0);
        session.pointer_move(inside);
        assert!(hovered.get());
        session.pointer_down(inside);
        assert!(session.pointer_up(inside));
        session.pointer_move(outside);
        assert_eq!(hovered.get(), !hidden);
        session.pointer_down(outside);
        assert_eq!(session.pointer_up(outside), !hidden);
    }
}

#[test]
fn overflow_hidden_empty_clip_does_not_hit_at_origin() {
    let mut session = crate::testing::mount(Size::new(100.0, 100.0), |_| {
        div()
            .w(60.0)
            .h(0.0)
            .overflow_hidden()
            .child(div().w(60.0).h(80.0).on_click(|| {}))
    })
    .expect("layout");
    assert!(!session.pointer_up(Point::ZERO));
}

#[test]
fn overflow_hidden_clips_nested_wheel_events() {
    use crate::core::event::ScrollEvent;
    use crate::elements::scroll_view;
    let mut session = crate::testing::mount(Size::new(120.0, 120.0), |_| {
        div().w(100.0).h(40.0).overflow_hidden().child(
            scroll_view()
                .w(100.0)
                .h(80.0)
                .child(div().w(100.0).h(200.0)),
        )
    })
    .expect("layout");
    let wheel = |y| ScrollEvent {
        position: Point::new(10.0, y),
        delta_x: 0.0,
        delta_y: 10.0,
        modifiers: Default::default(),
    };
    assert!(!session.dispatch_scroll_event(&wheel(60.0)));
    assert!(session.dispatch_scroll_event(&wheel(20.0)));
}

#[test]
fn overflow_hidden_keeps_overlay_presses_outside_the_clip() {
    use crate::advanced_ui::Dialog;
    use crate::elements::canvas;

    let pressed = std::rc::Rc::new(std::cell::Cell::new(None));
    let mut session = crate::testing::mount(Size::new(200.0, 160.0), |_| {
        let pressed = pressed.clone();
        let content = canvas(|_, _| {})
            .w(80.0)
            .h(40.0)
            .id("overlay")
            .on_pointer(move |event| pressed.set(Some(event.position)));
        div()
            .w(20.0)
            .h(20.0)
            .overflow_hidden()
            .child(Dialog::new("Details", content).modal(false))
    })
    .expect("layout");
    let center = Point::new(100.0, 80.0);
    assert_eq!(session.scene().hit_test(center), Some("overlay".into()));
    assert!(session.pointer_down(center));
    assert_eq!(pressed.get(), Some(Point::new(40.0, 20.0)));
}

#[test]
fn overflow_hidden_does_not_extend_the_ancestor_scroll_range() {
    use crate::core::event::ScrollEvent;
    use crate::elements::scroll_view;

    for hidden in [false, true] {
        let mut session = crate::testing::mount(Size::new(100.0, 80.0), |_| {
            scroll_view().w(100.0).h(80.0).child(
                div()
                    .w(100.0)
                    .h(40.0)
                    .when(hidden, Div::overflow_hidden)
                    .child(div().w(100.0).h(200.0)),
            )
        })
        .expect("layout");
        assert_eq!(
            session.dispatch_scroll_event(&ScrollEvent {
                position: Point::new(20.0, 20.0),
                delta_x: 0.0,
                delta_y: 10.0,
                modifiers: Default::default(),
            }),
            !hidden
        );
    }
}

#[test]
fn overflow_hidden_preserves_clip_markers_even_when_outside_the_viewport() {
    use crate::renderer::Primitive;
    let mut session = crate::testing::mount(Size::new(100.0, 40.0), |_| {
        div()
            .w(100.0)
            .h(120.0)
            .flex_col()
            .child(div().w(100.0).h(80.0))
            .child(
                div()
                    .w(60.0)
                    .h(40.0)
                    .overflow_hidden()
                    .child(div().w(60.0).h(40.0).bg(Color::RED)),
            )
    })
    .expect("layout");
    for _ in 0..2 {
        assert!(
            matches!(session.primitives(), [Primitive::PushClip { bounds, .. }, .., Primitive::PopClip] if bounds.y() == 80.0)
        );
        session.frame().expect("replay");
    }
}

#[test]
fn overflow_hidden_empty_ancestor_preserves_nested_clips_on_replay() {
    use crate::renderer::Primitive;

    let mut session = crate::testing::mount(Size::new(100.0, 80.0), |_| {
        div()
            .w(100.0)
            .h(0.0)
            .overflow_hidden()
            .child(
                div()
                    .w(60.0)
                    .h(40.0)
                    .overflow_hidden()
                    .child(div().w(80.0).h(80.0).bg(Color::RED)),
            )
            .child(div().absolute().m(200.0).w(10.0).h(10.0).bg(Color::BLUE))
    })
    .expect("layout");

    session.frame().expect("replay");
    // Reuse the nested clip pair but omit the ordinary offscreen sibling.
    assert!(session.scene().replayed_len() >= 2);
    assert!(matches!(
        session.primitives(),
        [
            Primitive::PushClip { .. },
            Primitive::PushClip { .. },
            ..,
            Primitive::PopClip,
            Primitive::PopClip
        ]
    ));
}
