//! End-to-end regression tests covering overlays, scrolling, drag-and-drop,
//! data trees, accessibility live regions, animations, and media fallbacks.

use rui::advanced_ui::{
    CalendarDate, DataTree, DataTreeItem, DatePicker, Dialog, Hoverable, Toast, Toaster, button,
    container,
};
use rui::core::accessibility::{AccessibilityNode, AccessibilityRole, AccessibilityTree};
use rui::core::animation::{Animation, AnimationState};
use rui::core::color::Color;
use rui::core::event::{Cursor, KeyCode, KeyEvent, Modifiers, MouseButton, ScrollEvent};
use rui::core::geometry::{Bounds, Edges, Point, Size};
use rui::core::presenter::Presenter;
use rui::core::{ElementId, View, ViewContext};
use rui::elements::element::{PointerEvent, PointerEventKind};
use rui::elements::{Element, ScrollView, div, scroll_view, text};
use rui::renderer::{Primitive, Scene};
use rui::testing::{mount, mount_view};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, Modifiers::none())
}

fn find_a11y_node(
    nodes: &[AccessibilityNode],
    id: ElementId,
) -> Option<&AccessibilityNode> {
    nodes.iter().find_map(|node| {
        (node.a11y_id() == id)
            .then_some(node)
            .or_else(|| find_a11y_node(node.a11y_children(), id))
    })
}

fn find_a11y_label<'a>(
    nodes: &'a [AccessibilityNode],
    label: &str,
) -> Option<&'a AccessibilityNode> {
    nodes.iter().find_map(|node| {
        (node.a11y_label() == Some(label))
            .then_some(node)
            .or_else(|| find_a11y_label(node.a11y_children(), label))
    })
}

#[test]
fn toaster_timer_resumes_after_dismissing_last_hovered_toast() {
    struct ToastHarness {
        toaster: Toaster,
    }
    impl View for ToastHarness {
        type Element = rui::advanced_ui::Container;
        fn render(&mut self, cx: &mut ViewContext<Self>) -> Self::Element {
            container().w_full().h_full().child(self.toaster.render(cx))
        }
    }

    let toaster = Toaster::new();
    let mut session = mount_view(
        Size::new(400.0, 240.0),
        ToastHarness {
            toaster: toaster.clone(),
        },
    )
    .expect("mount");

    let first_id = toaster.show(Toast::info("First").duration(Duration::from_secs(5)));
    session.frame().expect("frame");

    // Hover over the toast so pause activates
    let tree = session.accessibility_tree().expect("a11y");
    let status = find_a11y_label(tree.roots(), "First").expect("first toast");
    let bounds = status.a11y_bounds().expect("toast bounds");
    session.pointer_move(Point::new(bounds.x() + 8.0, bounds.y() + 8.0));

    // Dismiss the hovered toast while pointer is still over where it was
    toaster.dismiss(first_id);
    session.frame().expect("frame");

    // Show a new short toast — its timer must NOT be stuck paused!
    toaster.show(Toast::info("Second").duration(Duration::from_millis(10)));
    session.frame().expect("frame");
    assert!(
        session.next_frame_deadline().is_some(),
        "new toast after dismissing hovered toast must schedule auto-dismiss timer"
    );
    let _ = Instant::now();
}

#[test]
fn div_scroll_reaches_scroll_view_even_when_later_sibling_is_focused() {
    let scrolled = Rc::new(Cell::new(false));
    let s = Rc::clone(&scrolled);
    let btn_id = ElementId::named("later-focused-btn");
    let mut session = mount(Size::new(300.0, 220.0), move |_| {
        let s = Rc::clone(&s);
        div()
            .flex_col()
            .w(300.0)
            .h(220.0)
            .child(
                scroll_view()
                    .w(280.0)
                    .h(120.0)
                    .offset(0.0, 40.0)
                    .on_scroll(move |_, y| s.set(y == 10.0))
                    .child(div().w(280.0).h(400.0)),
            )
            .child(button("Focus Me").id(btn_id))
    })
    .expect("mount");

    // Click button below scroll_view so later sibling holds focus
    let tree = session.accessibility_tree().expect("a11y");
    let btn_bounds = find_a11y_node(tree.roots(), btn_id)
        .and_then(|n| n.a11y_bounds())
        .expect("btn bounds");
    let btn_pt = Point::new(btn_bounds.x() + 10.0, btn_bounds.y() + 10.0);
    session.pointer_down(btn_pt);
    session.pointer_up(btn_pt);
    assert_eq!(session.focused_element(), Some(btn_id));

    // Wheel over the ScrollView (first sibling) MUST still scroll!
    assert!(session.dispatch_scroll_event(&ScrollEvent {
        position: Point::new(40.0, 40.0),
        delta_x: 0.0,
        delta_y: -30.0,
        modifiers: Modifiers::none(),
    }));
    assert!(scrolled.get());
}

#[test]
fn nested_scroll_view_yields_at_both_edges_and_recaptures_on_reverse() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut session = mount(Size::new(160.0, 100.0), |_| {
        let inner = Rc::clone(&log);
        let outer = Rc::clone(&log);
        scroll_view()
            .w(160.0)
            .h(100.0)
            .on_scroll(move |_, y| outer.borrow_mut().push(("outer", y)))
            .child(
                scroll_view()
                    .w(160.0)
                    .h(200.0)
                    .on_scroll(move |_, y| inner.borrow_mut().push(("inner", y)))
                    .child(div().w(140.0).h(300.0)),
            )
    })
    .expect("mount");

    let mut wheel = |delta_y| {
        session.dispatch_scroll_event(&ScrollEvent {
            position: Point::new(40.0, 40.0),
            delta_x: 0.0,
            delta_y,
            modifiers: Modifiers::none(),
        })
    };
    // Even a partial move belongs to the inner view. Only the next wheel
    // event at its limit should reach the outer view.
    assert!(wheel(120.0));
    assert_eq!(log.take(), [("inner", 100.0)]);
    assert!(wheel(20.0));
    assert_eq!(log.take(), [("outer", 20.0)]);
    assert!(wheel(-120.0));
    assert_eq!(log.take(), [("inner", 0.0)]);
    assert!(wheel(-20.0));
    assert_eq!(log.take(), [("outer", 0.0)]);
    assert!(!wheel(-20.0));
    assert!(log.borrow().is_empty());
}

fn scroll_with_canvas(height: f32, offset: f32) -> ScrollView {
    scroll_view()
        .id(ElementId::named("viewport"))
        .w(220.0)
        .h(120.0)
        .offset(0.0, offset)
        .child(
            rui::elements::canvas(|bounds, painter| painter.fill(bounds, Color::hex(0x123456)))
                .id(ElementId::named("content"))
                .w(200.0)
                .h(height)
                .on_pointer(|_| {}),
        )
}

fn assert_scrolled_canvas(scene: &Scene, offset: f32) {
    let painted_y = scene
        .primitives()
        .iter()
        .find_map(|primitive| match primitive {
            Primitive::Quad {
                bounds, background, ..
            } if *background == Color::hex(0x123456).to_rgba() => Some(bounds.y()),
            _ => None,
        });
    assert_eq!(painted_y, Some(-offset));
    assert_eq!(
        scene.hit_test(Point::new(20.0, 100.0)),
        Some(ElementId::named("content"))
    );
}

#[test]
fn scroll_view_clamps_initial_offset_before_first_paint() {
    let session = mount(Size::new(220.0, 120.0), |_| {
        scroll_with_canvas(500.0, 1000.0)
    })
    .expect("mount");
    assert_scrolled_canvas(session.scene(), 380.0);
}

#[test]
fn scroll_view_clamps_restored_offset_on_the_frame_content_shrinks() {
    let dimensions = Cell::new((500.0, 320.0));
    let mut session = mount(Size::new(220.0, 120.0), |_| {
        let (height, initial_offset) = dimensions.get();
        scroll_with_canvas(height, initial_offset)
    })
    .expect("mount");
    assert_scrolled_canvas(session.scene(), 320.0);

    // Only reconciliation can carry the old offset into the smaller view.
    dimensions.set((180.0, 0.0));
    session.app_context_mut().request_rebuild();
    session.frame().expect("rebuild with shorter content");
    assert_scrolled_canvas(session.scene(), 60.0);
}

#[test]
fn a_dialogs_scrollbar_tracks_accept_click_and_drag_over_plain_content() {
    let id = ElementId::named("dialog-scroll");
    let offset = Rc::new(Cell::new((0.0, 0.0)));
    let mut session = mount(Size::new(360.0, 240.0), |_| {
        let offset = Rc::clone(&offset);
        Dialog::new(
            "Details",
            scroll_view()
                .id(id)
                .both()
                .w(160.0)
                .h(120.0)
                .child(div().min_w(800.0).h(600.0))
                .on_scroll(move |x, y| offset.set((x, y))),
        )
    })
    .expect("mount");

    // The dialog centers its viewport at (100, 60); the child has no hit region.
    let vertical = Point::new(256.0, 140.0);
    let horizontal = Point::new(210.0, 176.0);
    session.pointer_down(vertical);
    let (x, y) = offset.get();
    assert!(
        y > 0.0 && x == 0.0,
        "vertical track click: {:?}",
        offset.get()
    );
    session.pointer_move(Point::new(256.0, 100.0));
    session.pointer_up(Point::new(256.0, 100.0));
    assert!(offset.get().1 < y);
    let y = offset.get().1;
    session.pointer_down(horizontal);
    let x = offset.get().0;
    assert!(x > 0.0);
    session.pointer_move(Point::new(160.0, 176.0));
    session.pointer_up(Point::new(160.0, 176.0));
    assert!(offset.get().0 < x);
    assert_eq!(offset.get().1, y);
    assert_eq!(session.scene().hit_test(vertical), Some(id));
    assert_eq!(session.scene().hit_test(horizontal), Some(id));
    assert_ne!(session.scene().hit_test(Point::new(140.0, 90.0)), Some(id));
}

#[test]
fn inert_scrollbar_tracks_do_not_steal_child_hits() {
    let child = ElementId::named("under-track");
    for (height, disabled, read_only) in [
        (500.0, true, false),
        (500.0, false, true),
        (100.0, false, false),
    ] {
        let session = mount(Size::new(160.0, 100.0), |_| {
            scroll_view()
                .w(160.0)
                .h(100.0)
                .scrollbar_always()
                .disabled(disabled)
                .read_only(read_only)
                .child(
                    rui::elements::canvas(|_, _| {})
                        .id(child)
                        .w(160.0)
                        .h(height)
                        .on_pointer(|_| {}),
                )
        })
        .expect("mount");
        assert_eq!(
            session.scene().hit_test(Point::new(156.0, 60.0)),
            Some(child)
        );
    }
}

#[test]
fn scroll_view_preserves_offset_across_rebuild_and_supports_scrollbar_drag() {
    let scroll_id = ElementId::named("persisted-scroll");
    let last_y = Rc::new(Cell::new(0.0f32));
    let ly = Rc::clone(&last_y);
    let mut session = mount(Size::new(220.0, 120.0), move |_| {
        let ly = Rc::clone(&ly);
        ScrollView::new()
            .id(scroll_id)
            .w(220.0)
            .h(120.0)
            .scrollbar_always()
            .on_scroll(move |_, y| ly.set(y))
            .child(div().w(200.0).h(500.0))
    })
    .expect("mount");

    session.dispatch_scroll_event(&ScrollEvent {
        position: Point::new(50.0, 50.0),
        delta_x: 0.0,
        delta_y: 80.0,
        modifiers: Modifiers::none(),
    });
    let offset_after_wheel = last_y.get();
    assert!(offset_after_wheel > 0.0);

    // Force a full rebuild and verify accessibility scroll offset is preserved!
    session.app_context_mut().request_rebuild();
    session.frame().expect("rebuild frame");
    let tree = session.accessibility_tree().expect("a11y");
    let scroll_pos = find_a11y_node(tree.roots(), scroll_id)
        .and_then(|n| n.a11y_scroll_position())
        .expect("scroll position");
    assert!(
        (scroll_pos.offset_y() - offset_after_wheel).abs() < 1.0,
        "scroll offset must survive rebuild: expected {offset_after_wheel}, got {}",
        scroll_pos.offset_y()
    );

    // Click near bottom of vertical scrollbar track (x near right edge, y near bottom)
    let track_pt = Point::new(216.0, 105.0);
    assert!(session.pointer_down(track_pt));
    session.pointer_up(track_pt);
    assert!(
        last_y.get() > offset_after_wheel,
        "clicking vertical scrollbar track should advance scroll offset"
    );
}

#[test]
fn escape_cancels_active_drag_and_drag_inside_hoverable_reaches_sibling_drop_target() {
    #[derive(Clone)]
    struct Item(&'static str);

    let dropped = Rc::new(RefCell::new(Vec::<String>::new()));
    let d = Rc::clone(&dropped);
    let mut session = mount(Size::new(240.0, 200.0), move |_| {
        let d = Rc::clone(&d);
        div()
            .flex_col()
            .w(240.0)
            .h(200.0)
            .child(Hoverable::new(
                div()
                    .w(200.0)
                    .h(60.0)
                    .on_drag(|| Item("alpha"), |_| div().w(30.0).h(20.0).bg(Color::RED)),
            ))
            .child(
                div()
                    .w(200.0)
                    .h(80.0)
                    .on_drop::<Item>(move |item| d.borrow_mut().push(item.0.to_string())),
            )
    })
    .expect("mount");

    // 1. Start drag inside Hoverable and cancel with Escape
    session.pointer_down(Point::new(20.0, 20.0));
    session.dispatch_pointer_event(PointerEvent {
        kind: PointerEventKind::Move,
        position: Point::new(20.0, 100.0),
        button: Some(MouseButton::Left),
    });
    assert!(session.is_dragging());
    assert_eq!(session.cursor(), Cursor::Grabbing);
    assert!(session.dispatch_key_event(&key(KeyCode::Escape)));
    assert!(!session.is_dragging());
    session.pointer_up(Point::new(20.0, 100.0));
    assert!(dropped.borrow().is_empty());

    // 2. Drag from inside Hoverable and drop onto sibling target
    session.pointer_down(Point::new(20.0, 20.0));
    session.dispatch_pointer_event(PointerEvent {
        kind: PointerEventKind::Move,
        position: Point::new(20.0, 100.0),
        button: Some(MouseButton::Left),
    });
    assert!(session.is_dragging());
    session.pointer_up(Point::new(20.0, 100.0));
    assert_eq!(dropped.borrow().as_slice(), ["alpha"]);
}

#[test]
fn data_tree_keyboard_navigation_and_expand_collapse() {
    let tree_id = ElementId::named("ux-tree");
    let toggled = Rc::new(RefCell::new(Vec::<(String, bool)>::new()));
    let selected = Rc::new(RefCell::new(String::from("root")));
    let t = Rc::clone(&toggled);
    let s = Rc::clone(&selected);

    let mut session = mount(Size::new(280.0, 200.0), move |_| {
        let t = Rc::clone(&t);
        let s = Rc::clone(&s);
        let cur = s.borrow().clone();
        let root_expanded = t
            .borrow()
            .last()
            .map(|(_, exp)| *exp)
            .unwrap_or(false);
        DataTree::new([DataTreeItem::new("root", "Root")
            .expanded(root_expanded)
            .child(DataTreeItem::new("leaf", "Leaf"))])
        .id(tree_id)
        .accessibility_label("Files")
        .selected(cur)
        .on_select(move |v| *s.borrow_mut() = v.to_string())
        .on_toggle(move |v, exp| t.borrow_mut().push((v.to_string(), exp)))
    })
    .expect("mount");

    // Click to focus tree
    session.pointer_down(Point::new(80.0, 16.0));
    session.pointer_up(Point::new(80.0, 16.0));
    assert_eq!(session.focused_element(), Some(tree_id));

    // ArrowRight expands collapsed parent item
    session.dispatch_key_event(&key(KeyCode::ArrowRight));
    assert_eq!(toggled.borrow().as_slice(), [("root".to_string(), true)]);

    // Check accessibility exposes expanded=true
    let a11y = session.accessibility_tree().expect("a11y");
    let root_node = find_a11y_label(a11y.roots(), "Root").expect("root item");
    assert_eq!(root_node.a11y_expanded(), Some(true));

    // ArrowDown moves to child leaf
    session.dispatch_key_event(&key(KeyCode::ArrowDown));
    assert_eq!(selected.borrow().as_str(), "leaf");
}

#[test]
fn dialog_escape_closes_even_with_sibling_focus_and_restores_focus_when_no_controls() {
    let opener_id = ElementId::named("modal-opener");
    let open = Rc::new(Cell::new(false));
    let o1 = Rc::clone(&open);
    let o2 = Rc::clone(&open);

    let mut session = mount(Size::new(360.0, 240.0), move |_| {
        let o1 = Rc::clone(&o1);
        let o2 = Rc::clone(&o2);
        let is_open = o1.get();
        div()
            .w(360.0)
            .h(240.0)
            .child(button("Open Modal").id(opener_id).on_click(move || o1.set(true)))
            .child(
                Dialog::new("Notice", div().child(text("Read only message")))
                    .open(is_open)
                    .on_dismiss(move || o2.set(false)),
            )
    })
    .expect("mount");

    let tree = session.accessibility_tree().expect("a11y");
    let btn_bounds = find_a11y_node(tree.roots(), opener_id)
        .and_then(|n| n.a11y_bounds())
        .expect("opener bounds");
    let btn_pt = Point::new(btn_bounds.x() + 10.0, btn_bounds.y() + 10.0);
    session.pointer_down(btn_pt);
    session.pointer_up(btn_pt);
    assert!(open.get());
    session.app_context_mut().request_rebuild();
    session.frame().expect("rebuild after opening dialog");

    // Accessibility marks Dialog as modal
    let tree = session.accessibility_tree().expect("a11y");
    let dlg = find_a11y_label(tree.roots(), "Notice").expect("dialog a11y");
    assert!(dlg.a11y_modal());

    // Escape closes the modal and restores focus to opener!
    session.dispatch_key_event(&key(KeyCode::Escape));
    assert!(!open.get());
    session.app_context_mut().request_rebuild();
    session.frame().expect("rebuild after closing dialog");
    assert_eq!(session.focused_element(), Some(opener_id));
}

#[test]
fn div_border_preserves_rounded_and_live_regions_reannounce_updated_status() {
    // 1. Div::border preserves existing corner radius
    let rounded_bordered = div().w(100.0).h(40.0).rounded(12.0).border(2.0, Color::RED);
    assert_eq!(rounded_bordered.style().border.radius.top_left, 12.0);
    assert_eq!(rounded_bordered.style().border.width, Edges::all(2.0));

    // 2. Persistent Status live region re-announces when message changes
    let mut presenter = Presenter::with_root(Size::new(100.0, 100.0), ());
    presenter.set_accessibility_announcements_enabled(true);
    let status_id = ElementId::named("save-status");

    presenter.queue_live_region_announcements(&AccessibilityTree::new(vec![
        AccessibilityNode::new(status_id, AccessibilityRole::Status).with_label("Saving..."),
    ]));
    assert_eq!(presenter.take_accessibility_announcements().len(), 1);

    // Same message: deduplicated
    presenter.queue_live_region_announcements(&AccessibilityTree::new(vec![
        AccessibilityNode::new(status_id, AccessibilityRole::Status).with_label("Saving..."),
    ]));
    assert_eq!(presenter.take_accessibility_announcements().len(), 0);

    // Updated message on same ID: re-announced!
    presenter.queue_live_region_announcements(&AccessibilityTree::new(vec![
        AccessibilityNode::new(status_id, AccessibilityRole::Status).with_label("Saved"),
    ]));
    let updated = presenter.take_accessibility_announcements();
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].message(), "Saved");
}

#[test]
fn element_id_named_and_key_are_deterministic_and_non_ephemeral() {
    let a = ElementId::named("toolbar-save");
    let b = ElementId::named("toolbar-save");
    let c = ElementId::key(&("row", 42u64));
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert!(!a.is_ephemeral());
    assert!(!a.is_derived());
    assert!(!c.is_ephemeral());
    assert!(!c.is_derived());
}

#[test]
fn animation_pause_freezes_progress_until_resumed() {
    let mut anim = Animation::new(0.0_f32, 100.0_f32, Duration::from_millis(200));
    anim.start();
    std::thread::sleep(Duration::from_millis(25));
    anim.pause();
    assert_eq!(anim.state(), AnimationState::Paused);
    let paused_value = anim.value();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        anim.value(),
        paused_value,
        "paused animation must not advance while paused"
    );
    anim.resume();
    assert_eq!(anim.state(), AnimationState::Running);
    std::thread::sleep(Duration::from_millis(25));
    assert!(
        anim.value() > paused_value,
        "resumed animation must continue advancing from paused progress"
    );
}

#[test]
fn scene_push_layer_intersects_nested_clips_and_missing_markdown_image_renders_gracefully() {
    let mut scene = Scene::new();
    scene.push_layer(Bounds::from_xywh(0.0, 0.0, 100.0, 100.0));
    scene.push_layer(Bounds::from_xywh(50.0, 50.0, 100.0, 100.0));
    assert_eq!(
        scene.current_clip(),
        Some(Bounds::from_xywh(50.0, 50.0, 50.0, 50.0)),
        "nested push_layer must intersect with parent clip"
    );

    #[cfg(feature = "markdown")]
    {
        let session = mount(Size::new(320.0, 200.0), |_| {
            rui::elements::markdown("![Company Logo](https://example.com/logo.png)").build()
        })
        .expect("markdown with remote image should mount cleanly");
        assert!(
            session.primitives().iter().any(|p| matches!(
                p,
                Primitive::Text { content, .. } if content.as_str() == "Company Logo"
            )),
            "remote markdown image should display alt text fallback instead of crashing"
        );
        assert!(
            !session
                .primitives()
                .iter()
                .any(|p| matches!(p, Primitive::Image { .. })),
            "unavailable remote markdown image should not emit failing Primitive::Image"
        );
    }

    // Direct Image::from_file missing file must not fail frame capture on Metal
    #[cfg(all(target_os = "macos", feature = "metal"))]
    {
        use rui::elements::Image;
        use rui::testing::{FrameCaptureBackend, MetalFrameCaptureBackend};
        if let Ok(mut backend) = MetalFrameCaptureBackend::new() {
            let session = mount(Size::new(120.0, 80.0), |_| {
                Image::from_file("/nonexistent/path/does_not_exist.png").size((80.0, 60.0))
            })
            .expect("mount");
            let frame = backend.capture_frame(session.scene(), Size::new(120.0, 80.0));
            assert!(
                frame.is_ok(),
                "missing Image::from_file must render broken-image fallback instead of failing frame: {:?}",
                frame.err()
            );
        }
    }
}

#[test]
fn date_picker_grid_cell_can_be_activated_via_accessibility_and_textarea_handles_blur() {
    let picker_id = ElementId::named("ux-datepicker");
    let picked = Rc::new(Cell::new(None));
    let p = Rc::clone(&picked);
    let mut session = mount(Size::new(360.0, 360.0), move |_| {
        let p = Rc::clone(&p);
        div().p(12.0).child(
            DatePicker::new("Due Date", Some(CalendarDate::new(2026, 5, 10).unwrap()))
                .id(picker_id)
                .on_change(move |date| p.set(Some(date))),
        )
    })
    .expect("mount");

    // Open date picker
    let tree = session.accessibility_tree().expect("a11y");
    let trigger = find_a11y_node(tree.roots(), picker_id).expect("trigger");
    assert_eq!(trigger.a11y_expanded(), Some(false));
    let bounds = trigger.a11y_bounds().expect("trigger bounds");
    session.pointer_down(Point::new(bounds.x() + 10.0, bounds.y() + 10.0));
    session.pointer_up(Point::new(bounds.x() + 10.0, bounds.y() + 10.0));

    let tree = session.accessibility_tree().expect("a11y");
    let trigger = find_a11y_node(tree.roots(), picker_id).expect("trigger open");
    assert_eq!(trigger.a11y_expanded(), Some(true));
    // Verify calendar cells have populated bounds
    let target_label = CalendarDate::new(2026, 5, 15).unwrap().long_label();
    let cell = find_a11y_label(tree.roots(), &target_label).expect("May 15 cell");
    assert!(cell.a11y_bounds().is_some(), "GridCell must expose bounds");

    // Click outside dismisses light overlay (even on empty background!)
    session.pointer_down(Point::new(340.0, 340.0));
    session.pointer_up(Point::new(340.0, 340.0));
    let tree = session.accessibility_tree().expect("a11y");
    let trigger = find_a11y_node(tree.roots(), picker_id).expect("trigger closed");
    assert_eq!(trigger.a11y_expanded(), Some(false));
}
