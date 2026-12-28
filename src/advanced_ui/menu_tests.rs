use super::*;
use crate::advanced_ui::tokens::ThemeDensity;
use crate::core::color::Rgba;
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

        assert!(menu.handle_pointer_event(&mut cx, &pointer(PointerEventKind::Down, 12.0, 12.0),));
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

#[test]
fn focused_menu_item_navigation_and_activation_agree() {
    use crate::testing::mount;

    let items = [("a", "A"), ("b", "B"), ("c", "C")];
    for (navigation, target) in [
        (None, 0),
        (Some(KeyCode::ArrowDown), 1),
        (Some(KeyCode::ArrowUp), 2),
        (Some(KeyCode::End), 2),
    ] {
        for activate in [KeyCode::Enter, KeyCode::Space] {
            let id = ElementId::new();
            let mut session = mount(Size::new(320.0, 280.0), |_| Menu::new("File", items).id(id))
                .expect("mount menu");
            let tree = session.accessibility_tree().expect("menu tree");
            let rows = tree.find(id).expect("menu").a11y_children();
            session.request_focus(Some(rows[0].a11y_id()));
            if let Some(code) = navigation {
                assert!(session.dispatch_key_event(&KeyEvent::new(code, Modifiers::none())));
            }
            assert_eq!(session.focused_element(), Some(rows[target].a11y_id()));
            assert!(session.dispatch_key_event(&KeyEvent::new(activate, Modifiers::none())));
            let tree = session.accessibility_tree().expect("after activation");
            assert_eq!(
                tree.find(id).expect("menu").a11y_value(),
                Some(items[target].0)
            );
        }
    }
}

#[test]
fn focused_menu_item_rebuild_keeps_keyboard_control() {
    use crate::testing::mount;
    use std::cell::Cell;

    let a = MenuItem::new("a", "A");
    let b = MenuItem::new("b", "B");
    let c = MenuItem::new("c", "C");
    for (rows, keep, first, last) in [
        (vec![a.clone(), b.clone()], true, "a", "b"),
        (vec![c.clone(), b.clone()], true, "c", "b"),
        (vec![a.clone(), c], false, "a", "c"),
        (
            vec![a.clone(), MenuItem::new("b\0", "B")],
            false,
            "a",
            "b\0",
        ),
        (vec![a.clone(), b.clone().disabled(true)], false, "a", "a"),
        (vec![b.clone(), a.clone()], false, "b", "a"),
        (vec![a.clone()], false, "a", "a"),
    ] {
        for (code, expected) in [(KeyCode::End, last), (KeyCode::ArrowDown, first)] {
            let id = ElementId::new();
            let changed = Cell::new(false);
            let mut session = mount(Size::new(320.0, 280.0), |_| {
                let items = if changed.get() {
                    rows.clone()
                } else {
                    vec![a.clone(), b.clone()]
                };
                Menu::new("File", items).id(id)
            })
            .expect("mount menu");
            let tree = session.accessibility_tree().expect("menu tree");
            let focused = tree.find(id).expect("menu").a11y_children()[1].a11y_id();
            session.request_focus(Some(focused));
            changed.set(true);
            session.app_context_mut().request_rebuild();
            session.frame().expect("rebuild menu");
            assert_eq!(
                session.focused_element(),
                Some(if keep { focused } else { id })
            );

            let enter = KeyEvent::new(KeyCode::Enter, Modifiers::none());
            if !keep {
                assert!(!session.dispatch_key_event(&enter));
            }
            assert!(session.dispatch_key_event(&KeyEvent::new(code, Modifiers::none())));
            assert!(session.dispatch_key_event(&enter));
            let tree = session.accessibility_tree().expect("after activation");
            assert_eq!(tree.find(id).expect("menu").a11y_value(), Some(expected));
        }
    }
}

#[test]
fn unkeyed_root_menu_keeps_the_focused_command_on_an_unchanged_rebuild() {
    let mut session = crate::testing::mount(Size::new(320.0, 280.0), |_| {
        Menu::new("File", [("a", "A"), ("b", "B")])
    })
    .expect("mount root menu");
    let tree = session.accessibility_tree().expect("menu");
    let menu = &tree.roots()[0];
    let b = menu.a11y_children()[1].a11y_id();
    session.request_focus(Some(b));
    session.app_context_mut().request_rebuild();
    session.frame().expect("unchanged menu");

    assert_eq!(session.focused_element(), Some(b));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));
    let tree = session.accessibility_tree().expect("after Enter");
    assert_eq!(tree.roots()[0].a11y_id(), menu.a11y_id());
    assert_eq!(tree.roots()[0].a11y_value(), Some("b"));
}

#[test]
fn disabling_a_menu_clears_row_focus_before_commands_are_enabled_again() {
    for explicit in [false, true] {
        let disabled = std::cell::Cell::new(false);
        let mut session = crate::testing::mount(Size::new(320.0, 280.0), |_| {
            let menu = Menu::new("File", [("a", "A"), ("b", "B")]).disabled(disabled.get());
            if explicit { menu.id("file") } else { menu }
        })
        .expect("mount");
        let tree = session.accessibility_tree().unwrap();
        let command = tree.roots()[0].a11y_children()[1].a11y_id();
        session.app_context_mut().focus(command);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(command));
        for value in [true, false] {
            disabled.set(value);
            session.app_context_mut().request_rebuild();
            session.frame().unwrap();
            let tree = session.accessibility_tree().unwrap();
            let row = tree.find(command).unwrap();
            assert_eq!(row.a11y_enabled(), !value);
            assert!(!row.a11y_focused());
            assert_eq!(session.focused_element(), None);
        }
        assert!(!session.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));
        let tree = session.accessibility_tree().unwrap();
        assert_eq!(tree.roots()[0].a11y_value(), None);
    }
}

#[test]
fn escape_closes_the_popover_before_clearing_a_focused_menu_highlight() {
    use crate::advanced_ui::{Button, Popover};
    use crate::elements::list;

    let node = RefCell::new(None);
    let mut session = crate::testing::mount(Size::new(320., 260.), |_| {
        let file = Menu::new("File", [("a", "A"), ("b", "B")]).id("file");
        *node.borrow_mut() = file
            .accessibility(&AccessibilityContext::default())
            .unwrap();
        list().no_marker().item(file).item(
            Popover::new("Help", Button::new("Open"), Button::new("Details"))
                .id("help")
                .open(true),
        )
    })
    .unwrap();
    let node = node.take().unwrap();
    session.request_focus(Some(node.a11y_children()[0].a11y_id()));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::End, Modifiers::none())));
    assert_eq!(
        session.focused_element(),
        Some(node.a11y_children()[1].a11y_id())
    );
    assert_eq!(session.scene().overlays().len(), 1);

    let escape = KeyEvent::new(KeyCode::Escape, Modifiers::none());
    assert!(session.dispatch_key_event(&escape));
    assert!(session.scene().overlays().is_empty());
    assert!(
        session.dispatch_key_event(&escape),
        "the menu still had its highlight"
    );
    assert!(!session.dispatch_key_event(&escape));
}

#[test]
fn menu_yields_both_cancel_and_raw_escape_to_another_overlay() {
    use crate::renderer::Overlay;
    let mut menu = Menu::new("File", [("a", "A"), ("b", "B")]).id("file");
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = Some(menu.item_ids[0]);
    let mut cx = event_context(&taffy, &mut focused);
    let escape = KeyEvent::new(KeyCode::Escape, Modifiers::none());
    let cancel = ActionId::Standard(StandardAction::Cancel);
    assert!(menu.handle_key_event(&mut cx, &KeyEvent::new(KeyCode::End, Modifiers::none())));
    cx.set_overlays(Some(Rc::from([Overlay::popup(
        ElementId::named("help"),
        cx.bounds(),
    )])));
    assert!(!menu.handle_key_event(&mut cx, &escape));
    assert!(!menu.handle_action(&mut cx, &cancel).is_handled());
    assert_eq!(menu.hovered_index(), Some(1));
    cx.set_overlays(None);
    assert!(menu.handle_action(&mut cx, &cancel).is_handled());
    assert_eq!(menu.hovered_index(), None);
}

fn row_quads(primitives: &[Primitive], row: &AccessibilityNode) -> Vec<(Rgba, Rgba, Edges)> {
    let rect = row.a11y_bounds().unwrap();
    primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::Quad {
                bounds,
                background,
                border_color,
                border_widths,
                ..
            } if *bounds == rect => Some((*background, *border_color, *border_widths)),
            _ => None,
        })
        .collect()
}

#[test]
fn menu_row_ring_follows_direct_focus_without_replacing_hover_or_selection() {
    let id = ElementId::named("file");
    let theme = Theme::light();
    let mut session = crate::testing::mount(Size::new(240., 200.), |_| {
        Menu::new(
            "File",
            [
                MenuItem::new("a", "Archive"),
                MenuItem::new("b", "Bookmark"),
                MenuItem::new("c", "Copy").disabled(true),
            ],
        )
        .id(id)
        .selected("a")
        .theme(theme)
    })
    .unwrap();
    let tree = session.accessibility_tree().unwrap();
    let rows = tree.find(id).unwrap().a11y_children();
    let ring = theme.state.focus_ring.to_rgba();
    let hover = theme.state.hover_surface.to_rgba();
    let selected = theme
        .colors
        .primary
        .rest
        .background
        .with_alpha(0.14)
        .to_rgba();
    session.app_context_mut().focus(id);
    session.frame().unwrap();
    session.pointer_move(rows[1].a11y_bounds().unwrap().center());
    for (row, fill) in [(&rows[0], selected), (&rows[1], hover)] {
        assert_eq!(
            row_quads(session.primitives(), row),
            [(fill, Rgba::TRANSPARENT, Edges::ZERO)]
        );
    }

    // The existing fill and focus border share a single quad.
    for (row, fill) in [(&rows[0], selected), (&rows[1], hover)] {
        session.app_context_mut().focus(row.a11y_id());
        session.frame().unwrap();
        assert_eq!(
            row_quads(session.primitives(), row),
            [(fill, ring, Edges::all(2.0))]
        );
    }
    session.request_focus(Some(rows[2].a11y_id()));
    session.frame().unwrap();
    assert!(row_quads(session.primitives(), &rows[2]).is_empty());
}

#[test]
fn menu_row_ring_marks_the_command_enter_will_run_in_a_select() {
    use crate::advanced_ui::Select;
    let theme = Theme::high_contrast();
    let mut session = crate::testing::mount(Size::new(240., 200.), |_| {
        Select::new("File", [("a", "Archive"), ("b", "Bookmark")], "a").theme(theme)
    })
    .unwrap();
    let enter = KeyEvent::new(KeyCode::Enter, Modifiers::none());
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Tab, Modifiers::none())));
    assert!(session.dispatch_key_event(&enter));
    session.frame().unwrap();
    let tree = session.accessibility_tree().unwrap();
    let rows = tree.roots()[0].a11y_children()[0].a11y_children();
    session.app_context_mut().focus(rows[1].a11y_id());
    session.frame().unwrap();
    session.pointer_move(rows[0].a11y_bounds().unwrap().center());
    assert_eq!(
        row_quads(session.primitives(), &rows[1]),
        [(
            Rgba::TRANSPARENT,
            theme.state.focus_ring.to_rgba(),
            Edges::all(2.0)
        )]
    );
    assert!(session.dispatch_key_event(&enter));
    let tree = session.accessibility_tree().unwrap();
    assert_eq!(tree.roots()[0].a11y_value(), Some("Bookmark"));
}
