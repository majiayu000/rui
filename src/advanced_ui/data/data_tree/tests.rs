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
        events.borrow_mut().clear();
    }
}

#[test]
fn horizontal_arrows_stay_within_the_branch_and_skip_inactive_children() {
    use StandardAction::{MoveDown, MoveLeft, MoveRight, MoveUp};

    let disabled = (0..10_000).map(|i| DataTreeItem::new(i.to_string(), "File").disabled(true));
    let folder = DataTreeItem::new("folder", "Folder").child(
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
}
