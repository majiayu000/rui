use super::*;
use taffy::TaffyTree;

const FRUIT: [(&str, &str); 4] = [
    ("apple", "Apple"),
    ("banana", "Banana"),
    ("blueberry", "Blueberry"),
    ("cherry", "Cherry"),
];

fn key(key: KeyCode, ch: Option<char>) -> KeyEvent {
    let mut event = KeyEvent::new(key, Modifiers::none());
    event.char = ch;
    event
}

fn changes() -> (Rc<RefCell<Vec<String>>>, impl Fn(&str) + Clone + 'static) {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&changes);
    (changes, move |value: &str| {
        sink.borrow_mut().push(value.to_string())
    })
}

#[test]
fn advanced_ui_select_arrows_open_move_and_enter_picks() {
    let id = ElementId::new();
    let (changes, handler) = changes();
    let mut select = Select::new("Fruit", FRUIT, "apple")
        .id(id)
        .on_change(handler);
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 160.0, 36.0),
        &taffy,
        &mut focused,
    );

    let down = ActionId::Standard(StandardAction::MoveDown);
    assert!(select.handle_action(&mut cx, &down).is_handled());
    assert!(select.is_open());
    assert_eq!(select.highlighted_index(), Some(0));
    assert!(select.handle_action(&mut cx, &down).is_handled());
    assert!(select.handle_action(&mut cx, &down).is_handled());
    assert_eq!(select.highlighted_index(), Some(2));
    let enter = ActionId::Standard(StandardAction::Activate);
    assert!(select.handle_action(&mut cx, &enter).is_handled());
    assert!(!select.is_open());
    assert_eq!(select.selected_value(), "blueberry");
    assert_eq!(&*changes.borrow(), &["blueberry".to_string()]);
    assert_eq!(cx.focused_id(), Some(id));
}

#[test]
fn advanced_ui_select_escape_closes_without_changing() {
    let id = ElementId::new();
    let (changes, handler) = changes();
    let mut select = Select::new("Fruit", FRUIT, "apple")
        .id(id)
        .on_change(handler);
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 160.0, 36.0),
        &taffy,
        &mut focused,
    );

    assert!(select.handle_key_event(&mut cx, &key(KeyCode::Space, Some(' '))));
    assert!(select.is_open());
    assert!(select.handle_key_event(&mut cx, &key(KeyCode::End, None)));
    assert_eq!(select.highlighted_index(), Some(3));
    let cancel = ActionId::Standard(StandardAction::Cancel);
    assert!(select.handle_action(&mut cx, &cancel).is_handled());
    assert!(!select.is_open());
    assert!(!select.handle_action(&mut cx, &cancel).is_handled());
    assert_eq!(select.selected_value(), "apple");
    assert!(changes.borrow().is_empty());
}

#[test]
fn advanced_ui_select_type_ahead_matches_prefixes_and_cycles() {
    let id = ElementId::new();
    let mut select = Select::new("Fruit", FRUIT, "apple").id(id);
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 160.0, 36.0),
        &taffy,
        &mut focused,
    );

    assert!(select.handle_key_event(&mut cx, &key(KeyCode::B, Some('b'))));
    assert!(select.is_open());
    assert_eq!(select.highlighted_index(), Some(1));
    assert!(select.handle_key_event(&mut cx, &key(KeyCode::L, Some('l'))));
    assert_eq!(select.highlighted_index(), Some(2));

    select.typed_at = None;
    assert!(select.handle_key_event(&mut cx, &key(KeyCode::C, Some('c'))));
    assert_eq!(select.highlighted_index(), Some(3));
    let enter = ActionId::Standard(StandardAction::Activate);
    assert!(select.handle_action(&mut cx, &enter).is_handled());
    assert_eq!(select.selected_value(), "cherry");
}

#[test]
fn advanced_ui_select_disabled_does_not_open() {
    let id = ElementId::new();
    let mut select = Select::new("Fruit", FRUIT, "apple").id(id).disabled(true);
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 160.0, 36.0),
        &taffy,
        &mut focused,
    );

    let down = ActionId::Standard(StandardAction::MoveDown);
    assert!(!select.handle_action(&mut cx, &down).is_handled());
    assert!(!select.handle_key_event(&mut cx, &key(KeyCode::Space, Some(' '))));
    assert!(!select.is_open());
    let node = select
        .accessibility(&AccessibilityContext::default())
        .expect("select node")
        .expect("select exposes a node");
    assert!(!node.a11y_enabled());
    assert!(node.a11y_actions().is_empty());
}

#[test]
fn advanced_ui_select_accessibility_is_a_combo_box_with_its_open_list() {
    let id = ElementId::new();
    let mut select = Select::new("Fruit", FRUIT, "banana").id(id);
    let closed = select
        .accessibility(&AccessibilityContext::default())
        .expect("select node")
        .expect("select exposes a node");
    assert_eq!(closed.a11y_role(), AccessibilityRole::ComboBox);
    assert_eq!(closed.a11y_label(), Some("Fruit"));
    assert_eq!(closed.a11y_value(), Some("Banana"));
    assert_eq!(closed.a11y_actions(), &[AccessibilityAction::Activate]);
    assert!(closed.a11y_children().is_empty());

    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 160.0, 36.0),
        &taffy,
        &mut focused,
    );
    let enter = ActionId::Standard(StandardAction::Activate);
    assert!(select.handle_action(&mut cx, &enter).is_handled());
    let open = select
        .accessibility(&AccessibilityContext::default())
        .expect("select node")
        .expect("select exposes a node");
    let list = &open.a11y_children()[0];
    assert_eq!(list.a11y_role(), AccessibilityRole::Menu);
    assert_eq!(list.a11y_children().len(), FRUIT.len());
    assert_eq!(list.a11y_children()[1].a11y_selected(), Some(true));
}

#[test]
fn advanced_ui_select_skips_disabled_items() {
    let id = ElementId::new();
    let items = [
        MenuItem::new("a", "Alpha"),
        MenuItem::new("b", "Beta").disabled(true),
        MenuItem::new("c", "Gamma"),
    ];
    let mut select = Select::new("Letter", items, "a").id(id);
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 160.0, 36.0),
        &taffy,
        &mut focused,
    );

    let down = ActionId::Standard(StandardAction::MoveDown);
    assert!(select.handle_action(&mut cx, &down).is_handled());
    assert!(select.handle_action(&mut cx, &down).is_handled());
    assert_eq!(select.highlighted_index(), Some(2));

    // Direct focus on a disabled item must not activate the old highlight.
    let open = select
        .accessibility(&AccessibilityContext::default())
        .expect("select tree")
        .expect("open select");
    let disabled = open.a11y_children()[0].a11y_children()[1].a11y_id();
    cx.request_focus(Some(disabled));
    let enter = ActionId::Standard(StandardAction::Activate);
    assert!(!select.handle_action(&mut cx, &enter).is_handled());
    assert!(!select.handle_key_event(&mut cx, &key(KeyCode::Space, None)));
    assert!(select.is_open());
    assert_eq!(select.selected_value(), "a");
}

#[test]
fn advanced_ui_select_keyboard_follows_the_focused_menu_item() {
    use crate::testing::mount;

    for (keys, expected) in [
        (&[KeyCode::Escape][..], None),
        (&[KeyCode::ArrowDown, KeyCode::Enter], Some("cherry")),
        (&[KeyCode::ArrowUp, KeyCode::Enter], None),
        (&[KeyCode::End, KeyCode::Enter], Some("cherry")),
        (&[KeyCode::C, KeyCode::Enter], Some("cherry")),
        (&[KeyCode::Space], Some("banana")),
        (&[KeyCode::Enter], Some("banana")),
    ] {
        let id = ElementId::new();
        let (changes, handler) = changes();
        let mut session = mount(Size::new(320.0, 280.0), |_| {
            Select::new(
                "Fruit",
                FRUIT.map(|(value, label)| {
                    MenuItem::new(value, label).disabled(value == "blueberry")
                }),
                "apple",
            )
            .id(id)
            .on_change(handler.clone())
        })
        .expect("mount select");
        assert!(session.dispatch_key_event(&key(KeyCode::Tab, None)));
        assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
        let tree = session.accessibility_tree().expect("open select");
        let list = &tree.find(id).expect("select").a11y_children()[0];
        let banana = list.a11y_children()[1].a11y_id();
        // The row already published on opening must survive the first layout.
        session.app_context_mut().focus(banana);
        session.frame().expect("layout open menu");
        assert_eq!(session.focused_element(), Some(banana));
        let tree = session.accessibility_tree().expect("focused menu");
        assert!(tree.find(banana).expect("focused Banana").a11y_focused());
        let selected = expected.unwrap_or("apple");
        for &code in keys {
            let ch = (code == KeyCode::C).then_some('c');
            assert!(session.dispatch_key_event(&key(code, ch)), "{keys:?}");
            if !matches!(code, KeyCode::Enter | KeyCode::Space | KeyCode::Escape) {
                let tree = session.accessibility_tree().expect("after navigation");
                let focused = tree
                    .find(session.focused_element().expect("focus"))
                    .expect("item");
                assert_eq!(focused.a11y_role(), AccessibilityRole::MenuItem);
                assert_eq!(focused.a11y_value(), Some(selected), "{keys:?}");
                assert!(focused.a11y_focused());
            }
        }
        let tree = session.accessibility_tree().expect("after key");
        let node = tree.find(id).expect("select");
        assert_eq!(node.a11y_expanded(), Some(false), "{keys:?}");
        assert_eq!(session.focused_element(), Some(id), "{keys:?}");
        let label = FRUIT
            .iter()
            .find(|(value, _)| *value == selected)
            .unwrap()
            .1;
        assert_eq!(node.a11y_value(), Some(label), "{keys:?}");
        assert_eq!(*changes.borrow(), expected.as_slice(), "{keys:?}");
    }
}

#[test]
fn advanced_ui_select_focused_menu_item_rebuild_keeps_keyboard_control() {
    use crate::testing::mount;
    use std::cell::Cell;

    for (first, next, disabled) in [
        (FRUIT[0], FRUIT[1], false),
        (FRUIT[0], FRUIT[3], false),
        (FRUIT[0], ("banana", "Cherry"), false),
        (FRUIT[0], ("cherry", "Banana"), false),
        (FRUIT[0], ("banana\0", "Banana"), false),
        (FRUIT[0], ("banana", "Banana\0"), false),
        (FRUIT[0], FRUIT[1], true),
        (("apple", "Green Apple"), FRUIT[1], false),
    ] {
        let same = next == FRUIT[1] && !disabled;
        for code in [
            KeyCode::Space,
            KeyCode::Enter,
            KeyCode::Escape,
            KeyCode::End,
            KeyCode::ArrowDown,
        ] {
            let id = ElementId::new();
            let changed = Cell::new(false);
            let (changes, handler) = changes();
            let mut session = mount(Size::new(320.0, 280.0), |_| {
                let rows = if changed.get() {
                    [
                        MenuItem::from(first),
                        MenuItem::from(next).disabled(disabled),
                    ]
                } else {
                    [MenuItem::from(FRUIT[0]), MenuItem::from(FRUIT[1])]
                };
                Select::new("Fruit", rows, "apple")
                    .id(id)
                    .on_change(handler.clone())
            })
            .expect("mount select");
            session.request_focus(Some(id));
            assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
            session.frame().expect("layout open menu");
            let tree = session.accessibility_tree().expect("open select");
            let list = &tree.find(id).expect("select").a11y_children()[0];
            let banana = list.a11y_children()[1].a11y_id();
            session.request_focus(Some(banana));
            changed.set(true);
            session.app_context_mut().request_rebuild();
            session.frame().expect("rebuild select");
            let tree = session.accessibility_tree().expect("rebuilt select");
            let list = &tree.find(id).expect("select").a11y_children()[0];
            let second = &list.a11y_children()[1];
            assert_eq!(second.a11y_label(), Some(next.1));
            assert_eq!(second.a11y_value(), Some(next.0));
            assert_eq!(second.a11y_enabled(), !disabled);
            assert_eq!(second.a11y_id() == banana, same);
            assert_eq!(second.a11y_focused(), same);
            assert_eq!(
                session.focused_element(),
                Some(if same { banana } else { id })
            );

            assert!(session.dispatch_key_event(&key(code, None)), "{code:?}");
            if matches!(code, KeyCode::End | KeyCode::ArrowDown) {
                assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
            }
            let chose_second = match code {
                KeyCode::End => !disabled,
                KeyCode::Enter | KeyCode::Space => same,
                _ => false,
            };
            let tree = session.accessibility_tree().expect("after activation");
            let trigger = tree.find(id).expect("select");
            assert_eq!(
                trigger.a11y_value(),
                Some(if chose_second { next.1 } else { first.1 })
            );
            assert_eq!(trigger.a11y_expanded(), Some(false));
            assert_eq!(session.focused_element(), Some(id));
            assert_eq!(
                *changes.borrow(),
                chose_second.then_some(next.0).as_slice(),
                "{code:?}"
            );
        }
    }
}

#[test]
fn unkeyed_root_select_can_cancel_after_its_focused_item_is_replaced() {
    let changed = std::cell::Cell::new(false);
    let mut session = crate::testing::mount(Size::new(320.0, 280.0), |_| {
        let second = if changed.get() {
            ("c", "C")
        } else {
            ("b", "B")
        };
        Select::new("Letter", [("a", "A"), second], "a")
    })
    .expect("mount root select");
    assert!(session.dispatch_key_event(&key(KeyCode::Tab, None)));
    assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
    session.frame().expect("layout open list");
    let tree = session.accessibility_tree().expect("open select");
    let trigger = &tree.roots()[0];
    let b = trigger.a11y_children()[0].a11y_children()[1].a11y_id();
    session.request_focus(Some(b));

    // The first rebuild keeps the list. The second replaces it.
    session.app_context_mut().request_rebuild();
    session.frame().expect("unchanged select");
    assert_eq!(session.focused_element(), Some(b));
    changed.set(true);
    session.app_context_mut().request_rebuild();
    session.frame().expect("replace B with C");
    let tree = session.accessibility_tree().expect("rebuilt select");
    let c = &tree.roots()[0].a11y_children()[0].a11y_children()[1];
    assert_eq!(c.a11y_label(), Some("C"));
    assert_ne!(c.a11y_id(), b);

    assert!(session.dispatch_key_event(&key(KeyCode::Escape, None)));
    assert_eq!(session.focused_element(), Some(trigger.a11y_id()));
    let tree = session.accessibility_tree().expect("after Escape");
    assert_eq!(tree.roots()[0].a11y_expanded(), Some(false));
    assert_eq!(tree.roots()[0].a11y_value(), Some("A"));
}

#[test]
fn advanced_ui_select_keyboard_follows_the_focused_menu_item_until_app_focus_leaves() {
    use crate::elements::{div, input};
    let id = ElementId::new();
    let field = ElementId::new();
    let callbacks = Rc::new(RefCell::new(Vec::new()));
    let mut session = crate::testing::mount(Size::new(320.0, 320.0), |_| {
        let focus = Rc::clone(&callbacks);
        let blur = Rc::clone(&callbacks);
        div()
            .flex_col()
            .child(Select::new("Fruit", FRUIT, "apple").id(id))
            .child(
                input()
                    .id(field)
                    .accessibility_label("Notes")
                    .on_focus(move || focus.borrow_mut().push("focus"))
                    .on_blur(move || blur.borrow_mut().push("blur")),
            )
    })
    .expect("mount form");
    session.app_context_mut().focus(field);
    session.frame().expect("focus input");

    for next in [Some(field), None] {
        session.app_context_mut().focus(id);
        session.frame().expect("leave input");
        assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
        let tree = session.accessibility_tree().expect("open select");
        let banana = tree.find(id).unwrap().a11y_children()[0].a11y_children()[1].a11y_id();
        session.app_context_mut().focus(banana);
        session.frame().expect("focus menu item");
        assert_eq!(session.focused_element(), Some(banana));
        match next {
            Some(target) => session.app_context_mut().focus(target),
            None => session.app_context_mut().blur(),
        }
        session.frame().expect("leave list");
        assert_eq!(session.focused_element(), next);
        let tree = session.accessibility_tree().expect("after blur");
        let trigger = tree.find(id).expect("select");
        assert_eq!(trigger.a11y_expanded(), Some(false));
        assert_eq!(trigger.a11y_value(), Some("Apple"));
    }
    assert_eq!(*callbacks.borrow(), ["focus", "blur", "focus", "blur"]);
}

#[test]
fn disabling_a_select_drops_trigger_focus() {
    let disabled = std::cell::Cell::new(false);
    let mut session = crate::testing::mount(Size::new(320.0, 280.0), |_| {
        Select::new("Fruit", FRUIT, "apple").disabled(disabled.get())
    })
    .unwrap();
    assert!(session.dispatch_key_event(&key(KeyCode::Tab, None)));
    let trigger = session.focused_element().unwrap();
    for value in [true, false] {
        disabled.set(value);
        session.app_context_mut().request_rebuild();
        session.frame().unwrap();
        let tree = session.accessibility_tree().unwrap();
        let select = tree.find(trigger).unwrap();
        assert_eq!(select.a11y_enabled(), !value);
        assert!(!select.a11y_focused());
        assert_eq!(session.focused_element(), None);
    }
    assert!(!session.dispatch_key_event(&key(KeyCode::Enter, None)));
    assert_eq!(
        session
            .accessibility_tree()
            .unwrap()
            .find(trigger)
            .unwrap()
            .a11y_expanded(),
        Some(false)
    );
}

#[test]
fn escape_closes_the_upper_popover_before_a_select_with_a_focused_item() {
    use crate::advanced_ui::{Button, Popover};
    use crate::elements::div;

    let fruit = ElementId::named("fruit");
    let help = ElementId::named("help");
    let mut session = crate::testing::mount(Size::new(320., 300.), |_| {
        div()
            .flex_col()
            .child(Select::new("Fruit", FRUIT, "apple").id(fruit))
            .child(
                Popover::new("Help", Button::new("Open"), Button::new("Details"))
                    .id(help)
                    .open(true),
            )
    })
    .unwrap();
    session.request_focus(Some(fruit));
    assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
    session.frame().unwrap();
    let tree = session.accessibility_tree().unwrap();
    let row = tree.find(fruit).unwrap().a11y_children()[0].a11y_children()[1].a11y_id();
    session.request_focus(Some(row));
    let owners = |scene: &crate::renderer::Scene| {
        scene.overlays().iter().map(|o| o.owner).collect::<Vec<_>>()
    };
    assert_eq!(owners(session.scene()), [fruit, help]);
    assert!(session.dispatch_key_event(&key(KeyCode::Escape, None)));
    assert_eq!(
        owners(session.scene()),
        [fruit],
        "Escape closed the wrong overlay"
    );
    assert!(session.dispatch_key_event(&key(KeyCode::Escape, None)));
    assert!(session.scene().overlays().is_empty());
    assert_eq!(session.focused_element(), Some(fruit));
}

#[test]
fn escape_follows_popovers_added_or_removed_in_the_dispatch_frame() {
    use crate::advanced_ui::{Button, Popover};
    use crate::elements::div;
    use std::cell::Cell;

    for before in [true, false] {
        let open = Cell::new(before);
        let fruit = ElementId::named("fruit");
        let help = ElementId::named("help");
        let mut session = crate::testing::mount(Size::new(320., 300.), |_| {
            div()
                .flex_col()
                .child(Select::new("Fruit", FRUIT, "apple").id(fruit))
                .child(
                    Popover::new("Help", Button::new("Open"), Button::new("Details"))
                        .id(help)
                        .open(open.get()),
                )
        })
        .unwrap();
        session.request_focus(Some(fruit));
        assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
        session.frame().unwrap();
        assert_eq!(session.scene().overlays().len(), 1 + usize::from(before));
        open.set(!before);
        session.app_context_mut().request_rebuild();
        let handled = session.dispatch_key_event(&key(KeyCode::Escape, None));
        let owners: Vec<_> = session.scene().overlays().iter().map(|o| o.owner).collect();
        let expected: Vec<_> = (!before).then_some(fruit).into_iter().collect();
        assert_eq!(owners, expected, "stale Escape target after open={before}");
        assert!(handled);
    }
}

#[test]
fn select_does_not_activate_a_replacement_at_the_focused_row() {
    use crate::elements::div;
    use crate::testing::mount;
    use std::cell::Cell;

    for code in [KeyCode::Space, KeyCode::Enter] {
        let id = ElementId::key(&("fruit", 1));
        let (changes, handler) = changes();
        let replace = Cell::new(false);
        let mut session = mount(Size::new(320.0, 280.0), |_| {
            let second = if replace.get() { FRUIT[3] } else { FRUIT[1] };
            let fruit = Select::new("Fruit", [FRUIT[0], second], "apple")
                .id(id)
                .on_change(handler.clone());
            // The keyed select moves while its second command is replaced.
            let other = Select::new("Other", FRUIT, "apple").id("other");
            let root = div().flex_col();
            if replace.get() {
                root.child(other).child(fruit)
            } else {
                root.child(fruit).child(other)
            }
        })
        .expect("mount select");
        session.request_focus(Some(id));
        assert!(session.dispatch_key_event(&key(KeyCode::Enter, None)));
        session.frame().unwrap();
        let tree = session.accessibility_tree().unwrap();
        let list = &tree.find(id).unwrap().a11y_children()[0];
        session.request_focus(Some(list.a11y_children()[1].a11y_id()));

        replace.set(true);
        session.app_context_mut().request_rebuild();
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(id));
        assert!(session.dispatch_key_event(&key(code, None)));
        assert!(changes.borrow().is_empty(), "{code:?}");
        assert_eq!(session.focused_element(), Some(id));

        assert!(session.dispatch_key_event(&key(KeyCode::End, None)));
        assert!(session.dispatch_key_event(&key(code, None)));
        assert_eq!(*changes.borrow(), ["cherry"]);
    }
}
