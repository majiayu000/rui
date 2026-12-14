use super::*;
use crate::advanced_ui::tokens::ThemeDensity;
use crate::core::event::{Modifiers, MouseButton};
use crate::core::geometry::Size;
use std::cell::RefCell;
use std::rc::Rc;
use taffy::TaffyTree;

fn pointer(kind: PointerEventKind, x: f32, y: f32) -> PointerEvent {
    PointerEvent {
        kind,
        position: Point::new(x, y),
        button: Some(MouseButton::Left),
    }
}

fn event_context<'a>(
    taffy: &'a TaffyTree<ElementId>,
    focused: &'a mut Option<ElementId>,
) -> EventContext<'a> {
    EventContext::new(Bounds::from_xywh(0.0, 0.0, 180.0, 120.0), taffy, focused)
}

#[test]
fn advanced_ui_menu_selects_item_from_pointer_release() {
    let selected = Rc::new(RefCell::new(Vec::<String>::new()));
    let selected_ref = Rc::clone(&selected);
    let mut menu = Menu::new("File", [("new", "New"), ("open", "Open")])
        .on_select(move |value| selected_ref.borrow_mut().push(value.to_string()));
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = None;
    let mut cx = event_context(&taffy, &mut focused);

    assert!(menu.handle_pointer_event(&mut cx, &pointer(PointerEventKind::Down, 12.0, 48.0)));
    assert!(menu.handle_pointer_event(&mut cx, &pointer(PointerEventKind::Up, 12.0, 48.0)));

    assert_eq!(menu.selected_value(), Some("open"));
    assert_eq!(&*selected.borrow(), &["open".to_string()]);
    let announcements = cx.take_accessibility_announcements();
    assert!(
        announcements
            .iter()
            .any(|announcement| announcement.message() == "Open selected")
    );
}

#[test]
fn advanced_ui_menu_pointer_down_focuses_menu_for_keyboard_navigation() {
    let id = ElementId::new();
    let mut menu = Menu::new("File", [("new", "New"), ("open", "Open")]).id(id);
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = None;
    let mut cx = event_context(&taffy, &mut focused);

    assert!(menu.handle_pointer_event(&mut cx, &pointer(PointerEventKind::Down, 12.0, 12.0)));
    assert_eq!(cx.focused_id(), Some(id));
    assert!(menu.handle_key_event(
        &mut cx,
        &KeyEvent::new(KeyCode::ArrowDown, Modifiers::none()),
    ));
    assert!(menu.handle_key_event(&mut cx, &KeyEvent::new(KeyCode::Enter, Modifiers::none())));

    assert_eq!(menu.selected_value(), Some("new"));
}

#[test]
fn advanced_ui_menu_skips_disabled_items_for_pointer_and_keyboard() {
    let id = ElementId::new();
    let mut menu = Menu::new(
        "File",
        [
            MenuItem::new("new", "New").disabled(true),
            MenuItem::new("open", "Open"),
        ],
    )
    .id(id);
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(id);
    let mut cx = event_context(&taffy, &mut focused);

    assert!(menu.handle_pointer_event(&mut cx, &pointer(PointerEventKind::Down, 12.0, 12.0)));
    assert!(menu.selected_value().is_none());
    assert!(menu.handle_key_event(
        &mut cx,
        &KeyEvent::new(KeyCode::ArrowDown, Modifiers::none())
    ));
    assert_eq!(menu.hovered_index(), Some(1));
    assert!(menu.handle_key_event(&mut cx, &KeyEvent::new(KeyCode::Enter, Modifiers::none())));
    assert_eq!(menu.selected_value(), Some("open"));
}

#[test]
fn advanced_ui_menu_disabled_or_read_only_blocks_activation() {
    for mut menu in [
        Menu::new("File", [("new", "New")]).disabled(true),
        Menu::new("File", [("new", "New")]).read_only(true),
    ] {
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut cx = event_context(&taffy, &mut focused);

        assert!(
            menu.handle_pointer_event(&mut cx, &pointer(PointerEventKind::Down, 12.0, 12.0),)
        );
        assert!(!menu.handle_key_event(
            &mut cx,
            &KeyEvent::new(KeyCode::ArrowDown, Modifiers::none()),
        ));
        assert!(menu.selected_value().is_none());
    }
}

#[test]
fn advanced_ui_menu_accessibility_exposes_item_tree() {
    let id = ElementId::from(700);
    let menu = Menu::new("File", [("new", "New"), ("open", "Open")])
        .id(id)
        .selected("open");

    let nodes = menu
        .accessibility_nodes(&AccessibilityContext::new(Some(id)))
        .expect("menu accessibility should build");

    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].a11y_role(), AccessibilityRole::Menu);
    assert_eq!(nodes[0].a11y_label(), Some("File"));
    assert_eq!(nodes[0].a11y_value(), Some("open"));
    assert!(nodes[0].a11y_focused());
    assert_eq!(nodes[0].a11y_children().len(), 2);
    assert_eq!(
        nodes[0].a11y_children()[1].a11y_role(),
        AccessibilityRole::MenuItem
    );
    assert_eq!(nodes[0].a11y_children()[1].a11y_selected(), Some(true));
}

#[test]
fn advanced_ui_menu_lays_out_from_item_count() {
    let mut menu = Menu::new("File", [("new", "New"), ("open", "Open")]);
    let mut taffy = TaffyTree::<ElementId>::new();
    let mut layout_cx = LayoutContext::new(&mut taffy, Size::new(240.0, 160.0));
    let node = menu.layout(&mut layout_cx);
    taffy
        .compute_layout(
            node,
            taffy::Size {
                width: AvailableSpace::Definite(240.0),
                height: AvailableSpace::Definite(160.0),
            },
        )
        .expect("menu layout should compute");
    let layout = taffy.layout(node).expect("menu layout should be available");

    assert!(layout.size.width >= MENU_MIN_WIDTH);
    assert_eq!(layout.size.height, 84.0);
}

#[test]
fn advanced_ui_menu_theme_density_changes_layout_tokens() {
    let theme = Theme::light().with_density(ThemeDensity { scale: 1.5 });
    let mut menu = Menu::new("File", [("new", "New"), ("open", "Open")]).theme(theme);
    let mut taffy = TaffyTree::<ElementId>::new();
    let mut layout_cx = LayoutContext::new(&mut taffy, Size::new(240.0, 180.0));
    let node = menu.layout(&mut layout_cx);
    taffy
        .compute_layout(
            node,
            taffy::Size {
                width: AvailableSpace::Definite(240.0),
                height: AvailableSpace::Definite(180.0),
            },
        )
        .expect("menu layout should compute");
    let layout = taffy.layout(node).expect("menu layout should be available");

    assert_eq!(layout.size.height, 120.0);
}

#[test]
#[should_panic(expected = "menu requires at least one item")]
fn advanced_ui_menu_rejects_empty_items() {
    drop(Menu::new("File", Vec::<MenuItem>::new()));
}
