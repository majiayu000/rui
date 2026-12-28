use super::{DataTreeItem, ElementId};
use std::any::TypeId;

/// Values are unique across the tree. Focus follows the value through
/// reordering and reparenting, even when the label changes.
/// Move focus off rows that become disabled or hidden during the same walk.
pub(super) fn adopt_item_ids(
    items: &mut [DataTreeItem],
    tree: ElementId,
    focused: &mut Option<ElementId>,
    hidden: bool,
) {
    for item in items {
        let key = ElementId::named(item.value());
        item.id.adopt(ElementId::derived(
            tree,
            key.0,
            TypeId::of::<DataTreeItem>(),
        ));
        if *focused == Some(item.id.get()) {
            if item.disabled {
                *focused = None;
            } else if hidden {
                *focused = Some(tree);
            }
        }
        adopt_item_ids(&mut item.children, tree, focused, hidden || !item.expanded);
    }
}

// Focus requests run after layout. Only visible rows may regain focus.
pub(super) fn any_tree_id(
    items: &[DataTreeItem],
    matches: &mut dyn FnMut(ElementId) -> bool,
) -> bool {
    items.iter().any(|item| {
        matches(item.id.get()) || (item.expanded && any_tree_id(&item.children, matches))
    })
}
