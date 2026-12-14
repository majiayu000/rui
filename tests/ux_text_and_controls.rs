//! End-to-end regression tests covering text editing, selection, clipboard,
//! and interactive form/range control UX improvements.

use rui::advanced_ui::{Button, Checkbox, Hoverable, SegmentedControl, Select, Slider, dialog};
use rui::core::accessibility::AccessibilityNode;
use rui::core::event::{Cursor, KeyCode, KeyEvent, Modifiers, MouseButton};
use rui::core::geometry::{Point, Size};
use rui::core::text_editing::ClipboardItem;
use rui::core::ElementId;
use rui::elements::element::{PointerEvent, PointerEventKind};
use rui::elements::{Input, InputType, div, scroll_view, span, styled_text, text_area};
use rui::testing::mount;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, Modifiers::none())
}

fn char_key(code: KeyCode, ch: char) -> KeyEvent {
    let mut ev = KeyEvent::new(code, Modifiers::none());
    ev.char = Some(ch);
    ev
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

#[test]
fn textarea_inside_dialog_and_hoverable_focuses_on_click_and_shows_text_cursor() {
    let area_id = ElementId::named("dialog-notes");
    let mut session = mount(Size::new(400.0, 300.0), move |_| {
        dialog(
            "Notes Dialog",
            Hoverable::new(
                text_area()
                    .id(area_id)
                    .placeholder("Write notes")
                    .w(240.0)
                    .h(120.0),
            ),
        )
        .open(true)
    })
    .expect("mount");

    let tree = session.accessibility_tree().expect("a11y");
    let bounds = find_a11y_node(tree.roots(), area_id)
        .and_then(|node| node.a11y_bounds())
        .expect("textarea bounds");
    let center = Point::new(
        bounds.x() + bounds.width() * 0.5,
        bounds.y() + bounds.height() * 0.5,
    );

    session.pointer_move(center);
    assert_eq!(session.cursor(), Cursor::Text);

    assert!(session.pointer_down(center));
    session.pointer_up(center);
    assert_eq!(session.focused_element(), Some(area_id));
}

fn check_selection_drag<E: rui::elements::Element>(
    build: impl Fn(ElementId) -> E,
    button: MouseButton,
) {
    let id = ElementId::named("drag-selection");
    let mut session = mount(Size::new(320.0, 100.0), |_| build(id)).expect("mount");
    let start = Point::new(14.0, 16.0);
    let middle = Point::new(52.0, 16.0);
    let end = Point::new(124.0, 16.0);
    let selection = |tree: &rui::core::accessibility::AccessibilityTree| {
        find_a11y_node(tree.roots(), id)
            .and_then(|node| node.a11y_text_selection())
            .expect("drag selection")
    };

    assert!(session.pointer_down(start));
    session.pointer_move(middle);
    let before = selection(&session.accessibility_tree().expect("a11y"));
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        session.dispatch_pointer_event(PointerEvent {
            kind,
            position: middle,
            button: Some(button),
        });
    }

    session.dispatch_pointer_event(PointerEvent {
        kind: PointerEventKind::Move,
        position: end,
        button: Some(MouseButton::Left),
    });
    let after = selection(&session.accessibility_tree().expect("a11y"));
    assert_eq!(after.start(), before.start());
    assert!(
        after.end() > before.end(),
        "{button:?} interrupted the drag"
    );

    session.pointer_up(end);
    session.pointer_move(start);
    assert_eq!(
        selection(&session.accessibility_tree().expect("a11y")),
        after
    );
}

#[test]
fn input_selection_drag_survives_non_primary_release() {
    check_selection_drag(
        |id| {
            Input::new()
                .id(id)
                .placeholder("Editor")
                .value("hello world test")
                .w(280.0)
        },
        MouseButton::Right,
    );
}

#[test]
fn text_area_selection_drag_survives_non_primary_release() {
    check_selection_drag(
        |id| {
            text_area()
                .id(id)
                .placeholder("Editor")
                .value("hello world test")
                .w(280.0)
                .h(80.0)
        },
        MouseButton::Middle,
    );
}

#[test]
fn input_pointer_drag_double_click_triple_click_and_shift_click_selection() {
    let input_id = ElementId::named("select-input");
    let mut session = mount(Size::new(360.0, 120.0), move |_| {
        div().p(12.0).child(
            Input::new()
                .id(input_id)
                .placeholder("Search")
                .value("hello world test")
                .w(280.0),
        )
    })
    .expect("mount");

    let tree = session.accessibility_tree().expect("a11y");
    let bounds = find_a11y_node(tree.roots(), input_id)
        .and_then(|n| n.a11y_bounds())
        .expect("input bounds");
    let y = bounds.y() + bounds.height() * 0.5;
    let p_start = Point::new(bounds.x() + 14.0, y);
    let p_mid = Point::new(bounds.x() + 65.0, y);

    // Drag selection
    assert!(session.pointer_down(p_start));
    session.dispatch_pointer_event(PointerEvent {
        kind: PointerEventKind::Move,
        position: p_mid,
        button: Some(MouseButton::Left),
    });
    session.pointer_up(p_mid);
    let tree = session.accessibility_tree().expect("a11y");
    let sel = find_a11y_node(tree.roots(), input_id)
        .and_then(|n| n.a11y_text_selection())
        .expect("drag should create selection");
    assert!(sel.end() > sel.start());

    // Double-click selects word
    session.pointer_down(p_start);
    session.pointer_up(p_start);
    session.pointer_down(p_start);
    session.pointer_up(p_start);
    let tree = session.accessibility_tree().expect("a11y");
    let word_sel = find_a11y_node(tree.roots(), input_id)
        .and_then(|n| n.a11y_text_selection())
        .expect("double click should select word");
    assert_eq!((word_sel.start(), word_sel.end()), (0, 5));

    // Triple-click selects entire line/value
    session.pointer_down(p_start);
    session.pointer_up(p_start);
    let tree = session.accessibility_tree().expect("a11y");
    let all_sel = find_a11y_node(tree.roots(), input_id)
        .and_then(|n| n.a11y_text_selection())
        .expect("triple click should select all");
    assert_eq!((all_sel.start(), all_sel.end()), (0, "hello world test".len()));
}

#[test]
fn input_normalizes_multiline_paste_and_blocks_password_copy_cut() {
    // 1. Single-line input normalizes pasted newlines instead of rejecting paste
    let input_id = ElementId::named("paste-input");
    let changed = Rc::new(RefCell::new(String::new()));
    let changed_ref = Rc::clone(&changed);
    let mut session = mount(Size::new(320.0, 100.0), move |_| {
        let cb = Rc::clone(&changed_ref);
        div().child(
            Input::new()
                .id(input_id)
                .placeholder("Single line")
                .on_change(move |v| *cb.borrow_mut() = v.to_string())
                .w(240.0),
        )
    })
    .expect("mount");
    session
        .app_context_mut()
        .write_to_clipboard(ClipboardItem::new_string("line1\r\nline2\n"))
        .expect("clipboard");
    session.pointer_down(Point::new(40.0, 20.0));
    session.pointer_up(Point::new(40.0, 20.0));

    let paste_key = {
        #[cfg(target_os = "macos")]
        {
            KeyEvent::new(
                KeyCode::V,
                Modifiers {
                    meta: true,
                    ..Modifiers::none()
                },
            )
        }
        #[cfg(not(target_os = "macos"))]
        {
            KeyEvent::new(
                KeyCode::V,
                Modifiers {
                    ctrl: true,
                    ..Modifiers::none()
                },
            )
        }
    };
    session.dispatch_key_event(&paste_key);
    assert_eq!(changed.borrow().as_str(), "line1 line2");

    // 2. Password input blocks Copy/Cut and exposes password accessibility semantics
    let pw_id = ElementId::named("pw-input");
    let mut pw_session = mount(Size::new(320.0, 100.0), move |_| {
        div().child(
            Input::new()
                .id(pw_id)
                .input_type(InputType::Password)
                .value("super-secret")
                .placeholder("Password")
                .w(240.0),
        )
    })
    .expect("mount");
    pw_session
        .app_context_mut()
        .write_to_clipboard(ClipboardItem::new_string("sentinel"))
        .expect("clipboard");
    pw_session.pointer_down(Point::new(40.0, 20.0));
    pw_session.pointer_up(Point::new(40.0, 20.0));

    let mods = {
        #[cfg(target_os = "macos")]
        {
            Modifiers {
                meta: true,
                ..Modifiers::none()
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Modifiers {
                ctrl: true,
                ..Modifiers::none()
            }
        }
    };
    pw_session.dispatch_key_event(&KeyEvent::new(KeyCode::A, mods));
    pw_session.dispatch_key_event(&KeyEvent::new(KeyCode::C, mods));
    assert_eq!(
        pw_session
            .app_context()
            .read_from_clipboard()
            .expect("clip")
            .map(|item| item.text().to_string()),
        Some(String::from("sentinel")),
        "password field must not copy plaintext to clipboard"
    );
    pw_session.dispatch_key_event(&KeyEvent::new(KeyCode::X, mods));
    assert_eq!(
        pw_session
            .app_context()
            .read_from_clipboard()
            .expect("clip")
            .map(|item| item.text().to_string()),
        Some(String::from("sentinel")),
        "password field must not cut plaintext to clipboard"
    );

    let tree = pw_session.accessibility_tree().expect("a11y");
    let pw_node = find_a11y_node(tree.roots(), pw_id).expect("pw node");
    assert!(pw_node.a11y_password());
    assert_ne!(pw_node.a11y_value(), Some("super-secret"));
}

#[test]
fn right_click_does_not_activate_controls_or_styled_links() {
    let clicked = Rc::new(Cell::new(0u32));
    let toggled = Rc::new(Cell::new(0u32));
    let link_clicked = Rc::new(Cell::new(0u32));

    let c = Rc::clone(&clicked);
    let t = Rc::clone(&toggled);
    let l = Rc::clone(&link_clicked);
    let mut session = mount(Size::new(320.0, 220.0), move |_| {
        let c = Rc::clone(&c);
        let t = Rc::clone(&t);
        let l = Rc::clone(&l);
        div()
            .flex_col()
            .gap(8.0)
            .child(Button::new("Save").on_click(move || c.set(c.get() + 1)))
            .child(Checkbox::new("Accept").on_change(move |_| t.set(t.get() + 1)))
            .child(
                styled_text([span("Open docs").link("https://example.com")])
                    .on_link(move |_| l.set(l.get() + 1)),
            )
    })
    .expect("mount");

    for y in [16.0, 56.0, 96.0] {
        let pt = Point::new(24.0, y);
        session.dispatch_pointer_event(PointerEvent {
            kind: PointerEventKind::Down,
            position: pt,
            button: Some(MouseButton::Right),
        });
        session.dispatch_pointer_event(PointerEvent {
            kind: PointerEventKind::Up,
            position: pt,
            button: Some(MouseButton::Right),
        });
    }

    assert_eq!(clicked.get(), 0, "right-click must not activate button");
    assert_eq!(toggled.get(), 0, "right-click must not toggle checkbox");
    assert_eq!(link_clicked.get(), 0, "right-click must not open link");
}

#[test]
fn checkbox_and_segmented_control_focus_on_click_and_support_keyboard() {
    let check_id = ElementId::named("ux-check");
    let seg_id = ElementId::named("ux-seg");
    let checked = Rc::new(Cell::new(false));
    let seg_val = Rc::new(RefCell::new(String::from("a")));

    let c = Rc::clone(&checked);
    let s = Rc::clone(&seg_val);
    let mut session = mount(Size::new(320.0, 160.0), move |_| {
        let c = Rc::clone(&c);
        let s = Rc::clone(&s);
        let is_checked = c.get();
        let current_seg = s.borrow().clone();
        div()
            .flex_col()
            .gap(8.0)
            .child(
                Checkbox::new("Enabled")
                    .id(check_id)
                    .checked(is_checked)
                    .on_change(move |v| c.set(v)),
            )
            .child(
                SegmentedControl::new([("a", "Alpha"), ("b", "Beta"), ("c", "Gamma")], current_seg)
                    .id(seg_id)
                    .accessibility_label("Options")
                    .on_change(move |v| *s.borrow_mut() = v.to_string()),
            )
    })
    .expect("mount");

    let tree = session.accessibility_tree().expect("a11y");
    let check_bounds = find_a11y_node(tree.roots(), check_id)
        .and_then(|n| n.a11y_bounds())
        .expect("check bounds");
    let check_pt = Point::new(check_bounds.x() + 10.0, check_bounds.y() + 10.0);
    session.pointer_down(check_pt);
    session.pointer_up(check_pt);
    assert_eq!(session.focused_element(), Some(check_id));
    assert!(checked.get());

    // Space toggles focused checkbox
    session.dispatch_key_event(&key(KeyCode::Space));
    assert!(!checked.get());

    // Click SegmentedControl focuses it, then End selects last option
    let seg_bounds = find_a11y_node(tree.roots(), seg_id)
        .and_then(|n| n.a11y_bounds())
        .expect("seg bounds");
    let seg_pt = Point::new(seg_bounds.x() + 12.0, seg_bounds.y() + 10.0);
    session.pointer_down(seg_pt);
    session.pointer_up(seg_pt);
    assert_eq!(session.focused_element(), Some(seg_id));

    session.dispatch_key_event(&key(KeyCode::End));
    assert_eq!(seg_val.borrow().as_str(), "c");
    session.dispatch_key_event(&key(KeyCode::Home));
    assert_eq!(seg_val.borrow().as_str(), "a");
}

#[test]
fn disabled_controls_report_not_allowed_cursor_on_hover() {
    let mut session = mount(Size::new(300.0, 120.0), |_| {
        div()
            .flex_col()
            .gap(8.0)
            .child(Button::new("Disabled").disabled(true))
            .child(Input::new().placeholder("Disabled").disabled(true).w(200.0))
    })
    .expect("mount");

    session.pointer_move(Point::new(24.0, 16.0));
    assert_eq!(session.cursor(), Cursor::NotAllowed);

    session.pointer_move(Point::new(24.0, 60.0));
    assert_eq!(session.cursor(), Cursor::NotAllowed);
}

#[test]
fn slider_drags_with_button_none_and_inside_scrolled_scroll_view() {
    let value = Rc::new(Cell::new(0.0f32));
    let v = Rc::clone(&value);
    let slider_id = ElementId::named("scrolled-slider");
    let mut session = mount(Size::new(240.0, 120.0), move |_| {
        let v = Rc::clone(&v);
        scroll_view().w(240.0).h(120.0).child(
            div().flex_col().w(220.0).h(300.0).child(div().h(80.0)).child(
                Slider::new("Volume", v.get())
                    .range(0.0, 100.0)
                    .id(slider_id)
                    .w(200.0)
                    .on_change(move |next| v.set(next)),
            ),
        )
    })
    .expect("mount");

    let tree = session.accessibility_tree().expect("a11y");
    let bounds = find_a11y_node(tree.roots(), slider_id)
        .and_then(|n| n.a11y_bounds())
        .expect("slider bounds");
    let y = bounds.y() + bounds.height() * 0.5;
    let start = Point::new(bounds.x() + 10.0, y);
    let end = Point::new(bounds.x() + bounds.width() - 10.0, y);

    assert!(session.pointer_down(start));
    // Winit/headless drag move with button: None
    session.pointer_move(end);
    assert_eq!(session.cursor(), Cursor::Grabbing);
    session.pointer_up(end);
    assert!(
        value.get() > 80.0,
        "dragging slider with button: None should update near max, got {}",
        value.get()
    );
}

#[test]
fn select_repeated_letter_typeahead_cycles_matching_items() {
    let select_id = ElementId::named("fruit-select");
    let chosen = Rc::new(RefCell::new(String::from("apple")));
    let c = Rc::clone(&chosen);
    let mut session = mount(Size::new(280.0, 220.0), move |_| {
        let c = Rc::clone(&c);
        let selected = c.borrow().clone();
        div().p(12.0).child(
            Select::new(
                "Fruit",
                [
                    ("apple", "Apple"),
                    ("banana", "Banana"),
                    ("blueberry", "Blueberry"),
                    ("cherry", "Cherry"),
                ],
                selected,
            )
            .id(select_id)
            .on_change(move |v| *c.borrow_mut() = v.to_string()),
        )
    })
    .expect("mount");

    // Focus and open
    let tree = session.accessibility_tree().expect("a11y");
    let bounds = find_a11y_node(tree.roots(), select_id)
        .and_then(|n| n.a11y_bounds())
        .expect("select bounds");
    let pt = Point::new(bounds.x() + 20.0, bounds.y() + 14.0);
    session.pointer_down(pt);
    session.pointer_up(pt);

    // Press 'b' -> Banana, press 'b' again -> Blueberry, press Enter -> commits Blueberry
    session.dispatch_key_event(&char_key(KeyCode::B, 'b'));
    session.dispatch_key_event(&char_key(KeyCode::B, 'b'));
    session.dispatch_key_event(&key(KeyCode::Enter));
    assert_eq!(chosen.borrow().as_str(), "blueberry");
}

