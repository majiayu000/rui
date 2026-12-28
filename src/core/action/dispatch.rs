use super::focus::move_focus;
use crate::core::ElementId;
use crate::core::action::{ActionId, StandardAction};
use crate::core::app::AppContext;
use crate::core::event::{KeyCode, KeyEvent};
use crate::elements::Element;
use crate::elements::element::{EventContext, element_by_id_mut};

pub(crate) fn route_key_event<E: Element>(
    root: &mut E,
    app: &mut AppContext,
    cx: &mut EventContext,
    event: &KeyEvent,
) -> bool {
    let action = app.keymap().action_for_event(event).cloned();
    if let Some(action) = action {
        // Keep Escape inside the modal stack. Selects take Cancel, while
        // dialogs and popovers dismiss on the raw key.
        if event.key == KeyCode::Escape
            && action == ActionId::Standard(StandardAction::Cancel)
            && cx.modal_scope().is_some()
            && let Some(target) = cx.overlays().iter().rfind(|overlay| overlay.escape)
        {
            return in_overlay(root, cx, Some(target.owner), |root, cx| {
                root.dispatch_action(cx, &action).is_handled() || root.handle_key_event(cx, event)
            });
        }
        if route_action(root, app, cx, &action) {
            return true;
        }
    }

    in_overlay(root, cx, cx.modal_scope(), |root, cx| {
        root.handle_key_event(cx, event)
    })
}

// Start at the root so a disabled ancestor still gets to block the
// event. Only the branch leading to the modal can deliver it.
pub(crate) fn in_overlay<E: Element>(
    root: &mut E,
    cx: &mut EventContext,
    owner: Option<ElementId>,
    send: impl FnOnce(&mut E, &mut EventContext) -> bool,
) -> bool {
    // A parent may route by focus when the editor is already inside.
    // Hide stale focus only while it belongs to a covered branch.
    let covered = owner.and_then(|id| {
        let focus = cx.focused_id()?;
        let target = element_by_id_mut(root, id)?;
        if target.contains_id(focus) {
            return None;
        }
        cx.focused.take()
    });
    cx.key_target = owner.filter(|id| Some(*id) != root.id());
    let handled = send(root, cx);
    cx.key_target = None;
    if cx.focused.is_none() {
        *cx.focused = covered;
    }
    handled
}

/// Run `action` on the focused element, then the app's action handlers, as a
/// key binding or a menu item does. Returns whether one of them handled it.
pub(crate) fn route_action<E: Element>(
    root: &mut E,
    app: &mut AppContext,
    cx: &mut EventContext,
    action: &ActionId,
) -> bool {
    cx.set_clipboard(app.clipboard());
    let handled = in_overlay(root, cx, cx.modal_scope(), |root, cx| {
        root.dispatch_action(cx, action).is_handled()
    });
    if handled || app.dispatch_app_action(action).is_handled() {
        return true;
    }
    match action {
        ActionId::Standard(StandardAction::FocusNext) => move_focus(root, cx, true),
        ActionId::Standard(StandardAction::FocusPrevious) => move_focus(root, cx, false),
        _ => false,
    }
}

#[test]
fn a_parent_can_still_route_an_action_by_focus_inside_its_modal() {
    use crate::advanced_ui::{button, dialog};
    use crate::core::Size;
    use crate::core::presenter::Presenter;
    use crate::elements::div;

    let (modal, descendant) = (ElementId::new(), ElementId::new());
    let root = div().child(dialog("Confirm", button("OK").id(descendant)).id(modal));
    let mut p = Presenter::with_root(Size::new(320.0, 240.0), root);
    p.set_focused_element(Some(descendant));
    p.with_event_context(|root, cx| {
        in_overlay(root, cx, Some(modal), |root, cx| {
            assert_eq!(cx.focused_id(), Some(descendant));
            assert!(Element::children(root)[0].contains_id(cx.focused_id().unwrap()));
            true
        })
    });
}
