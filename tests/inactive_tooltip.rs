use rui::ElementId;
use rui::advanced_ui::{Button, tooltip};
use rui::core::event::{KeyCode, KeyEvent, Modifiers};
use rui::core::geometry::Size;
use rui::elements::div;
use rui::testing::mount;
use std::cell::Cell;
use std::rc::Rc;

const WRAPPED: ElementId = ElementId(7_461);
const NEXT: ElementId = ElementId(7_462);

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, Modifiers::none())
}

#[test]
fn tab_skips_inactive_tooltip_children_and_keeps_neighbors_usable() {
    for read_only in [false, true] {
        let count = Rc::new(Cell::new(0));
        let events = Rc::clone(&count);
        let mut session = mount(Size::new(260.0, 120.0), move |_| {
            let events = Rc::clone(&events);
            let wrapped = tooltip(
                Button::new("Wrapped").id(WRAPPED),
                "Synthetic shortcut help",
            )
            .disabled(!read_only)
            .read_only(read_only);
            div().flex_col().child(wrapped).child(
                Button::new("Next")
                    .id(NEXT)
                    .on_click(move || events.set(events.get() + 1)),
            )
        })
        .expect("headless tooltip tree");
        assert!(session.dispatch_key_event(&key(KeyCode::Tab)));
        assert_eq!(session.focused_element(), Some(NEXT));
        let tree = session.accessibility_tree().expect("tooltip tree");
        let child = tree.find(WRAPPED).expect("wrapped button is still visible");
        assert_eq!(child.a11y_label(), Some("Wrapped"));
        assert!(!child.a11y_enabled());
        assert_eq!(child.a11y_read_only(), read_only);
        assert!(child.a11y_actions().is_empty());
        let neighbor = tree.find(NEXT).expect("sibling button");
        assert!(neighbor.a11y_enabled());
        assert!(session.dispatch_key_event(&key(KeyCode::Enter)));
        assert_eq!(count.get(), 1);
    }
}

#[test]
fn inactive_tooltip_child_cannot_activate_with_stale_focus() {
    for read_only in [false, true] {
        let count = Rc::new(Cell::new(0));
        let events = Rc::clone(&count);
        let mut session = mount(Size::new(260.0, 120.0), move |_| {
            let events = Rc::clone(&events);
            tooltip(
                Button::new("Wrapped")
                    .id(WRAPPED)
                    .on_click(move || events.set(events.get() + 1)),
                "Synthetic shortcut help",
            )
            .disabled(!read_only)
            .read_only(read_only)
        })
        .expect("headless tooltip tree");
        // Model a child ID held by keyboard/platform focus at the time it was disabled.
        session.request_focus(Some(WRAPPED));
        assert!(!session.dispatch_key_event(&key(KeyCode::Enter)));
        assert!(!session.dispatch_key_event(&key(KeyCode::Space)));
        assert_eq!(count.get(), 0);
        let tree = session.accessibility_tree().expect("tooltip tree");
        assert!(!tree.find(WRAPPED).expect("wrapped button").a11y_focused());
    }
}
