//! Routing the actions chosen from native menus through the presented tree.

use super::Presenter;
use crate::core::action::route_action;
use crate::core::app::AppContext;
use crate::elements::Element;
use crate::renderer::Scene;

impl<E> Presenter<E>
where
    E: Element,
{
    /// Route the actions chosen from menus since the last frame to the focused
    /// element, then the app's action handlers. Returns whether the tree asked
    /// for a redraw or handled one.
    pub(crate) fn dispatch_menu_actions(&mut self, context: &mut AppContext) -> bool {
        let mut redraw = false;
        for action in context.take_menu_actions() {
            let overlays = self.with_input_scene(Scene::overlay_stack);
            let (handled, redraw_requested) = self.with_event_context(|root, event_cx| {
                event_cx.set_overlays(overlays);
                route_action(root, context, event_cx, &action)
            });
            if !handled {
                log::error!("menu action {action:?} had no handler");
            }
            redraw |= handled || redraw_requested;
        }
        redraw
    }
}

#[test]
fn menu_paste_does_not_reach_the_page_below_a_new_modal() {
    use crate::advanced_ui::dialog;
    use crate::core::action::StandardAction;
    use crate::core::text_editing::ClipboardItem;
    use crate::core::{ElementId, Size};
    use crate::elements::{div, input};

    let page = ElementId::new();
    let field = ElementId::new();
    let view = |open| {
        div()
            .child(input().id(page).accessibility_label("Page"))
            .child(dialog("Edit", input().id(field).accessibility_label("Name")).open(open))
    };
    let size = Size::new(400.0, 200.0);
    let mut p = Presenter::with_root(size, view(false));
    p.layout(size).unwrap();
    p.paint();
    p.set_focused_element(Some(page));

    let mut app = AppContext::new();
    app.write_to_clipboard(ClipboardItem::new_string("paste"))
        .unwrap();
    app.queue_menu_action(StandardAction::Paste.into());
    *p.root_mut() = view(true);
    p.layout(size).unwrap();
    p.dispatch_menu_actions(&mut app);
    assert_eq!(p.root().text_input_snapshot(page).unwrap().text(), "");

    p.paint();
    p.sync_modal_focus(Some(page));
    assert_eq!(p.focused_element(), Some(field));
    app.queue_menu_action(StandardAction::Paste.into());
    assert!(p.dispatch_menu_actions(&mut app));
    assert_eq!(p.root().text_input_snapshot(field).unwrap().text(), "paste");
}
