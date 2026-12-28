use super::*;
use crate::core::event::{KeyCode, KeyEvent, Modifiers};
use crate::core::geometry::Size;
use crate::testing::mount;
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn horizontal_arrows_navigate_one_level_and_toggle_only_when_needed() {
    use KeyCode::{ArrowLeft, ArrowRight, End, Home};

    let id = ElementId::named("files");
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut session = mount(Size::new(240.0, 300.0), |_| {
        let selected = Rc::clone(&events);
        let toggled = Rc::clone(&events);
        data_tree([DataTreeItem::new("root", "Root")
            .child(
                DataTreeItem::new("locked", "Locked")
                    .disabled(true)
                    .child(("skip", "Skip")),
            )
            .child(DataTreeItem::new("readonly", "Read only").read_only(true))
            .child(
                DataTreeItem::new("folder", "Folder")
                    .expanded(false)
                    .child(("leaf", "Leaf")),
            )])
        .id(id)
        .accessibility_label("Files")
        .selected("root")
        .on_select(move |value| selected.borrow_mut().push(value.to_owned()))
        .on_toggle(move |value, open| toggled.borrow_mut().push(format!("{value} {open}")))
    })
    .expect("mount");
    session.request_focus(Some(id));
    for (key, expected) in [
        (ArrowRight, Some("folder")),
        (ArrowRight, Some("folder true")),
        (ArrowRight, Some("leaf")),
        (ArrowRight, None),
        (ArrowLeft, Some("folder")),
        (ArrowLeft, Some("folder false")),
        (ArrowLeft, Some("root")),
        (ArrowLeft, Some("root false")),
        (ArrowLeft, None),
        (ArrowRight, Some("root true")),
        (End, Some("folder")),
        (Home, Some("root")),
    ] {
        let handled = session.dispatch_key_event(&KeyEvent::new(key, Modifiers::none()));
        assert_eq!(*events.borrow(), expected.as_slice(), "{key:?}");
        assert_eq!(handled, expected.is_some(), "{key:?}");
        assert_eq!(session.focused_element(), Some(id), "{key:?}");
        events.borrow_mut().clear();
    }
}

#[test]
fn tree_navigation_and_enter_follow_the_focused_row() {
    use KeyCode::{ArrowLeft, ArrowRight, End, Enter, Home};

    let tree = ElementId::named("files");
    let root = ElementId::named("root");
    let leaf = ElementId::named("leaf");
    let mut session = mount(Size::new(240.0, 160.0), |_| {
        data_tree([DataTreeItem::new("root", "Root")
            .id(root)
            .child(DataTreeItem::new("leaf", "Leaf").id(leaf))])
        .id(tree)
        .accessibility_label("Files")
        .selected("root")
    })
    .expect("mount");

    session.request_focus(Some(root));
    for (key, expected, value) in [
        (ArrowRight, leaf, "leaf"),
        (Enter, leaf, "leaf"),
        (ArrowLeft, root, "root"),
        (End, leaf, "leaf"),
        (Home, root, "root"),
    ] {
        assert!(session.dispatch_key_event(&KeyEvent::new(key, Modifiers::none())));
        let nodes = session.accessibility_tree().unwrap();
        assert_eq!(
            nodes.find(tree).unwrap().a11y_value(),
            Some(value),
            "{key:?}"
        );
        assert_eq!(session.focused_element(), Some(expected), "{key:?}");
    }

    // The platform can move focus independently of selection.
    session.request_focus(Some(leaf));
    assert!(session.dispatch_key_event(&KeyEvent::new(ArrowLeft, Modifiers::none())));
    assert_eq!(session.focused_element(), Some(root));
    let nodes = session.accessibility_tree().unwrap();
    assert_eq!(nodes.find(root).unwrap().a11y_expanded(), Some(true));
}

#[test]
fn horizontal_arrows_stay_within_the_branch_and_skip_inactive_children() {
    use StandardAction::{MoveDown, MoveLeft, MoveRight, MoveUp};

    let disabled = (0..10_000).map(|i| DataTreeItem::new(i.to_string(), "File").disabled(true));
    let folder_id = ElementId::named("folder");
    let folder = DataTreeItem::new("folder", "Folder").id(folder_id).child(
        DataTreeItem::new("locked", "Locked")
            .read_only(true)
            .child(("leaf", "Leaf")),
    );
    let mut tree = data_tree([
        DataTreeItem::new("root", "Root")
            .children(disabled)
            .child(folder),
        DataTreeItem::new("other", "Other"),
    ])
    .selected("root");
    let mut focused = Element::id(&tree);
    let layout = TaffyTree::new();
    let mut cx = EventContext::new(
        crate::Bounds::from_xywh(0.0, 0.0, 240.0, 200.0),
        &layout,
        &mut focused,
    );
    for (action, handled, expected) in [
        (MoveRight, true, "folder"),
        (MoveRight, false, "folder"),
        (MoveDown, true, "leaf"),
        (MoveLeft, false, "leaf"),
        (MoveUp, true, "folder"),
        (MoveLeft, true, "folder"),
        (MoveLeft, true, "root"),
    ] {
        let outcome = tree.handle_action(&mut cx, &ActionId::Standard(action));
        assert_eq!(
            (outcome.is_handled(), tree.selected_value()),
            (handled, Some(expected)),
            "{action:?}"
        );
    }

    // A focused disclosure must not disturb a selection outside its subtree.
    cx.request_focus(Some(folder_id));
    let mut tree = tree.selected("other");
    for action in [MoveRight, MoveLeft] {
        assert!(
            tree.handle_action(&mut cx, &ActionId::Standard(action))
                .is_handled()
        );
        assert_eq!(tree.selected_value(), Some("other"));
    }
}

#[test]
fn row_focus_drives_navigation_and_follows_selection() {
    use KeyCode::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, End, Enter, Home};

    let tree = ElementId::named("tree");
    let leaf = ElementId::named("leaf");
    let navigate = |selected: &str, focus_leaf: bool, keys: &[KeyCode]| {
        let mut session = mount(Size::new(240.0, 160.0), |_| {
            data_tree([
                DataTreeItem::new("root", "Root").child(DataTreeItem::new("leaf", "Leaf").id(leaf))
            ])
            .id(tree)
            .accessibility_label("Files")
            .selected(selected)
            .row_height(32.0)
            .w(240.0)
        })
        .expect("mount");
        let root = session.scene().hit_test(Point::new(80.0, 16.0)).unwrap();
        session.request_focus(Some(if focus_leaf { leaf } else { root }));
        for &key in keys {
            session.dispatch_key_event(&KeyEvent::new(key, Modifiers::none()));
        }
        let nodes = session.accessibility_tree().expect("accessibility tree");
        let focused = session.focused_element().expect("row focus");
        let focus = if focused == leaf {
            "leaf"
        } else if focused == root {
            "root"
        } else {
            "other"
        };
        let selected = nodes.find(tree).unwrap().a11y_value().unwrap().to_owned();
        (focus, selected, nodes.find(leaf).is_some())
    };

    // Observe the row that receives Enter, the selected value and leaf visibility.
    let root_open = ("root", String::from("root"), true);
    let root_closed = ("root", String::from("root"), false);
    let leaf_open = ("leaf", String::from("leaf"), true);
    assert_eq!(
        [
            navigate("leaf", true, &[ArrowLeft, Enter]),
            navigate("leaf", true, &[ArrowLeft, ArrowLeft]),
            navigate("root", true, &[ArrowLeft, Enter]),
            navigate("leaf", false, &[ArrowLeft]),
        ],
        [
            root_open.clone(),
            root_closed.clone(),
            root_open.clone(),
            root_closed
        ],
    );
    assert_eq!(navigate("leaf", false, &[ArrowRight]), leaf_open);
    assert_eq!(navigate("root", true, &[ArrowUp]), root_open);
    assert_eq!(navigate("leaf", false, &[ArrowDown]), leaf_open);
    assert_eq!(navigate("leaf", true, &[Home]), root_open);
    assert_eq!(navigate("root", false, &[End]), leaf_open);
}

#[test]
fn rebuilt_tree_keeps_focus_on_the_same_value_and_never_activates_replacements() {
    use std::cell::Cell;
    let key = |code| KeyEvent::new(code, Modifiers::none());
    for explicit in [true, false] {
        let rows = Cell::new([("a", "A"), ("b", "B"), ("c", "C")]);
        let selected = Cell::new("a");
        let picks = Rc::new(RefCell::new(Vec::new()));
        let mut session = mount(Size::new(240.0, 160.0), |_| {
            let picks = Rc::clone(&picks);
            let items = rows.get().map(|(value, label)| {
                let item = DataTreeItem::new(value, label);
                if value == "a" || (explicit && value == "b") {
                    item.id(ElementId::named(value))
                } else {
                    item
                }
            });
            data_tree(items)
                .id(ElementId::named("files"))
                .accessibility_label("Files")
                .row_height(32.0)
                .selected(selected.get())
                .on_select(move |v| picks.borrow_mut().push(v.to_owned()))
        })
        .expect("mount");
        session.request_focus(Some(ElementId::named("a")));
        assert!(session.dispatch_key_event(&key(KeyCode::ArrowDown)));
        let b = session.focused_element().unwrap();
        if explicit {
            assert_eq!(b, ElementId::named("b"));
        }
        selected.set("b");
        for label in ["B", "Renamed"] {
            rows.set([("a", "A"), ("c", "C"), ("b", label)]);
            session.app_context_mut().request_rebuild();
            session.frame().expect("reorder or rename");
            assert!(session.dispatch_key_event(&key(KeyCode::Enter)));
            assert_eq!(*picks.borrow(), ["b"], "explicit={explicit}, label={label}");
            let nodes = session.accessibility_tree().unwrap();
            let focused = nodes.find(b).unwrap();
            assert!(focused.a11y_focused());
            assert_eq!(focused.a11y_label(), Some(label));
        }

        selected.set("a");
        rows.set([("a", "A"), ("c", "C"), ("d", "Renamed")]);
        session.app_context_mut().request_rebuild();
        session.frame().expect("replace focused item");
        assert!(session.accessibility_tree().unwrap().find(b).is_none());
        assert!(!session.dispatch_key_event(&key(KeyCode::Enter)));

        let point = Point::new(80.0, 80.0);
        assert!(session.pointer_down(point));
        rows.set([("a", "A"), ("c", "C"), ("e", "Renamed")]);
        session.app_context_mut().request_rebuild();
        session.frame().expect("replace pressed item");
        session.pointer_up(point);
        assert_eq!(*picks.borrow(), ["b"]);
    }
}

#[test]
fn automatic_row_identity_is_scoped_to_its_tree() {
    let leaf_id = |tree: &str, parent: &str| {
        let mut items = [DataTreeItem::new(parent, parent)
            .id(ElementId::named(parent))
            .child(("leaf", "Leaf"))];
        adopt_item_ids(&mut items, ElementId::named(tree), &mut None, false);
        items[0].children[0].id.get()
    };
    let id = leaf_id("files", "left");
    assert!(id.is_derived());
    assert_eq!(id, leaf_id("files", "right"));
    assert_ne!(id, leaf_id("archive", "left"));
}

#[test]
fn rebuild_hiding_the_focused_row_returns_focus_to_the_tree() {
    use std::cell::Cell;

    let tree = ElementId::named("files");
    let check = |moved: bool, disabled_branch: bool, disabled_tree: bool| {
        let rebuilt = Cell::new(false);
        let mut session = mount(Size::new(240.0, 160.0), |_| {
            let changed = rebuilt.get();
            let mut a = DataTreeItem::new("a", "A").disabled(changed && disabled_branch);
            let mut other = DataTreeItem::new("other", "Other")
                .expanded(false)
                .disabled(disabled_branch);
            let mut b = DataTreeItem::new("b", "B");
            if moved && changed {
                other = other.child(b);
            } else {
                if !moved {
                    b = b.id(ElementId::named("b"));
                }
                a = a.child(b).expanded(!changed);
            }
            data_tree([a, DataTreeItem::new("c", "C"), other])
                .id(tree)
                .accessibility_label("Files")
                .selected("a")
                .row_height(32.0)
                .disabled(changed && disabled_tree)
        })
        .expect("mount");
        let b = session.scene().hit_test(Point::new(80.0, 48.0)).unwrap();
        session.request_focus(Some(b));
        assert!(
            session
                .accessibility_tree()
                .unwrap()
                .find(b)
                .unwrap()
                .a11y_focused()
        );
        rebuilt.set(true);
        session.app_context_mut().request_rebuild();
        session.frame().expect("hide B");

        let nodes = session.accessibility_tree().unwrap();
        assert!(nodes.find(b).is_none());
        let focused = session.focused_element();
        let tree_focused = nodes.find(tree).unwrap().a11y_focused();
        let key = |code| KeyEvent::new(code, Modifiers::none());
        if disabled_branch {
            assert!(!session.dispatch_key_event(&key(KeyCode::ArrowRight)));
        }
        let handled = session.dispatch_key_event(&key(KeyCode::ArrowDown));
        let after = session.accessibility_tree().unwrap();
        let selected = after.find(tree).unwrap().a11y_value();
        if disabled_tree {
            assert_eq!(
                (focused, tree_focused, handled, selected),
                (None, false, false, Some("a"))
            );
        } else {
            assert_eq!(
                (focused, tree_focused, handled, selected),
                (Some(tree), true, true, Some("c"))
            );
        }
    };
    for moved in [false, true] {
        check(moved, false, false);
        check(moved, true, false);
        check(moved, false, true);
    }
}

fn focusable_rows(expanded: bool, disabled: bool) -> DataTree {
    data_tree([
        DataTreeItem::new("a", "A")
            .id("a")
            .child(DataTreeItem::new("b", "B").id("b").disabled(disabled))
            .expanded(expanded),
        DataTreeItem::new("c", "C").id("c"),
    ])
    .id("tree")
    .accessibility_label("Files")
    .selected("a")
    .row_height(32.0)
}

#[test]
fn same_frame_focus_request_cannot_restore_a_collapsed_row() {
    use std::cell::Cell;
    let (tree, b) = (ElementId::named("tree"), ElementId::named("b"));
    let expanded = Cell::new(true);
    let mut session = mount(Size::new(240.0, 160.0), |_| {
        focusable_rows(expanded.get(), false)
    })
    .unwrap();
    session.request_focus(Some(b));
    expanded.set(false);
    session.app_context_mut().request_rebuild();
    session.app_context_mut().focus(b);
    let handled = session.dispatch_key_event(&KeyEvent::new(KeyCode::ArrowDown, Modifiers::none()));
    let nodes = session.accessibility_tree().unwrap();
    assert_eq!(
        (
            session.focused_element(),
            handled,
            nodes.find(tree).unwrap().a11y_value()
        ),
        (Some(tree), true, Some("c"))
    );

    expanded.set(true);
    session.app_context_mut().request_rebuild();
    session.app_context_mut().focus(b);
    assert!(session.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));
    assert_eq!(session.focused_element(), Some(b));
    assert_eq!(
        session
            .accessibility_tree()
            .unwrap()
            .find(tree)
            .unwrap()
            .a11y_value(),
        Some("b")
    );
}

#[test]
fn focus_requests_and_window_return_require_a_visible_enabled_row() {
    use crate::advanced_ui::Button;
    use crate::core::event::{Event, FocusEvent};
    use crate::elements::div;
    use std::cell::Cell;

    let (outside, b) = (ElementId::named("outside"), ElementId::named("b"));
    for (expanded, disabled) in [(false, false), (true, true), (true, false)] {
        let rebuilt = Cell::new(false);
        let mut session = mount(Size::new(240.0, 200.0), |_| {
            div()
                .flex_col()
                .child(focusable_rows(
                    !rebuilt.get() || expanded,
                    rebuilt.get() && disabled,
                ))
                .child(Button::new("Outside").id(outside))
        })
        .unwrap();
        session.request_focus(Some(b));
        session.dispatch_window_event(&Event::Blur(FocusEvent { focused: false }));
        rebuilt.set(true);
        session.app_context_mut().request_rebuild();
        session.dispatch_window_event(&Event::Focus(FocusEvent { focused: true }));
        let eligible = expanded && !disabled;
        assert_eq!(session.focused_element(), eligible.then_some(b));
        let nodes = session.accessibility_tree().unwrap();
        assert_eq!(
            nodes.find(b).map(|row| row.a11y_enabled()),
            expanded.then_some(!disabled)
        );
        // Visible disabled rows still belong to the tree, but cannot regain focus.
        assert_eq!(focusable_rows(expanded, disabled).contains_id(b), expanded);
        rebuilt.set(false);
        session.app_context_mut().request_rebuild();
        session.app_context_mut().focus(b);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(b));
        rebuilt.set(true);
        session.app_context_mut().request_rebuild();
        session.app_context_mut().focus(outside);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(outside));
        session.app_context_mut().focus(b);
        session.frame().unwrap();
        assert_eq!(
            session.focused_element(),
            Some(if eligible { b } else { outside })
        );
    }
}

#[test]
fn unnamed_root_tree_keeps_focus_on_an_automatic_child_across_rebuilds() {
    let mut session = mount(Size::new(240.0, 160.0), |_| {
        data_tree([DataTreeItem::new("a", "A").id("a").child(("b", "B"))])
            .accessibility_label("Files")
            .selected("a")
            .row_height(32.0)
    })
    .unwrap();
    let b = session.scene().hit_test(Point::new(80.0, 48.0)).unwrap();
    session.request_focus(Some(b));
    session.app_context_mut().request_rebuild();
    session.frame().unwrap();
    let handled = session.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none()));
    let nodes = session.accessibility_tree().unwrap();
    assert_eq!(
        (
            session.focused_element(),
            handled,
            nodes.roots()[0].a11y_value()
        ),
        (Some(b), true, Some("b"))
    );
}

#[test]
fn disabling_a_tree_or_its_focused_row_does_not_arm_enter_after_reenabling() {
    for whole_tree in [true, false] {
        let disabled = std::cell::Cell::new(false);
        let mut session = mount(Size::new(240.0, 160.0), |_| {
            let child = DataTreeItem::new("b", "B").disabled(disabled.get() && !whole_tree);
            data_tree([DataTreeItem::new("a", "A").child(child)])
                .accessibility_label("Files")
                .disabled(disabled.get() && whole_tree)
                .selected("a")
                .row_height(32.0)
        })
        .unwrap();
        let b = session.scene().hit_test(Point::new(80.0, 48.0)).unwrap();
        session.app_context_mut().focus(b);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(b));
        for value in [true, false] {
            disabled.set(value);
            session.app_context_mut().request_rebuild();
            session.frame().unwrap();
            assert_eq!(session.focused_element(), None);
            let tree = session.accessibility_tree().unwrap();
            let row = tree.find(b).unwrap();
            assert_eq!(row.a11y_enabled(), !value);
            assert!(!row.a11y_focused());
        }
        assert!(!session.dispatch_key_event(&KeyEvent::new(KeyCode::Enter, Modifiers::none())));
        assert_eq!(
            session.accessibility_tree().unwrap().roots()[0].a11y_value(),
            Some("a")
        );
    }
}

#[test]
fn a_list_does_not_refocus_a_disabled_tree_row_after_it_moves() {
    use crate::core::event::{Event, FocusEvent};
    use crate::elements::{div, list};
    use std::cell::Cell;

    for window_return in [false, true] {
        let phase = Cell::new(0);
        let picked = Rc::new(RefCell::new(Vec::new()));
        let mut session = mount(Size::new(260.0, 160.0), |_| {
            let mut rows = Vec::new();
            if phase.get() == 0 {
                rows.push(DataTreeItem::new("a", "A"));
            }
            rows.push(DataTreeItem::new("b", "B").disabled(phase.get() == 1));
            let picked = Rc::clone(&picked);
            let tree = data_tree(rows)
                .id("tree")
                .accessibility_label("Files")
                .row_height(32.0)
                .w(220.0)
                .on_select(move |v| picked.borrow_mut().push(v.to_string()));
            div().child(list().no_marker().item(tree))
        })
        .unwrap();
        let b = session.scene().hit_test(Point::new(80.0, 48.0)).unwrap();
        session.app_context_mut().focus(b);
        session.frame().unwrap();
        assert_eq!(session.focused_element(), Some(b));
        if window_return {
            session.dispatch_window_event(&Event::Blur(FocusEvent { focused: false }));
        }
        phase.set(1);
        session.app_context_mut().request_rebuild();
        if window_return {
            session.dispatch_window_event(&Event::Focus(FocusEvent { focused: true }));
        } else {
            session.app_context_mut().focus(b);
            session.frame().unwrap();
        }
        assert_eq!(
            session.focused_element(),
            None,
            "window return {window_return}"
        );
        let tree = session.accessibility_tree().unwrap();
        assert!(!tree.find(b).unwrap().a11y_enabled());
        phase.set(2);
        session.app_context_mut().request_rebuild();
        let enter = KeyEvent::new(KeyCode::Enter, Modifiers::none());
        assert!(!session.dispatch_key_event(&enter));
        assert!(picked.borrow().is_empty());
        session.app_context_mut().focus(b);
        session.frame().unwrap();
        assert!(session.dispatch_key_event(&enter));
        assert_eq!(*picked.borrow(), ["b"]);
    }
}
