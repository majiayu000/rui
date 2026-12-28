use crate::advanced_ui::state::{InteractionState, require_non_empty};
use crate::advanced_ui::tokens::{ControlSize, Theme};
use crate::core::ElementId;
use crate::core::accessibility::{AccessibilityContext, AccessibilityError, AccessibilityNode};
use crate::core::action::{
    ActionId, ActionOutcome, SYNC_ACCESSIBILITY_FOCUS_ACTION, StandardAction,
};
use crate::core::geometry::{Bounds, Edges, Size};
use crate::core::style::{Corners, Style};
use crate::core::text_editing::{TextInputCommand, TextInputEvent, TextInputSnapshot};
use crate::elements::element::StableId;
use crate::elements::element::{
    AnyElement, Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind,
};
use crate::elements::overlay::{Align, Placement, Side, place_anchored};
use crate::renderer::text::BaseDirection;
use crate::renderer::text::{TextMeasureCache, TextRequest};
use crate::renderer::{Overlay, Primitive};
use taffy::prelude::NodeId;

pub struct Tooltip {
    id: StableId,
    child: AnyElement,
    content: String,
    theme: Theme,
    state: InteractionState,
    /// The content's width in the tooltip font, measured before paint.
    content_width: Option<f32>,
}

impl Tooltip {
    pub fn new(child: impl Into<AnyElement>, content: impl Into<String>) -> Self {
        let content = content.into();
        require_non_empty(&content, "tooltip content must not be empty");

        Self {
            id: StableId::new(),
            child: child.into(),
            content,
            theme: Theme::default(),
            state: InteractionState::default(),
            content_width: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn is_visible(&self) -> bool {
        self.state.hovered()
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.state.set_disabled(disabled);
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.state.set_read_only(read_only);
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self
    }

    pub fn interaction_state(&self) -> InteractionState {
        self.state
    }

    pub(crate) fn reconcile_transient_state(&mut self, previous: &Self) {
        let same = self.id.is_explicit() == previous.id.is_explicit()
            && (!self.id.is_explicit() || self.id == previous.id);
        if same && self.state.can_activate() {
            self.state.set_hovered(previous.state.hovered());
            if self.content == previous.content && self.theme == previous.theme {
                self.content_width = previous.content_width;
            }
        }
    }
}

impl Element for Tooltip {
    fn children(&self) -> &[AnyElement] {
        std::slice::from_ref(&self.child)
    }
    fn children_mut(&mut self) -> &mut [AnyElement] {
        std::slice::from_mut(&mut self.child)
    }

    fn id(&self) -> Option<ElementId> {
        Some(self.id.get())
    }

    fn stable_id_mut(&mut self) -> Option<&mut StableId> {
        Some(&mut self.id)
    }

    fn style(&self) -> &Style {
        self.child.style()
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        self.child.layout(cx)
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.register_hit_region(self.id.get(), bounds);
        self.child.paint(cx);

        if self.state.hovered()
            && let Some(content_width) = self.content_width
        {
            let font_size = self.theme.text_size(ControlSize::Small);
            let padding = self.theme.control_gap();
            let width = content_width.ceil() + padding * 2.0;
            let height = (font_size * self.theme.typography.line_height + padding).max(20.0);
            // Above the child, below it when there is no room above.
            let tooltip_bounds = place_anchored(
                bounds,
                Size::new(width, height),
                cx.window(),
                Placement::new(Side::Top, Align::Start, padding),
            );
            let content = self.content.clone();
            let theme = self.theme;
            cx.paint_overlay(
                Overlay::tooltip(self.id.get(), tooltip_bounds),
                tooltip_bounds,
                |cx| paint_bubble(cx, tooltip_bounds, content, font_size, theme),
            );
        }
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        self.child.refresh_text_geometry(text_measurer);
        if !self.state.hovered() {
            return;
        }
        let request = TextRequest::new(
            &self.content,
            self.theme.text_size(ControlSize::Small),
            self.theme.typography.label_weight,
            None,
            self.theme.typography.line_height,
        );
        self.content_width = match text_measurer.measure_single_line(request) {
            Ok(metrics) => Some(metrics.size.width),
            Err(err) => {
                // Not shown at a guessed size: a box too small for its text.
                log::error!(
                    "tooltip {:?} text could not be measured: {err:?}",
                    self.content
                );
                None
            }
        };
    }

    fn accessibility_nodes(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Vec<AccessibilityNode>, AccessibilityError> {
        let nodes = self.child.accessibility_nodes(cx)?;
        if self.state.can_activate() {
            return Ok(nodes);
        }
        Ok(nodes
            .into_iter()
            .map(|node| node.with_inherited_inactive(self.state.read_only()))
            .collect())
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        match event.kind {
            PointerEventKind::Move => {
                let inside = cx.contains_pointer(event.position);
                if !self.state.can_activate() {
                    if self.state.hovered() {
                        self.state.clear_transient();
                        cx.request_redraw();
                    }
                    return false;
                }
                if self.state.hovered() != inside {
                    self.state.set_hovered(inside);
                    cx.request_redraw();
                }
            }
            PointerEventKind::Down => {
                if self.state.hovered() {
                    self.state.set_hovered(false);
                    cx.request_redraw();
                }
            }
            PointerEventKind::Up => {}
        }

        if !self.state.can_activate() {
            return false;
        }

        let hit_target = cx.hit_target();
        let previous_hit_target = cx.previous_hit_target();
        cx.set_hit_target(None);
        cx.set_previous_hit_target(None);
        let handled = self.child.handle_pointer_event(cx, event);
        cx.set_hit_target(hit_target);
        cx.set_previous_hit_target(previous_hit_target);
        handled
    }

    fn handle_scroll_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::ScrollEvent,
    ) -> bool {
        if self.state.hovered() {
            self.state.set_hovered(false);
            cx.request_redraw();
        }
        self.child.handle_scroll_event(cx, event)
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        if !self.state.can_activate() {
            return false;
        }
        if event.key == crate::core::event::KeyCode::Escape && self.state.hovered() {
            self.state.set_hovered(false);
            cx.request_redraw();
        }
        self.child.handle_key_event(cx, event)
    }

    fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        // Focus synchronization is lifecycle cleanup, not an input action.
        if !self.state.can_activate()
            && !matches!(action, ActionId::Custom(name) if name == SYNC_ACCESSIBILITY_FOCUS_ACTION)
        {
            return ActionOutcome::Ignored;
        }
        if matches!(action, ActionId::Standard(StandardAction::Cancel)) && self.state.hovered() {
            self.state.set_hovered(false);
            cx.request_redraw();
        }
        self.child.dispatch_action(cx, action)
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        (self.state.can_activate() || matches!(event, TextInputEvent::CancelComposition))
            && self.child.handle_text_input_event(cx, event)
    }

    fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        (self.state.can_activate() || matches!(command, TextInputCommand::CancelComposition))
            && self.child.handle_text_input_command(cx, command)
    }

    fn text_input_snapshot(&self, focused: ElementId) -> Option<TextInputSnapshot> {
        self.state
            .can_activate()
            .then(|| self.child.text_input_snapshot(focused))
            .flatten()
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) {
            self.state.clear_transient();
        }
        self.child.handle_window_event(event)
    }

    fn contains_id(&self, id: ElementId) -> bool {
        self.id.get() == id || self.child.contains_id(id)
    }
}

fn paint_bubble(
    cx: &mut PaintContext,
    bounds: Bounds,
    content: String,
    font_size: f32,
    theme: Theme,
) {
    cx.paint(Primitive::Quad {
        bounds,
        background: theme.colors.tooltip_background.to_rgba(),
        border_color: crate::core::color::Color::TRANSPARENT.to_rgba(),
        border_widths: Edges::ZERO,
        corner_radii: Corners::all(theme.control_radius()),
    });
    cx.paint(Primitive::Text {
        bounds,
        content: content.into(),
        color: theme.colors.tooltip_text.to_rgba(),
        font_size,
        font_weight: theme.typography.label_weight,
        font_family: None,
        font_features: Default::default(),
        line_height: theme.typography.line_height,
        align: crate::elements::text::TextAlign::Center,
        direction: BaseDirection::Auto,
    });
}

pub fn tooltip(child: impl Into<AnyElement>, content: impl Into<String>) -> Tooltip {
    Tooltip::new(child, content)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::advanced_ui::{button, container};
    use crate::core::event::MouseButton;
    use crate::core::geometry::Point;
    use crate::elements::element::PointerEvent;
    use std::cell::Cell;
    use std::rc::Rc;
    use taffy::TaffyTree;

    #[test]
    fn advanced_ui_tooltip_tracks_hover_state() {
        let mut tooltip = Tooltip::new(container().w(40.0).h(20.0), "Details");
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut cx = EventContext::new(
            Bounds::from_xywh(0.0, 0.0, 40.0, 20.0),
            &taffy,
            &mut focused,
        );

        tooltip.handle_pointer_event(
            &mut cx,
            &PointerEvent {
                kind: PointerEventKind::Move,
                position: Point::new(4.0, 4.0),
                button: None,
            },
        );
        assert!(tooltip.is_visible());
        assert!(tooltip.interaction_state().hovered());
        assert!(cx.redraw_requested());
    }

    #[test]
    fn advanced_ui_tooltip_disabled_does_not_dispatch_child_activation() {
        let clicked = Rc::new(Cell::new(false));
        let clicked_ref = Rc::clone(&clicked);
        let mut tooltip = Tooltip::new(
            button("Open").on_click(move || clicked_ref.set(true)),
            "Open details",
        )
        .disabled(true);
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut cx = EventContext::new(
            Bounds::from_xywh(0.0, 0.0, 80.0, 32.0),
            &taffy,
            &mut focused,
        );

        assert!(!tooltip.handle_pointer_event(
            &mut cx,
            &PointerEvent {
                kind: PointerEventKind::Down,
                position: Point::new(4.0, 4.0),
                button: Some(MouseButton::Left),
            },
        ));
        assert!(!tooltip.handle_pointer_event(
            &mut cx,
            &PointerEvent {
                kind: PointerEventKind::Up,
                position: Point::new(4.0, 4.0),
                button: Some(MouseButton::Left),
            },
        ));
        assert!(!clicked.get());
    }

    #[test]
    #[should_panic(expected = "tooltip content must not be empty")]
    fn advanced_ui_tooltip_rejects_empty_content() {
        drop(Tooltip::new(container(), " "));
    }
}
