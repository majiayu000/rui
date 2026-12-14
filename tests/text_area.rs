use rui::core::accessibility::{AccessibilityAction, AccessibilityContext, AccessibilityTree};
use rui::core::action::{ActionId, StandardAction};
use rui::core::event::{KeyCode, KeyEvent, Modifiers, ScrollEvent};
use rui::core::geometry::{Bounds, Point, Size};
use rui::core::text_editing::{MemoryClipboard, TextEditError, TextInputEvent, TextRange};
use rui::elements::element::{EventContext, LayoutContext, PaintContext};
use rui::elements::{Element, TextArea, div};
use rui::renderer::{Primitive, Scene};
use taffy::TaffyTree;
use taffy::prelude::AvailableSpace;

fn must<T>(result: Result<T, TextEditError>) -> T {
    match result {
        Ok(value) => value,
        Err(err) => panic!("text area operation failed: {err}"),
    }
}

fn range(start: usize, end: usize) -> TextRange {
    match TextRange::new(start, end) {
        Ok(range) => range,
        Err(err) => panic!("range construction failed: {err}"),
    }
}

fn key_event(key: KeyCode) -> KeyEvent {
    KeyEvent::new(key, Modifiers::none())
}

fn shifted_key_event(key: KeyCode) -> KeyEvent {
    KeyEvent::new(key, Modifiers::shift())
}

fn typed_char_event(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Unknown(ch as u32), Modifiers::none()).with_char(ch)
}

fn layout_text_area(area: &mut TextArea) -> (TaffyTree<rui::core::ElementId>, Bounds) {
    let viewport = Size::new(240.0, 120.0);
    let mut taffy = TaffyTree::new();
    let node = area.layout(&mut LayoutContext::new(&mut taffy, viewport));
    taffy
        .compute_layout(
            node,
            taffy::Size {
                width: AvailableSpace::Definite(viewport.width),
                height: AvailableSpace::Definite(viewport.height),
            },
        )
        .expect("text area layout should compute");
    let layout = taffy.layout(node).expect("text area layout should exist");
    let bounds = Bounds::from_xywh(
        layout.location.x,
        layout.location.y,
        layout.size.width,
        layout.size.height,
    );
    (taffy, bounds)
}

#[test]
fn text_area_supports_multiline_editing_ime_and_clipboard() {
    let mut area = TextArea::new().value("ab");
    must(area.apply_key_event(&key_event(KeyCode::Enter)));
    assert_eq!(area.value_text(), "ab\n");

    must(area.apply_text_input_event(TextInputEvent::BeginComposition("你".into())));
    assert_eq!(area.value_text(), "ab\n你");
    assert_eq!(area.marked_text(), Some("你"));
    assert_eq!(area.composition_range(), Some(range(3, "ab\n你".len())));

    must(area.apply_text_input_event(TextInputEvent::UpdateComposition("你好".into())));
    assert_eq!(area.marked_text(), Some("你好"));

    must(area.apply_text_input_event(TextInputEvent::CommitComposition("您好".into())));
    assert_eq!(area.value_text(), "ab\n您好");
    assert_eq!(area.marked_text(), None);
    assert_eq!(area.composition_range(), None);

    must(area.apply_key_event(&shifted_key_event(KeyCode::ArrowLeft)));
    let mut clipboard = MemoryClipboard::new();
    assert!(must(area.copy_selection_to(&mut clipboard)));
    assert_eq!(clipboard.text(), Some("好"));
}

#[test]
fn text_area_readonly_and_disabled_state_block_mutation() {
    let mut read_only = TextArea::new().value("abc").read_only(true);
    must(read_only.apply_key_event(&typed_char_event('x')));
    assert_eq!(read_only.value_text(), "abc");
    must(read_only.apply_key_event(&key_event(KeyCode::ArrowLeft)));
    assert_eq!(read_only.cursor_position(), 2);

    let mut disabled = TextArea::new().value("abc").disabled(true);
    must(disabled.apply_text_input_event(TextInputEvent::CommitComposition("x".into())));
    assert_eq!(disabled.value_text(), "abc");
    let mut clipboard = MemoryClipboard::new();
    assert!(!must(disabled.copy_selection_to(&mut clipboard)));
}

#[test]
fn text_area_text_input_events_dispatch_through_div_to_focused_child() {
    let id = rui::core::ElementId::new();
    let mut root = div().child(TextArea::new().id(id).accessibility_label("Message"));
    let taffy = TaffyTree::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 240.0, 120.0),
        &taffy,
        &mut focused,
    );

    assert!(
        root.handle_text_input_event(&mut cx, &TextInputEvent::CommitComposition("你好".into()))
    );

    let tree = AccessibilityTree::new(
        root.accessibility_nodes(&AccessibilityContext::default())
            .expect("accessibility should build"),
    );
    let node = tree.find(id).expect("text area node should exist");
    assert_eq!(node.a11y_value(), Some("你好"));
}

#[test]
fn text_area_select_all_action_and_accessibility_follow_editability() {
    let id = rui::core::ElementId::new();
    let mut area = TextArea::new()
        .id(id)
        .accessibility_label("Message")
        .value("hello");
    let taffy = TaffyTree::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 240.0, 120.0),
        &taffy,
        &mut focused,
    );

    assert!(
        area.handle_action(&mut cx, &ActionId::from(StandardAction::SelectAll))
            .is_handled()
    );
    assert_eq!(area.selection_range(), Some(range(0, 5)));

    let editable = area
        .accessibility(&AccessibilityContext::new(Some(id)))
        .expect("editable accessibility should build")
        .expect("editable area should expose a node");
    assert!(
        editable
            .a11y_actions()
            .contains(&AccessibilityAction::SetValue)
    );

    let read_only = TextArea::new()
        .id(id)
        .accessibility_label("Message")
        .read_only(true)
        .accessibility(&AccessibilityContext::new(Some(id)))
        .expect("read-only accessibility should build")
        .expect("read-only area should expose a node");
    assert!(
        !read_only
            .a11y_actions()
            .contains(&AccessibilityAction::SetValue)
    );
}

#[test]
fn text_area_handles_delete_word_actions() {
    let id = rui::core::ElementId::new();
    let mut area = TextArea::new()
        .id(id)
        .accessibility_label("Message")
        .value("alpha beta gamma");
    let taffy = TaffyTree::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 240.0, 120.0),
        &taffy,
        &mut focused,
    );

    assert!(
        area.handle_action(&mut cx, &ActionId::from(StandardAction::DeleteWordBackward))
            .is_handled()
    );
    assert_eq!(area.value_text(), "alpha beta ");

    assert!(
        area.handle_action(&mut cx, &ActionId::from(StandardAction::DeleteWordBackward))
            .is_handled()
    );
    assert_eq!(area.value_text(), "alpha ");

    must(area.apply_key_event(&key_event(KeyCode::Home)));
    assert!(
        area.handle_action(&mut cx, &ActionId::from(StandardAction::DeleteWordForward))
            .is_handled()
    );
    assert_eq!(area.value_text(), " ");
}

#[test]
fn text_area_paint_clips_multiline_content_to_bounds() {
    let mut area = TextArea::new()
        .accessibility_label("Message")
        .value("one\ntwo\nthree\nfour")
        .h(40.0)
        .w(160.0);
    let mut taffy = TaffyTree::new();
    let mut layout_cx = LayoutContext::new(&mut taffy, Size::new(160.0, 40.0));
    let node = area.layout(&mut layout_cx);
    taffy
        .compute_layout(
            node,
            taffy::Size {
                width: AvailableSpace::Definite(160.0),
                height: AvailableSpace::Definite(40.0),
            },
        )
        .expect("text area layout should compute");

    let mut scene = Scene::new();
    let mut paint_cx =
        PaintContext::new(&mut scene, Bounds::from_xywh(0.0, 0.0, 160.0, 40.0), &taffy);
    area.paint(&mut paint_cx);

    assert!(matches!(scene.primitives()[1], Primitive::PushClip { .. }));
    assert!(
        scene
            .primitives()
            .iter()
            .any(|primitive| matches!(primitive, Primitive::PopClip))
    );
}

fn scroll_to_first_line() -> ScrollEvent {
    ScrollEvent {
        position: Point::new(20.0, 20.0),
        delta_x: 0.0,
        delta_y: -60.0,
        modifiers: Modifiers::none(),
    }
}

fn first_line_origin(scene: &Scene) -> Point {
    scene
        .primitives()
        .iter()
        .find_map(|primitive| match primitive {
            Primitive::Text { bounds, .. } => Some(bounds.origin),
            _ => None,
        })
        .expect("first line")
}

#[test]
fn unfocused_wheel_scroll_survives_repaint_and_rebuild_until_focus() {
    let mut session = rui::testing::mount(Size::new(160.0, 40.0), |_| {
        TextArea::new()
            .w(160.0)
            .h(40.0)
            .read_only(true)
            .accessibility_label("Notes")
            .value("one\ntwo\nthree\nfour")
    })
    .expect("mount");
    let at_caret = first_line_origin(session.scene());
    assert!(session.dispatch_scroll_event(&scroll_to_first_line()));
    assert_eq!(session.focused_element(), None);
    let scrolled = first_line_origin(session.scene());
    assert_eq!(scrolled.y, at_caret.y + 60.0);
    session.app_context_mut().request_rebuild();
    session.frame().expect("rebuild");
    assert_eq!(first_line_origin(session.scene()), scrolled);

    assert!(session.dispatch_key_event(&key_event(KeyCode::Tab)));
    assert!(session.focused_element().is_some());
    assert_eq!(first_line_origin(session.scene()), at_caret);
}

#[test]
fn focused_wheel_scroll_keeps_native_geometry_until_edit_reveals_the_caret() {
    use rui::elements::element::{PointerEvent, PointerEventKind};

    let id = rui::core::ElementId::new();
    let mut area = TextArea::new()
        .id(id)
        .w(160.0)
        .h(40.0)
        .value("one\ntwo\nthree\nfour");
    let (taffy, bounds) = layout_text_area(&mut area);
    let mut focused = Some(id);
    let mut cx = EventContext::new(bounds, &taffy, &mut focused);
    area.handle_pointer_event(
        &mut cx,
        &PointerEvent {
            kind: PointerEventKind::Move,
            position: Point::new(20.0, 20.0),
            button: None,
        },
    );
    let paint = |area: &mut TextArea| {
        let mut scene = Scene::new();
        area.paint(&mut PaintContext::new(&mut scene, bounds, &taffy));
        first_line_origin(&scene)
    };
    let at_caret = paint(&mut area);
    assert!(area.handle_scroll_event(&mut cx, &scroll_to_first_line()));
    let scrolled = paint(&mut area);
    assert_eq!(scrolled.y, at_caret.y + 60.0);
    let snapshot = area.text_input_snapshot(id).expect("focused editor");
    assert_eq!(snapshot.geometry().expect("shaped text").origin(), scrolled);
    assert_eq!(snapshot.caret_bounds().expect("IME anchor").y(), scrolled.y);
    assert!(area.handle_key_event(&mut cx, &typed_char_event('x')));
    assert_eq!(area.value_text(), "one\ntwo\nthree\nfourx");
    area.refresh_text_geometry(&mut rui::renderer::text::TextMeasureCache::new());
    assert_eq!(paint(&mut area), at_caret);
}

#[test]
fn text_area_uses_shaped_visual_order_for_rtl_navigation() {
    let id = rui::core::ElementId::new();
    let mut area = TextArea::new().id(id).value("שלום");
    let (taffy, bounds) = layout_text_area(&mut area);
    let before = area.cursor_position();
    let mut focused = Some(id);
    let mut cx = EventContext::new(bounds, &taffy, &mut focused);

    assert!(area.handle_key_event(&mut cx, &key_event(KeyCode::ArrowRight)));
    assert!(area.cursor_position() < before);
}

#[test]
fn text_area_mixed_bidi_navigation_crosses_both_run_boundary_affinities() {
    use unicode_segmentation::UnicodeSegmentation;

    let text = "abc שלום";
    let id = rui::core::ElementId::new();
    let mut area = TextArea::new().id(id).value(text);
    let (taffy, bounds) = layout_text_area(&mut area);
    let mut focused = Some(id);
    let mut cx = EventContext::new(bounds, &taffy, &mut focused);

    assert!(area.handle_key_event(&mut cx, &key_event(KeyCode::Home)));
    let mut offsets = vec![area.cursor_position()];
    for _ in 0..text.graphemes(true).count() {
        assert!(area.handle_key_event(&mut cx, &key_event(KeyCode::ArrowRight)));
        offsets.push(area.cursor_position());
    }

    let mut unique_offsets = std::collections::HashSet::new();
    assert!(offsets.iter().any(|offset| !unique_offsets.insert(*offset)));
    let right_edge = match offsets.last() {
        Some(offset) => *offset,
        None => panic!("navigation should record at least one caret"),
    };
    assert!(area.handle_key_event(&mut cx, &key_event(KeyCode::End)));
    assert_eq!(area.cursor_position(), right_edge);
}

#[test]
fn text_area_pointer_hit_testing_uses_multiline_shaped_geometry() {
    use rui::core::event::MouseButton;
    use rui::elements::element::{PointerEvent, PointerEventKind};
    use rui::renderer::text::{TextMeasureCache, TextRequest};

    let id = rui::core::ElementId::new();
    let mut area = TextArea::new().id(id).value("Wi\nnext").w(200.0);
    let (taffy, bounds) = layout_text_area(&mut area);
    let mut cache = TextMeasureCache::new();
    let plan = cache
        .shape_single_line(TextRequest::new("Wi", 14.0, 400, None, 1.0))
        .expect("test text should shape");
    let mut focused = None;
    let mut cx = EventContext::new(bounds, &taffy, &mut focused);
    let event = PointerEvent {
        kind: PointerEventKind::Down,
        position: Point::new(
            bounds.x() + 12.0 + plan.clusters()[0].advance_width,
            bounds.y() + 20.0,
        ),
        button: Some(MouseButton::Left),
    };

    assert!(area.handle_pointer_event(&mut cx, &event));
    assert_eq!(area.cursor_position(), 1);
}

#[test]
fn text_area_wheel_keeps_its_direction_when_the_parent_takes_over() {
    use rui::elements::scroll_view;
    use std::cell::Cell;

    let outer = std::rc::Rc::new(Cell::new(0.0));
    let mut session = rui::testing::mount(Size::new(120.0, 50.0), |_| {
        let offset = std::rc::Rc::clone(&outer);
        scroll_view()
            .w(120.0)
            .h(50.0)
            .on_scroll(move |_, y| offset.set(y))
            .child(
                TextArea::new()
                    .w(120.0)
                    .h(90.0)
                    .read_only(true)
                    .accessibility_label("Notes")
                    .value("one\ntwo\nthree\nfour\nfive\nsix\nseven\neight"),
            )
    })
    .expect("mount");
    let bottom = first_line_origin(session.scene()).y;
    let mut wheel = |delta_y| {
        let handled = session.dispatch_scroll_event(&ScrollEvent {
            delta_y,
            ..scroll_to_first_line()
        });
        (handled, first_line_origin(session.scene()).y, outer.get())
    };

    // Move the inner content away from the caret, then back to its last line.
    assert_eq!(wheel(-8.0), (true, bottom + 8.0, 0.0));
    assert_eq!(wheel(8.0), (true, bottom, 0.0));
    // The next identical event moves the outer view in the same direction.
    assert_eq!(wheel(8.0), (true, bottom - 8.0, 8.0));
    assert_eq!(wheel(-8.0), (true, bottom, 8.0));
    let (handled, top, offset) = wheel(-2000.0);
    assert!(handled && top > bottom && offset == 8.0);
    assert_eq!(wheel(-8.0), (true, top + 8.0, 0.0));
    assert_eq!(wheel(-8.0), (false, top + 8.0, 0.0));
}

#[test]
fn text_area_horizontal_and_shift_wheel_move_in_the_same_direction() {
    for shift in [false, true] {
        let mut session = rui::testing::mount(Size::new(100.0, 50.0), |_| {
            TextArea::new()
                .w(100.0)
                .h(50.0)
                .accessibility_label("Notes")
                .value("A line much longer than the width of the text area")
        })
        .expect("mount");
        let end = first_line_origin(session.scene());
        for (delta, x) in [(-8.0, end.x + 8.0), (8.0, end.x)] {
            assert!(session.dispatch_scroll_event(&ScrollEvent {
                position: Point::new(20.0, 20.0),
                delta_x: if shift { 0.0 } else { delta },
                delta_y: if shift { delta } else { 0.0 },
                modifiers: if shift {
                    Modifiers::shift()
                } else {
                    Modifiers::none()
                },
            }));
            let origin = first_line_origin(session.scene());
            assert!((origin.x - x).abs() < 0.001);
            assert_eq!(origin.y, end.y);
        }
    }
}
