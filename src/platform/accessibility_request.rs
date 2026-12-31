//! Accessibility requests from a screen reader, as every runner dispatches
//! them: the AppKit bridge on macOS and AccessKit in the winit runner.

use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityNode, AccessibilityRole,
    AccessibilityTree,
};
use crate::core::action::{ActionId, StandardAction, in_overlay};
use crate::core::presenter::Presenter;
use crate::core::text_editing::{TextInputCommand, TextInputEvent, TextSelection, Utf16TextRange};
use crate::elements::element::{Element, EventContext};
use crate::platform::frame_driver::dispatch_text_input_batch;

/// What an assistive technology asked one element to do.
#[derive(Debug, Clone, PartialEq)]
pub enum AccessibilityRequest {
    Action {
        action: AccessibilityAction,
        value: Option<String>,
    },
    Focus(bool),
    /// Select from byte offset `anchor` to `focus` of a text input's
    /// accessibility value; equal offsets place the caret.
    SetTextSelection {
        anchor: usize,
        focus: usize,
    },
    /// Replace a text input's selection (or insert at its caret).
    ReplaceSelectedText(String),
}

impl AccessibilityRequest {
    fn supported_by(&self, node: &AccessibilityNode) -> bool {
        match self {
            Self::Focus(false) => true,
            Self::Focus(true) => node.a11y_enabled(),
            Self::Action { action, .. } => node.a11y_actions().contains(action),
            Self::SetTextSelection { .. } => {
                node.a11y_role() == AccessibilityRole::TextInput && node.a11y_enabled()
            }
            Self::ReplaceSelectedText(_) => {
                node.a11y_role() == AccessibilityRole::TextInput
                    && node.a11y_actions().contains(&AccessibilityAction::SetValue)
            }
        }
    }
}

/// Dispatch `request` for element `id` to the presenter's tree. The element
/// must be in `retained_tree`, the tree the platform last published, or in a
/// fresh tree when none was published, and must offer the action. `platform`
/// names the runner in the logs. Returns whether the request was handled and
/// whether it asked for a redraw.
pub(crate) fn dispatch_accessibility_request<E: Element>(
    presenter: &mut Presenter<E>,
    id: ElementId,
    request: &AccessibilityRequest,
    retained_tree: Option<&AccessibilityTree>,
    platform: &str,
) -> (bool, bool) {
    let Some((node, scope)) =
        current_accessibility_node(presenter, id, request, retained_tree, platform)
    else {
        log::error!("discarded unavailable {platform} accessibility request for element {id:?}");
        return (false, false);
    };
    let (action, value) = match request {
        AccessibilityRequest::Action { action, value } => (action, value),
        AccessibilityRequest::Focus(focused) => {
            if *focused {
                presenter.set_focused_element(Some(id));
            } else if presenter.focused_element() == Some(id) {
                presenter.set_focused_element(None);
            } else {
                return (true, false);
            }
            let redraw_requested = sync_accessibility_focus(presenter);
            return (true, redraw_requested);
        }
        AccessibilityRequest::SetTextSelection { anchor, focus } => {
            let command =
                TextInputCommand::SetAccessibilitySelection(TextSelection::new(*anchor, *focus));
            return edit_text(presenter, id, command);
        }
        AccessibilityRequest::ReplaceSelectedText(text) => {
            return edit_text(presenter, id, TextInputCommand::InsertText(text.clone()));
        }
    };
    // Reject unusable values before changing focus. A focus change can end
    // an unrelated editor's composition even if the action is then ignored.
    let action = match action {
        AccessibilityAction::Activate => StandardAction::Activate.into(),
        AccessibilityAction::SetValue => {
            let Some(value) = value else {
                log::error!("{platform} accessibility SetValue request for {id:?} had no value");
                return (false, false);
            };
            if node.a11y_numeric_value().is_none() {
                presenter.set_focused_element(Some(id));
                let focus_redraw = sync_accessibility_focus(presenter);
                // Earlier events in this batch may have started or ended composition.
                let composition_active = presenter
                    .root()
                    .text_input_snapshot(id)
                    .is_some_and(|snapshot| snapshot.composition().is_some());
                let (handled, redraw) = presenter.with_event_context(|root, cx| {
                    (!composition_active
                        || root.handle_text_input_event(cx, &TextInputEvent::CancelComposition))
                        && scoped_action(root, cx, scope, &StandardAction::SelectAll.into())
                        && root
                            .handle_text_input_event(cx, &TextInputEvent::InsertText(value.clone()))
                });
                return (handled, focus_redraw || redraw);
            }
            let Some(number) = value.trim().parse::<f64>().ok().filter(|n| n.is_finite()) else {
                log::error!("{platform} accessibility value {value:?} for {id:?} is not a number");
                return (false, false);
            };
            crate::core::action::accessibility_set_value_action(number)
        }
        AccessibilityAction::ScrollForward => {
            ActionId::custom(crate::core::action::ACCESSIBILITY_SCROLL_FORWARD_ACTION)
        }
        AccessibilityAction::ScrollBackward => {
            ActionId::custom(crate::core::action::ACCESSIBILITY_SCROLL_BACKWARD_ACTION)
        }
        AccessibilityAction::Increment => {
            ActionId::custom(crate::core::action::ACCESSIBILITY_INCREMENT_ACTION)
        }
        AccessibilityAction::Decrement => {
            ActionId::custom(crate::core::action::ACCESSIBILITY_DECREMENT_ACTION)
        }
    };
    presenter.set_focused_element(Some(id));
    let focus_redraw = sync_accessibility_focus(presenter);
    let (handled, redraw) =
        presenter.with_event_context(|root, cx| scoped_action(root, cx, scope, &action));
    (handled, focus_redraw || redraw)
}

/// Keep ordinary insertion at the mark's end so a joined grapheme stays whole.
fn edit_text<E: Element>(
    presenter: &mut Presenter<E>,
    id: ElementId,
    mut command: TextInputCommand,
) -> (bool, bool) {
    presenter.set_focused_element(Some(id));
    let focus_redraw = sync_accessibility_focus(presenter);
    let (handled, redraw) = if let TextInputCommand::InsertText(text) = &mut command
        && let Some(snapshot) = presenter.root().text_input_snapshot(id)
        && let Some(mark) = snapshot.composition()
        && snapshot.selection() != TextSelection::collapsed(mark.end())
    {
        let range = snapshot.selection().normalized_range();
        let Ok(replacement_range) = Utf16TextRange::from_text_range(snapshot.text(), range) else {
            return (false, focus_redraw);
        };
        let edit = TextInputCommand::InsertTextReplacing {
            text: std::mem::take(text),
            replacement_range,
        };
        // Native delivery maps the displayed range back through password masks.
        let packet = (edit, None);
        dispatch_text_input_batch(presenter, id, &packet.0, None, Some(&packet))
    } else {
        presenter.with_event_context(|root, cx| root.handle_text_input_command(cx, &command))
    };
    (handled, focus_redraw || redraw)
}

/// Ancestors may block the action. An ignored action must stop at the
/// modal instead of falling through to a page handler.
fn scoped_action<E: Element>(
    root: &mut E,
    cx: &mut EventContext<'_>,
    scope: Option<ElementId>,
    action: &ActionId,
) -> bool {
    in_overlay(root, cx, scope, |root, cx| {
        root.dispatch_action(cx, action).is_handled()
    })
}

fn current_accessibility_node<E: Element>(
    presenter: &mut Presenter<E>,
    id: ElementId,
    request: &AccessibilityRequest,
    retained_tree: Option<&AccessibilityTree>,
    platform: &str,
) -> Option<(AccessibilityNode, Option<ElementId>)> {
    let release = matches!(request, AccessibilityRequest::Focus(false));
    // Only a blur that cannot move focus may cross a modal boundary.
    let harmless_blur = release && presenter.focused_element() != Some(id);
    let scope = if harmless_blur {
        None
    } else {
        presenter.with_input_scene(Presenter::<E>::accessibility_modal)
    };
    let published = retained_tree.and_then(|tree| {
        if !harmless_blur && tree.modal_scope != scope {
            return None;
        }
        let (node, in_scope) = tree.find_scoped(id, scope)?;
        (in_scope && request.supported_by(node)).then_some(node)
    });
    if retained_tree.is_some() {
        match published {
            // Preserve the runner's last successful publication on the page.
            Some(node) if scope.is_none() => return Some((node.clone(), None)),
            None if presenter.focused_element() != Some(id) => return None,
            _ => {}
        }
    }

    // Validate the current target through its ancestors. A rejected action
    // alone is not grounds to blur a valid scroll area or dialog opener.
    let mut cx = AccessibilityContext::new(presenter.focused_element());
    cx.request_target = retained_tree.map(|_| id);
    let live = presenter
        .accessibility_snapshot(&cx, scope)
        .inspect_err(|err| {
            log::error!("failed to validate {platform} accessibility request: {err}");
        })
        .ok()?;
    let Some((node, in_scope)) = live
        .find_scoped(id, scope)
        .filter(|(node, _)| release || node.a11y_enabled())
    else {
        if presenter.focused_element() == Some(id) {
            presenter.set_focused_element(None);
            sync_accessibility_focus(presenter);
        }
        return None;
    };
    if !in_scope || !request.supported_by(node) {
        return None;
    }
    let node = if retained_tree.is_some() {
        published?
    } else {
        node
    };
    Some((node.clone(), scope))
}

fn sync_accessibility_focus<E: Element>(presenter: &mut Presenter<E>) -> bool {
    let action = ActionId::custom(crate::core::action::SYNC_ACCESSIBILITY_FOCUS_ACTION);
    presenter
        .with_event_context(|root, cx| root.dispatch_action(cx, &action))
        .1
}

#[cfg(test)]
mod tests {
    use super::AccessibilityRequest::{Action, Focus, ReplaceSelectedText, SetTextSelection};
    use super::*;
    use crate::advanced_ui::{Button, dialog};
    use crate::core::geometry::Size;
    use crate::elements::{div, input};
    use std::cell::Cell;
    use std::rc::Rc;

    const ACTIVATE: AccessibilityRequest = Action {
        action: AccessibilityAction::Activate,
        value: None,
    };

    fn button(id: ElementId, clicked: &Rc<Cell<Option<ElementId>>>) -> Button {
        let clicked = Rc::clone(clicked);
        Button::new("Save")
            .id(id)
            .on_click(move || clicked.set(Some(id)))
    }

    fn activate(
        presenter: &mut Presenter<impl Element>,
        tree: &AccessibilityTree,
        id: ElementId,
    ) -> bool {
        dispatch_accessibility_request(presenter, id, &ACTIVATE, Some(tree), "test").0
    }

    #[test]
    fn denied_page_focus_during_open_preserves_the_dialog_opener() {
        use crate::core::app::AppContext;
        use crate::core::event::{KeyCode, KeyEvent, Modifiers};

        let page = ElementId::new();
        let owner = ElementId::new();
        let inner = ElementId::new();
        let view = |open| {
            div().child(Button::new("Open").id(page)).child(
                dialog("Edit", Button::new("Save").id(inner))
                    .id(owner)
                    .open(open),
            )
        };
        let size = Size::new(600.0, 400.0);
        let mut presenter = Presenter::with_root(size, view(false));
        presenter.set_focused_element(Some(page));
        presenter.layout(size).unwrap();
        presenter.paint();
        let published = presenter.accessibility_tree().unwrap();

        *presenter.root_mut() = view(true);
        presenter.layout(size).unwrap();
        assert!(
            !dispatch_accessibility_request(
                &mut presenter,
                page,
                &Focus(true),
                Some(&published),
                "test"
            )
            .0
        );
        let pending = presenter.focused_element();
        presenter.paint();
        presenter.sync_modal_focus(Some(page));
        assert_eq!(presenter.focused_element(), Some(inner));
        let escape = KeyEvent::new(KeyCode::Escape, Modifiers::none());
        assert!(
            presenter
                .dispatch_key_event(&mut AppContext::new(), &escape)
                .0
        );
        presenter.paint();
        presenter.sync_modal_focus(Some(inner));
        assert!(presenter.scene().overlays().is_empty());
        assert_eq!(
            (pending, presenter.focused_element()),
            (Some(page), Some(page))
        );
    }

    #[test]
    fn denied_scroll_at_the_end_keeps_the_scroll_view_focused() {
        let id = ElementId::new();
        let scroll = crate::elements::scroll_view()
            .child(div().w(100.0).h(140.0).flex_shrink(0.0))
            .id(id)
            .w(100.0)
            .h(100.0)
            .accessibility_label("Results");
        let size = Size::new(600.0, 400.0);
        let mut presenter = Presenter::with_root(size, dialog("Edit", scroll));
        presenter.layout(size).unwrap();
        presenter.paint();
        let published = presenter.accessibility_tree().unwrap();
        let forward = Action {
            action: AccessibilityAction::ScrollForward,
            value: None,
        };
        let mut send = || {
            dispatch_accessibility_request(&mut presenter, id, &forward, Some(&published), "test").0
        };
        assert!(send());
        assert!(!send());
        let live = presenter.accessibility_tree().unwrap();
        let position = live.find(id).unwrap().a11y_scroll_position().unwrap();
        assert_eq!(
            (position.offset_y(), presenter.focused_element()),
            (40.0, Some(id))
        );
    }

    #[test]
    fn denied_publication_does_not_block_a_still_valid_modal_button() {
        let owner = ElementId::new();
        let target = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let modal = || dialog("Edit", button(target, &clicked)).id(owner);
        let size = Size::new(600.0, 400.0);
        let mut presenter = Presenter::with_root(size, div().child(modal()));
        presenter.layout(size).unwrap();
        presenter.paint();
        let published = presenter.accessibility_tree().unwrap();

        *presenter.root_mut() = div().child(input()).child(modal());
        presenter.layout(size).unwrap();
        presenter.paint();
        assert!(presenter.accessibility_tree().is_err());
        let handled = activate(&mut presenter, &published, target);
        assert_eq!((handled, clicked.get()), (true, Some(target)));

        // The same failure cannot bypass a newly inactive ancestor.
        clicked.set(None);
        *presenter.root_mut() = div().child(input()).child(
            crate::advanced_ui::toolbar("Tools")
                .read_only(true)
                .child(modal()),
        );
        presenter.layout(size).unwrap();
        assert!(!activate(&mut presenter, &published, target));
        assert_eq!((clicked.get(), presenter.focused_element()), (None, None));
    }

    #[test]
    fn denied_publication_cannot_move_a_modal_permission_to_the_page() {
        let target = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let size = Size::new(600.0, 400.0);
        let mut presenter =
            Presenter::with_root(size, div().child(dialog("Edit", button(target, &clicked))));
        presenter.layout(size).unwrap();
        presenter.paint();
        let published = presenter.accessibility_tree().unwrap();

        *presenter.root_mut() = div().child(input()).child(button(target, &clicked));
        presenter.layout(size).unwrap();
        presenter.paint();
        assert!(presenter.scene().overlays().is_empty());
        assert!(presenter.accessibility_tree().is_err());
        let handled = activate(&mut presenter, &published, target);
        assert_eq!((handled, clicked.get()), (false, None));
    }

    #[test]
    fn denied_retained_action_clears_a_disabled_removed_or_hidden_target() {
        let owner = ElementId::new();
        let target = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let save = || button(target, &clicked);
        let modal = |content| dialog("Edit", content).id(owner);
        let size = Size::new(600.0, 400.0);
        let mut presenter = Presenter::with_root(size, div().child(modal(div().child(save()))));
        presenter.layout(size).unwrap();
        presenter.paint();
        let published = presenter.accessibility_tree().unwrap();

        for content in [
            div().child(save().disabled(true)),
            div(),
            div().child(dialog("Hidden", save()).open(false)),
        ] {
            *presenter.root_mut() = div().child(input()).child(modal(content));
            presenter.layout(size).unwrap();
            presenter.set_focused_element(Some(target));
            assert!(!activate(&mut presenter, &published, target));
            assert_eq!((presenter.focused_element(), clicked.get()), (None, None));
        }
    }

    #[test]
    fn first_unpublished_request_uses_the_modal_before_its_first_paint() {
        let page = ElementId::new();
        let target = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let root = div()
            .child(button(page, &clicked))
            .child(dialog("Edit", button(target, &clicked)));
        let size = Size::new(600.0, 400.0);
        let mut presenter = Presenter::with_root(size, root);
        presenter.layout(size).unwrap();
        assert!(presenter.scene().overlays().is_empty());
        let mut send =
            |id| dispatch_accessibility_request(&mut presenter, id, &ACTIVATE, None, "test").0;
        assert!(!send(page));
        assert!(send(target));
        assert_eq!(clicked.get(), Some(target));
    }

    #[test]
    fn retained_modal_in_an_unpainted_list_row_does_not_block_the_visible_row() {
        use crate::elements::{VirtualListHandle, virtual_list};

        let page = ElementId::new();
        let owner = ElementId::new();
        let inner = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let clicks = Rc::clone(&clicked);
        let handle = VirtualListHandle::new();
        let list = virtual_list(&handle, 2, 40.0, move |row| match row {
            0 => div().child(button(page, &clicks)),
            _ => div().child(dialog("Edit", button(inner, &clicks)).id(owner)),
        })
        .w(300.0)
        .h(40.0);
        let size = Size::new(300.0, 40.0);
        let mut presenter = Presenter::with_root(size, list);
        presenter.layout(size).unwrap();
        presenter.paint();
        assert_eq!(presenter.root().built_rows(), 0..2);
        assert!(presenter.root().contains_id(owner));
        assert!(presenter.scene().overlays().is_empty());
        let published = presenter.accessibility_tree().unwrap();

        for _ in 0..2 {
            clicked.set(None);
            presenter.layout(size).unwrap();
            let handled = activate(&mut presenter, &published, page);
            assert_eq!((handled, clicked.get()), (true, Some(page)));
        }

        // Scrolling the prebuilt dialog into view now really covers the page.
        handle.scroll_to(40.0);
        presenter.layout(size).unwrap();
        clicked.set(None);
        assert!(!activate(&mut presenter, &published, page));
        assert_eq!(clicked.get(), None);
        presenter.paint();
        assert_eq!(presenter.scene().overlays().last().unwrap().owner, owner);
        let published = presenter.accessibility_tree().unwrap();
        assert!(activate(&mut presenter, &published, inner));
        assert_eq!(clicked.get(), Some(inner));
    }

    #[test]
    fn retained_modal_cannot_receive_a_click_after_another_dialog_moves_above_it() {
        let a = ElementId::new();
        let b = ElementId::new();
        let target = ElementId::new();
        let other = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let lower = || dialog("A", button(other, &clicked)).id(a);
        let upper = || dialog("B", button(target, &clicked)).id(b);
        let size = Size::new(600.0, 400.0);

        for reorder in [true, false] {
            clicked.set(None);
            let mut root = div();
            if reorder {
                root = root.child(lower());
            }
            let mut presenter = Presenter::with_root(size, root.child(upper()));
            presenter.layout(size).unwrap();
            presenter.paint();
            assert_eq!(presenter.scene().overlays().last().unwrap().owner, b);
            let published = presenter.accessibility_tree().unwrap();

            *presenter.root_mut() = div().child(upper()).child(lower());
            presenter.layout(size).unwrap();
            let handled = activate(&mut presenter, &published, target);
            assert_eq!((handled, clicked.get()), (false, None));
            presenter.paint();
            assert_eq!(presenter.scene().overlays().last().unwrap().owner, a);
            let published = presenter.accessibility_tree().unwrap();
            assert!(!activate(&mut presenter, &published, target));
            assert!(activate(&mut presenter, &published, other));
            assert_eq!(clicked.get(), Some(other));
        }
    }

    #[test]
    fn retained_modal_activation_of_a_disabled_button_never_falls_through_to_the_page() {
        let owner = ElementId::new();
        let target = ElementId::new();
        let page = Rc::new(Cell::new(false));
        let view = |disabled| {
            let page = Rc::clone(&page);
            div()
                .child(div().on_action(StandardAction::Activate, move || page.set(true)))
                .child(dialog("Edit", Button::new("Save").id(target).disabled(disabled)).id(owner))
        };
        let size = Size::new(600.0, 400.0);
        let mut presenter = Presenter::with_root(size, view(false));
        presenter.layout(size).unwrap();
        presenter.paint();
        let published = presenter.accessibility_tree().unwrap();
        *presenter.root_mut() = view(true);
        presenter.layout(size).unwrap();
        let handled = activate(&mut presenter, &published, target);
        assert_eq!((handled, page.get()), (false, false));
        assert_eq!(presenter.focused_element(), None);

        // Even an action ignored during delivery must stop at the dialog.
        presenter.set_focused_element(Some(target));
        let (handled, _) = presenter.with_event_context(|root, cx| {
            scoped_action(root, cx, Some(owner), &StandardAction::Activate.into())
        });
        assert_eq!((handled, page.get()), (false, false));
    }

    #[test]
    fn queued_activation_cannot_cross_a_dialog_boundary_during_rebuild() {
        let owner = ElementId::new();
        let target = ElementId::new();
        let other = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let view = |open, inside| {
            let (page, content) = if inside {
                (other, target)
            } else {
                (target, other)
            };
            div().child(button(page, &clicked)).child(
                dialog("Edit", button(content, &clicked))
                    .id(owner)
                    .open(open),
            )
        };
        let size = Size::new(600.0, 400.0);
        // (dialog open, target inside) before and after rebuilding.
        for (before, after) in [
            ((true, true), (true, false)),   // Moved out.
            ((true, false), (true, true)),   // Moved in.
            ((false, false), (true, false)), // Newly covered.
            ((true, true), (false, false)),  // Dialog closed before paint.
        ] {
            clicked.set(None);
            let mut presenter = Presenter::with_root(size, view(before.0, before.1));
            presenter.layout(size).unwrap();
            presenter.paint();
            presenter.sync_modal_focus(None);
            let published = presenter.accessibility_tree().unwrap();

            // A frame dispatches queued actions after layout but before paint.
            *presenter.root_mut() = view(after.0, after.1);
            presenter.layout(size).unwrap();
            assert_eq!(
                (activate(&mut presenter, &published, target), clicked.get()),
                (false, None),
                "{before:?} -> {after:?}"
            );

            // After closing and publishing again, the page button is usable.
            *presenter.root_mut() = view(false, false);
            presenter.layout(size).unwrap();
            presenter.paint();
            presenter.sync_modal_focus(None);
            let published = presenter.accessibility_tree().unwrap();
            assert!(activate(&mut presenter, &published, target));
            assert_eq!(clicked.get(), Some(target));
        }
    }

    #[test]
    fn screen_reader_requests_stay_in_the_topmost_modal() {
        let page = ElementId::new();
        let outer = ElementId::new();
        let inner = ElementId::new();
        let confirm = ElementId::new();
        let clicked = Rc::new(Cell::new(None));
        let field = |id| input().id(id).accessibility_label("Name").value("old");
        let top = dialog(
            "Confirm",
            div().child(field(inner)).child(button(confirm, &clicked)),
        );
        let root = div()
            .child(button(page, &clicked))
            .child(dialog("Edit", div().child(field(outer)).child(top)));
        let size = Size::new(600.0, 400.0);
        let mut presenter = Presenter::with_root(size, root);
        presenter.layout(size).expect("dialog layout");
        presenter.paint();
        presenter.sync_modal_focus(None);
        assert_eq!(presenter.focused_element(), Some(inner));
        let published = presenter.accessibility_tree().unwrap();
        let change = Action {
            action: AccessibilityAction::SetValue,
            value: Some("new".into()),
        };

        // The page is still visible to a reader, even if the painted dialog
        // hasn't made it into the last published tree yet.
        let page_only = AccessibilityTree::new(vec![published.find(page).unwrap().clone()]);
        for tree in [Some(&published), None, Some(&page_only)] {
            let mut send = |id, request| {
                dispatch_accessibility_request(&mut presenter, id, request, tree, "test").0
            };
            // A delayed blur of the page must leave the dialog's focus intact.
            assert!(send(page, &Focus(false)));
            let results = [
                send(page, &Focus(true)),
                send(page, &ACTIVATE),
                send(outer, &change),
                send(
                    outer,
                    &SetTextSelection {
                        anchor: 0,
                        focus: 1,
                    },
                ),
                send(outer, &ReplaceSelectedText("X".into())),
            ];
            let current = presenter.accessibility_tree().unwrap();
            let value = current.find(outer).unwrap().a11y_value();
            assert_eq!(
                (results, clicked.get(), value, presenter.focused_element()),
                ([false; 5], None, Some("old"), Some(inner))
            );
        }

        let mut send = |id, request| {
            dispatch_accessibility_request(&mut presenter, id, request, Some(&published), "test").0
        };
        assert!(send(confirm, &Focus(true)));
        assert!(send(confirm, &ACTIVATE));
        assert_eq!(clicked.get(), Some(confirm));
        assert!(send(inner, &change));
        assert!(send(inner, &Focus(false)));
        assert_eq!(presenter.focused_element(), None);
        let current = presenter.accessibility_tree().unwrap();
        assert_eq!(current.find(inner).unwrap().a11y_value(), Some("new"));
    }

    #[test]
    fn retained_modal_respects_an_inactive_toolbar_after_rebuild() {
        use crate::advanced_ui::toolbar;

        let owner = ElementId::new();
        let save = ElementId::new();
        let field = ElementId::new();
        let size = Size::new(600.0, 400.0);
        let clicked = Rc::new(Cell::new(None));
        let view = |disabled, read_only| {
            let content = div()
                .child(button(save, &clicked))
                .child(input().id(field).accessibility_label("Name").value("old"));
            div().child(
                toolbar("Tools")
                    .disabled(disabled)
                    .read_only(read_only)
                    .child(dialog("Edit", content).id(owner)),
            )
        };
        let mut presenter = Presenter::with_root(size, view(false, false));
        presenter.layout(size).unwrap();
        presenter.paint();
        let published = presenter.accessibility_tree().unwrap();
        let set = Action {
            action: AccessibilityAction::SetValue,
            value: Some("new".into()),
        };
        let observed = [(true, false), (false, true)].map(|(disabled, read_only)| {
            *presenter.root_mut() = view(disabled, read_only);
            presenter.layout(size).unwrap();
            clicked.set(None);
            presenter.set_focused_element(None);
            let mut send = |id, request| {
                dispatch_accessibility_request(
                    &mut presenter,
                    id,
                    request,
                    Some(&published),
                    "test",
                )
                .0
            };
            let handled = [
                send(save, &Focus(true)),
                send(save, &ACTIVATE),
                send(field, &set),
                send(
                    field,
                    &SetTextSelection {
                        anchor: 0,
                        focus: 1,
                    },
                ),
                send(field, &ReplaceSelectedText("X".into())),
            ];
            let live = presenter.accessibility_tree().unwrap();
            assert!(!live.find(field).unwrap().a11y_enabled());
            let unchanged = live.find(field).unwrap().a11y_value() == Some("old");
            (
                handled,
                clicked.get(),
                unchanged,
                presenter.focused_element(),
            )
        });
        assert_eq!(observed, [([false; 5], None, true, None); 2]);

        // Re-enabling the toolbar cannot grant an action the reader never saw.
        let inactive = presenter.accessibility_tree().unwrap();
        *presenter.root_mut() = view(false, false);
        presenter.layout(size).unwrap();
        assert!(!activate(&mut presenter, &inactive, save));
        assert_eq!(clicked.get(), None);
        assert!(activate(&mut presenter, &published, save));
        assert_eq!(clicked.get(), Some(save));
        assert!(
            dispatch_accessibility_request(&mut presenter, field, &set, Some(&published), "test").0
        );
        assert_eq!(
            presenter.root().text_input_snapshot(field).unwrap().text(),
            "new"
        );
    }
}

#[cfg(test)]
mod custom_modal_tests;
#[cfg(test)]
mod editing_tests;
