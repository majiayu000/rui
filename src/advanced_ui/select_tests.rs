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
        session.frame().expect("layout open menu");
        let tree = session.accessibility_tree().expect("open select");
        let list = &tree.find(id).expect("select").a11y_children()[0];
        let banana = list.a11y_children()[1].a11y_id();
        session.request_focus(Some(banana));
        assert_eq!(session.focused_element(), Some(banana));
        for &code in keys {
            let ch = (code == KeyCode::C).then_some('c');
            assert!(session.dispatch_key_event(&key(code, ch)), "{keys:?}");
        }
        let tree = session.accessibility_tree().expect("after key");
        let node = tree.find(id).expect("select");
        assert_eq!(node.a11y_expanded(), Some(false), "{keys:?}");
        assert_eq!(session.focused_element(), Some(id), "{keys:?}");
        let selected = expected.unwrap_or("apple");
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
fn select_does_not_activate_a_replacement_at_the_focused_row() {
    use crate::testing::mount;
    use std::cell::Cell;

    for code in [KeyCode::Space, KeyCode::Enter] {
        let id = ElementId::new();
        let (changes, handler) = changes();
        let replace = Cell::new(false);
        let mut session = mount(Size::new(320.0, 280.0), |_| {
            let second = if replace.get() { FRUIT[3] } else { FRUIT[1] };
            Select::new("Fruit", [FRUIT[0], second], "apple")
                .id(id)
                .on_change(handler.clone())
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
        assert!(session.dispatch_key_event(&key(code, None)));
        assert!(changes.borrow().is_empty(), "{code:?}");
        assert_eq!(session.focused_element(), Some(id));

        assert!(session.dispatch_key_event(&key(KeyCode::End, None)));
        assert!(session.dispatch_key_event(&key(code, None)));
        assert_eq!(*changes.borrow(), ["cherry"]);
    }
}
