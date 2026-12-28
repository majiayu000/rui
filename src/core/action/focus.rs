//! Moving keyboard focus with Tab and Shift-Tab when no element takes them.

use super::{ActionId, SYNC_ACCESSIBILITY_FOCUS_ACTION};
use crate::core::ElementId;
use crate::core::accessibility::{AccessibilityContext, AccessibilityNode, AccessibilityRole};
use crate::elements::Element;
use crate::elements::element::{EventContext, element_by_id, implicit_modal_members};

/// Focus the next (or previous) enabled control after the focused one, in
/// tree order, wrapping around. Returns whether focus moved. Inside an open
/// modal overlay, focus stays among the modal's controls.
pub(crate) fn move_focus<E: Element>(root: &mut E, cx: &mut EventContext, forward: bool) -> bool {
    let Some(order) = focus_order(root, cx.focused_id(), cx.modal_scope()) else {
        return false;
    };
    let Some(last) = order.len().checked_sub(1) else {
        return false;
    };
    let current = cx.focused_id().and_then(|focused| {
        order.iter().position(|id| *id == focused).or_else(|| {
            let nodes = root
                .accessibility_nodes(&AccessibilityContext::new(Some(focused)))
                .ok()?;
            order.iter().position(|&ancestor| {
                find_node(&nodes, ancestor)
                    .is_some_and(|node| find_node(node.a11y_children(), focused).is_some())
            })
        })
    });
    let next = match (current, forward) {
        (Some(index), true) if index < last => index + 1,
        (Some(_), true) | (None, true) => 0,
        (Some(index), false) if index > 0 => index - 1,
        (Some(_), false) | (None, false) => last,
    };
    if cx.focused_id() == Some(order[next]) {
        return false;
    }
    // Blur first, so the old element's on_blur runs before the new one's on_focus.
    cx.clear_focus();
    sync_focus(root, cx);
    cx.request_focus(Some(order[next]));
    sync_focus(root, cx);
    cx.request_redraw();
    true
}

/// The controls Tab moves between, in tree order, limited to the active modal.
/// A custom modal may paint an overlay without emitting its own semantic node.
pub(crate) fn focus_order<E: Element>(
    root: &E,
    focused: Option<ElementId>,
    scope: Option<ElementId>,
) -> Option<Vec<ElementId>> {
    let nodes = match root.accessibility_nodes(&AccessibilityContext::new(focused)) {
        Ok(nodes) => nodes,
        Err(err) => {
            log::error!("cannot move focus: the tree's accessibility nodes failed: {err}");
            return None;
        }
    };
    let (nodes, members) = match scope {
        Some(id) => match find_node(&nodes, id) {
            Some(node) => (node.a11y_children(), None),
            // Keep the window's nodes so disabled ancestors still take effect.
            None => (
                nodes.as_slice(),
                Some(implicit_modal_members(root, id, &nodes)?),
            ),
        },
        None => (nodes.as_slice(), None),
    };
    let mut order = Vec::new();
    collect_focusable(nodes, members.as_ref(), &mut order);
    Some(order)
}

/// Focus can return to an enabled element still in the tree if it belongs to
/// the active modal, if any. A missing accessibility node counts as enabled.
pub(crate) fn can_refocus<E: Element>(root: &E, id: ElementId, scope: Option<ElementId>) -> bool {
    if !root.contains_id(id) {
        return false;
    }
    // Validate the target and its ancestors even if a sibling cannot publish.
    let mut cx = AccessibilityContext::new(None);
    cx.request_target = Some(id);
    let nodes = match root.accessibility_nodes(&cx) {
        Ok(nodes) => nodes,
        Err(err) => {
            log::error!("cannot restore focus: the tree's accessibility nodes failed: {err}");
            return false;
        }
    };
    match scope.and_then(|scope| find_node(&nodes, scope)) {
        Some(scope) => {
            find_node(std::slice::from_ref(scope), id).is_some_and(AccessibilityNode::a11y_enabled)
        }
        None => {
            scope.is_none_or(|scope| {
                element_by_id(root, scope).is_some_and(|owner| owner.contains_id(id))
            }) && find_node(&nodes, id).is_none_or(AccessibilityNode::a11y_enabled)
        }
    }
}

/// Whether `id` is `scope` or inside it.
pub(crate) fn scope_contains<E: Element>(root: &E, scope: ElementId, id: ElementId) -> bool {
    let mut cx = AccessibilityContext::new(None);
    cx.request_target = Some(id);
    let Ok(nodes) = root.accessibility_nodes(&cx) else {
        return false;
    };
    match find_node(&nodes, scope) {
        Some(node) => find_node(std::slice::from_ref(node), id).is_some(),
        None => element_by_id(root, scope).is_some_and(|owner| owner.contains_id(id)),
    }
}

fn find_node(nodes: &[AccessibilityNode], id: ElementId) -> Option<&AccessibilityNode> {
    nodes.iter().find_map(|node| {
        if node.a11y_id() == id {
            Some(node)
        } else {
            find_node(node.a11y_children(), id)
        }
    })
}

/// Let elements whose focus changed react, running their focus handlers.
pub(crate) fn sync_focus<E: Element>(root: &mut E, cx: &mut EventContext) {
    root.dispatch_action(cx, &ActionId::custom(SYNC_ACCESSIBILITY_FOCUS_ACTION));
}

/// Controls that take keyboard focus as a whole. Their parts, such as a tab
/// list's tabs, are reached with the arrow keys once the control has focus.
fn takes_focus(role: AccessibilityRole) -> bool {
    matches!(
        role,
        AccessibilityRole::Button
            | AccessibilityRole::Checkbox
            | AccessibilityRole::DataList
            | AccessibilityRole::DataTree
            | AccessibilityRole::TextInput
            | AccessibilityRole::SegmentedControl
            | AccessibilityRole::TabList
            | AccessibilityRole::Menu
            | AccessibilityRole::ComboBox
            | AccessibilityRole::RadioGroup
            | AccessibilityRole::Slider
            | AccessibilityRole::Splitter
            | AccessibilityRole::Switch
    )
}

fn collect_focusable(
    nodes: &[AccessibilityNode],
    members: Option<&std::collections::HashSet<ElementId>>,
    order: &mut Vec<ElementId>,
) {
    for node in nodes {
        if takes_focus(node.a11y_role()) && members.is_none_or(|ids| ids.contains(&node.a11y_id()))
        {
            if node.a11y_enabled() {
                order.push(node.a11y_id());
            }
            continue;
        }
        collect_focusable(node.a11y_children(), members, order);
    }
}
