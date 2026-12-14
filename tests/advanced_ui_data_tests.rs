use rui::advanced_ui::{
    DataList, DataListItem, DataTableCell, DataTableRow, DataTree, DataTreeItem, Theme,
    ThemeDensity, data_list, data_table_row, data_tree,
};
use rui::core::event::MouseButton;
use rui::elements::Element;
use rui::elements::element::{
    EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind,
};
use rui::renderer::{Primitive, Scene};
use rui::{Bounds, ElementId, Size};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use taffy::prelude::{AvailableSpace, TaffyTree};

fn data_pointer(kind: PointerEventKind, x: f32, y: f32) -> PointerEvent {
    PointerEvent {
        kind,
        position: rui::Point::new(x, y),
        button: Some(MouseButton::Left),
    }
}

fn painted_data_primitives(mut root: impl Element, viewport: Size) -> Vec<Primitive> {
    let mut taffy = TaffyTree::<ElementId>::new();
    let mut layout_cx = LayoutContext::new(&mut taffy, viewport);
    let root_node = root.layout(&mut layout_cx);
    taffy
        .compute_layout(
            root_node,
            taffy::Size {
                width: AvailableSpace::Definite(viewport.width),
                height: AvailableSpace::Definite(viewport.height),
            },
        )
        .expect("advanced data layout should compute");

    let layout = taffy.layout(root_node).expect("root layout should exist");
    let mut scene = Scene::new();
    let mut paint_cx = PaintContext::new(
        &mut scene,
        Bounds::from_xywh(
            layout.location.x,
            layout.location.y,
            layout.size.width,
            layout.size.height,
        ),
        &taffy,
    );
    root.paint(&mut paint_cx);
    scene.primitives().to_vec()
}

fn data_layout_size(mut root: impl Element, viewport: Size) -> Size {
    let mut taffy = TaffyTree::<ElementId>::new();
    let mut layout_cx = LayoutContext::new(&mut taffy, viewport);
    let root_node = root.layout(&mut layout_cx);
    taffy
        .compute_layout(
            root_node,
            taffy::Size {
                width: AvailableSpace::Definite(viewport.width),
                height: AvailableSpace::Definite(viewport.height),
            },
        )
        .expect("advanced data layout should compute");

    let layout = taffy.layout(root_node).expect("root layout should exist");
    Size::new(layout.size.width, layout.size.height)
}

fn text_contents(primitives: &[Primitive]) -> Vec<&str> {
    primitives
        .iter()
        .filter_map(|primitive| match primitive {
            Primitive::Text { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect()
}

fn primitive_bounds(primitive: &Primitive) -> Option<Bounds> {
    match primitive {
        Primitive::Quad { bounds, .. } | Primitive::Text { bounds, .. } => Some(*bounds),
        _ => None,
    }
}

#[test]
fn advanced_ui_data_theme_density_changes_layout_tokens() {
    let theme = Theme::light().with_density(ThemeDensity { scale: 1.5 });

    let list_size = data_layout_size(
        DataList::new([("open", "Open"), ("done", "Done")]).theme(theme),
        Size::new(260.0, 140.0),
    );
    assert_eq!(list_size.height, 108.0);

    let tree_size = data_layout_size(
        DataTree::new([
            DataTreeItem::new("src", "src").child(DataTreeItem::new("advanced", "advanced_ui"))
        ])
        .theme(theme),
        Size::new(260.0, 140.0),
    );
    assert_eq!(tree_size.height, 108.0);

    let row_size = data_layout_size(
        DataTableRow::new(["Name", "Status"]).theme(theme),
        Size::new(260.0, 100.0),
    );
    assert_eq!(row_size.height, 54.0);
}

#[test]
fn advanced_ui_data_list_paints_rows_and_static_details() {
    let primitives = painted_data_primitives(
        data_list([
            ("changed", "Changed files", "from git status"),
            ("tests", "Validation tests", "from local test inventory"),
        ])
        .accessibility_label("Repository summary")
        .selected("tests")
        .w(260.0)
        .row_height(32.0),
        Size::new(260.0, 64.0),
    );

    let text = text_contents(&primitives);
    assert!(text.contains(&"Changed files"));
    assert!(text.contains(&"Validation tests"));
    assert!(text.contains(&"from local test inventory"));
}

#[test]
fn advanced_ui_data_list_selects_enabled_item_only() {
    let selected = Rc::new(RefCell::new(Vec::<String>::new()));
    let selected_ref = Rc::clone(&selected);
    let mut list = DataList::new([
        DataListItem::new("open", "Open"),
        DataListItem::new("done", "Done"),
    ])
    .on_select(move |value| selected_ref.borrow_mut().push(value.to_string()));
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = None;
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 200.0, 72.0),
        &taffy,
        &mut focused,
    );

    assert!(list.handle_pointer_event(&mut cx, &data_pointer(PointerEventKind::Down, 10.0, 44.0)));
    assert!(list.handle_pointer_event(&mut cx, &data_pointer(PointerEventKind::Up, 10.0, 44.0)));
    assert_eq!(list.selected_value(), Some("done"));
    assert_eq!(&*selected.borrow(), &["done".to_string()]);

    let mut disabled = DataList::new([DataListItem::new("blocked", "Blocked").disabled(true)]);
    assert!(
        !disabled.handle_pointer_event(&mut cx, &data_pointer(PointerEventKind::Down, 10.0, 10.0))
    );
    assert_eq!(disabled.selected_value(), None);
}

#[test]
#[should_panic(expected = "data list item values must be unique")]
fn advanced_ui_data_list_rejects_duplicate_values() {
    drop(DataList::new([
        DataListItem::new("same", "First"),
        DataListItem::new("same", "Second"),
    ]));
}

#[test]
fn advanced_ui_data_tree_uses_expanded_visible_rows() {
    let tree = data_tree([
        DataTreeItem::new("src", "src")
            .child(DataTreeItem::new("advanced", "advanced_ui"))
            .expanded(true),
        DataTreeItem::new("tests", "tests")
            .child(DataTreeItem::new("hidden", "hidden child"))
            .expanded(false),
    ])
    .accessibility_label("Project tree")
    .w(240.0)
    .row_height(30.0);

    assert_eq!(tree.visible_item_count(), 3);
    let primitives = painted_data_primitives(tree, Size::new(240.0, 90.0));
    let text = text_contents(&primitives);
    assert!(text.contains(&"src"));
    assert!(text.contains(&"advanced_ui"));
    assert!(text.contains(&"tests"));
    assert!(!text.contains(&"hidden child"));
}

fn expandable_tree(expanded: bool) -> DataTree {
    data_tree([DataTreeItem::new("root", "Root")
        .expanded(expanded)
        .child(DataTreeItem::new("leaf", "Leaf").id(ElementId::named("leaf")))])
    .id(ElementId::named("tree"))
    .accessibility_label("Files")
    .selected("root")
    .row_height(32.0)
    .w(240.0)
}

#[test]
fn tree_reflows_on_disclosure_release_without_a_toggle_handler() {
    let mut session =
        rui::testing::mount(Size::new(240.0, 160.0), |_| expandable_tree(false)).expect("mount");
    let marker = rui::Point::new(8.0, 16.0);
    assert_eq!(session.root_bounds().height(), 32.0);
    session.pointer_down(marker);
    session.pointer_up(marker);

    // Inspect this frame: another input would already have run layout again.
    assert_eq!(session.root_bounds().height(), 64.0);
    assert!(text_contents(session.primitives()).contains(&"Leaf"));
    assert_eq!(
        session.scene().hit_test(rui::Point::new(20.0, 48.0)),
        Some(ElementId::named("leaf"))
    );
}

#[test]
fn tree_reflows_siblings_on_keyboard_collapse_and_expansion() {
    use rui::core::event::{KeyCode, KeyEvent, Modifiers};
    use rui::elements::{canvas, div};

    let footer = ElementId::named("footer");
    let mut session = rui::testing::mount(Size::new(240.0, 160.0), |_| {
        div().flex_col().child(expandable_tree(true)).child(
            canvas(|_, _| {})
                .id(footer)
                .w(240.0)
                .h(32.0)
                .on_pointer(|_| {}),
        )
    })
    .expect("mount");
    session.request_focus(Some(ElementId::named("tree")));
    let second_row = rui::Point::new(20.0, 48.0);
    assert_eq!(
        session.scene().hit_test(second_row),
        Some(ElementId::named("leaf"))
    );
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::ArrowLeft, Modifiers::none())));
    assert_eq!(session.scene().hit_test(second_row), Some(footer));
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::ArrowRight, Modifiers::none())));
    assert_eq!(
        session.scene().hit_test(second_row),
        Some(ElementId::named("leaf"))
    );
}

#[test]
fn tree_rebuild_does_not_transfer_a_press_to_another_visible_row() {
    for explicit in [false, true] {
        for start_open in [false, true] {
            let open = Cell::new(start_open);
            let picked = Rc::new(Cell::new(None));
            let mut session = rui::testing::mount(Size::new(240.0, 160.0), |_| {
                let row = |value: &str| {
                    let item = DataTreeItem::new(value, "Notes");
                    if explicit {
                        item.id(ElementId::named(value))
                    } else {
                        item
                    }
                };
                let picked = Rc::clone(&picked);
                let folder = DataTreeItem::new("folder", "Folder")
                    .expanded(open.get())
                    .child(row("child"));
                let tree = data_tree([DataTreeItem::new("root", "Root")
                    .child(folder)
                    .child(row("sibling"))])
                .accessibility_label("Files")
                .row_height(32.0)
                .on_select(move |value| picked.set(Some(value.to_owned())));
                if explicit {
                    tree.id(ElementId::named("tree"))
                } else {
                    tree
                }
            })
            .expect("mount");

            // The third visible row changes identity, but not its label.
            let point = rui::Point::new(140.0, 80.0);
            assert!(session.pointer_down(point));
            open.set(!start_open);
            session.app_context_mut().request_rebuild();
            session.frame().expect("rebuild");
            session.pointer_up(point);
            assert_eq!(picked.take(), None);
            session.pointer_move(point);
            assert!(session.pointer_down(point));
            session.pointer_up(point);
            let expected = if start_open { "sibling" } else { "child" };
            assert_eq!(picked.take().as_deref(), Some(expected));
        }
    }
}

#[test]
fn tree_keyboard_toggle_cancels_shifted_presses_but_keeps_earlier_rows() {
    use rui::core::event::{KeyCode, KeyEvent, Modifiers};

    for (key, expanded) in [(KeyCode::ArrowLeft, true), (KeyCode::ArrowRight, false)] {
        for (y, expected) in [(16.0, Some("first")), (80.0, None)] {
            let picked = Rc::new(Cell::new(None));
            let toggled = Rc::new(Cell::new(None));
            let mut session = rui::testing::mount(Size::new(240.0, 160.0), |_| {
                let picked = Rc::clone(&picked);
                let toggled = Rc::clone(&toggled);
                data_tree([
                    DataTreeItem::new("first", "First"),
                    DataTreeItem::new("folder", "Folder")
                        .expanded(expanded)
                        .child(DataTreeItem::new("child", "Child")),
                    DataTreeItem::new("last", "Last"),
                ])
                .accessibility_label("Files")
                .row_height(32.0)
                .selected("folder")
                .on_toggle(move |_, open| toggled.set(Some(open)))
                .on_select(move |value| picked.set(Some(value.to_owned())))
            })
            .expect("mount");
            let point = rui::Point::new(140.0, y);
            assert!(session.pointer_down(point));
            assert!(session.dispatch_key_event(&KeyEvent::new(key, Modifiers::none())));
            assert_eq!(toggled.take(), Some(!expanded));
            session.pointer_up(point);
            assert_eq!(picked.take().as_deref(), expected);
            assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::End, Modifiers::none())));
            assert_eq!(picked.take().as_deref(), Some("last"));
        }
    }
}

#[test]
fn tree_rebuild_only_keeps_a_press_for_the_same_enabled_item() {
    for change in ["sibling", "id", "value", "label", "disabled", "read_only"] {
        let changed = Cell::new(false);
        let picked = Rc::new(Cell::new(None));
        let mut session = rui::testing::mount(Size::new(240.0, 128.0), |_| {
            let edit = |kind| changed.get() && change == kind;
            let value = if edit("value") { "new" } else { "target" };
            let label = if edit("label") { "Changed" } else { "Notes" };
            let id = if edit("id") { "other" } else { "target" };
            let picked = Rc::clone(&picked);
            data_tree([
                DataTreeItem::new("group", "Group")
                    .child(DataTreeItem::new("hidden", "Hidden"))
                    .expanded(false),
                DataTreeItem::new(value, label)
                    .id(ElementId::named(id))
                    .disabled(edit("disabled"))
                    .read_only(edit("read_only")),
                DataTreeItem::new("next", if edit("sibling") { "Edited" } else { "Next" }),
            ])
            .accessibility_label("Files")
            .row_height(32.0)
            .on_select(move |value| picked.set(Some(value.to_owned())))
        })
        .expect("mount");
        let point = rui::Point::new(140.0, 48.0);
        assert!(session.pointer_down(point));
        for phase in [true, false] {
            changed.set(phase);
            session.app_context_mut().request_rebuild();
            session.frame().expect("rebuild");
        }
        session.pointer_up(point);
        assert_eq!(
            picked.take().as_deref(),
            (change == "sibling").then_some("target"),
            "{change}"
        );
    }
}

#[test]
fn tree_keyboard_toggle_respects_the_selected_branch_state() {
    use rui::core::event::{KeyCode, KeyEvent, Modifiers};

    let branch = DataTreeItem::new("root", "Root").child(DataTreeItem::new("leaf", "Leaf"));
    let arrows = |item: DataTreeItem| {
        [(KeyCode::ArrowRight, false), (KeyCode::ArrowLeft, true)].map(|(key, expanded)| {
            let toggled = Rc::new(Cell::new(None));
            let mut session = rui::testing::mount(Size::new(240.0, 160.0), |_| {
                let toggled = Rc::clone(&toggled);
                data_tree([item.clone().expanded(expanded)])
                    .id(ElementId::named("tree"))
                    .accessibility_label("Files")
                    .selected("root")
                    .on_toggle(move |_, next| toggled.set(Some(next)))
            })
            .expect("mount");
            session.request_focus(Some(ElementId::named("tree")));
            let handled = session.dispatch_key_event(&KeyEvent::new(key, Modifiers::none()));
            let visible = text_contents(session.primitives()).contains(&"Leaf");
            (handled, toggled.get(), visible)
        })
    };

    // Both the callback and the painted rows must agree with the item's state.
    let unchanged = [(false, None, false), (false, None, true)];
    let toggled = [(true, Some(true), true), (true, Some(false), false)];
    assert_eq!(
        [
            arrows(branch.clone().disabled(true)),
            arrows(branch.clone().read_only(true)),
            arrows(branch),
        ],
        [unchanged, unchanged, toggled]
    );
}

#[test]
fn tree_with_explicit_height_keeps_children_clipped_on_expansion() {
    let mut session =
        rui::testing::mount(Size::new(240.0, 160.0), |_| expandable_tree(false).h(32.0))
            .expect("mount");
    let marker = rui::Point::new(8.0, 16.0);
    session.pointer_down(marker);
    session.pointer_up(marker);
    assert_eq!(session.root_bounds().height(), 32.0);
    assert_eq!(session.scene().hit_test(rui::Point::new(20.0, 48.0)), None);
}

#[test]
fn advanced_ui_data_tree_selects_visible_child() {
    let selected = Rc::new(RefCell::new(Vec::<String>::new()));
    let selected_ref = Rc::clone(&selected);
    let mut tree = DataTree::new([
        DataTreeItem::new("src", "src").child(DataTreeItem::new("advanced", "advanced_ui"))
    ])
    .on_select(move |value| selected_ref.borrow_mut().push(value.to_string()));
    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = None;
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 240.0, 72.0),
        &taffy,
        &mut focused,
    );

    assert!(tree.handle_pointer_event(&mut cx, &data_pointer(PointerEventKind::Down, 20.0, 44.0)));
    assert!(tree.handle_pointer_event(&mut cx, &data_pointer(PointerEventKind::Up, 20.0, 44.0)));
    assert_eq!(tree.selected_value(), Some("advanced"));
    assert_eq!(&*selected.borrow(), &["advanced".to_string()]);
}

#[test]
#[should_panic(expected = "data tree selected value must match a visible item")]
fn advanced_ui_data_tree_rejects_collapsed_hidden_selection() {
    drop(
        DataTree::new([DataTreeItem::new("src", "src")
            .child(DataTreeItem::new("hidden", "Hidden"))
            .expanded(false)])
        .selected("hidden"),
    );
}

#[test]
#[should_panic(expected = "data tree item values must be unique")]
fn advanced_ui_data_tree_rejects_duplicate_values() {
    drop(DataTree::new([
        DataTreeItem::new("src", "src").child(DataTreeItem::new("same", "Child")),
        DataTreeItem::new("same", "Duplicate root"),
    ]));
}

#[test]
fn advanced_ui_data_table_row_lays_out_cells_and_selects() {
    let selected = Rc::new(Cell::new(false));
    let selected_ref = Rc::clone(&selected);
    let mut row = DataTableRow::new([
        DataTableCell::new("Name").w(120.0),
        DataTableCell::new("Status").center(),
        DataTableCell::new("Owner").right(),
    ])
    .w(300.0)
    .h(40.0)
    .on_select(move || selected_ref.set(true));

    let primitives = painted_data_primitives(
        data_table_row([
            DataTableCell::new("Name").w(120.0),
            DataTableCell::new("Status").center(),
            DataTableCell::new("Owner").right(),
        ])
        .w(300.0)
        .h(40.0),
        Size::new(300.0, 40.0),
    );
    assert_eq!(text_contents(&primitives), vec!["Name", "Status", "Owner"]);

    let taffy = TaffyTree::<ElementId>::new();
    let mut focused = None;
    let mut cx = EventContext::new(
        Bounds::from_xywh(0.0, 0.0, 300.0, 40.0),
        &taffy,
        &mut focused,
    );
    assert!(row.handle_pointer_event(&mut cx, &data_pointer(PointerEventKind::Down, 4.0, 4.0)));
    assert!(row.handle_pointer_event(&mut cx, &data_pointer(PointerEventKind::Up, 4.0, 4.0)));
    assert!(row.interaction_state().selected());
    assert!(selected.get());
}

#[test]
fn advanced_ui_data_table_row_clamps_overflowing_cell_paint() {
    let primitives = painted_data_primitives(
        DataTableRow::new([
            DataTableCell::new("Oversized").w(220.0),
            DataTableCell::new("Clamped").w(220.0),
        ])
        .w(200.0)
        .h(40.0),
        Size::new(200.0, 40.0),
    );

    for bounds in primitives.iter().filter_map(primitive_bounds) {
        assert!(
            bounds.max_x() <= 200.0,
            "data table primitive should stay inside row bounds: {bounds:?}"
        );
    }
}

#[test]
#[should_panic(expected = "data table row requires at least one cell")]
fn advanced_ui_data_table_row_rejects_empty_cells() {
    drop(DataTableRow::new(Vec::<DataTableCell>::new()));
}
