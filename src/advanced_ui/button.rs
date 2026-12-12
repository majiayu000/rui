use crate::advanced_ui::state::{InteractionState, is_primary_button, require_non_empty};
use crate::advanced_ui::tokens::{
    CONTROL_RADIUS, ControlSize, ControlState, ControlVariant, Theme,
};
use crate::core::{ElementId, SharedStr};
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityError, AccessibilityNode,
    AccessibilityRole,
};
use crate::core::action::{ActionId, ActionOutcome, StandardAction};
use crate::core::event::{Cursor, KeyCode, KeyEvent, Modifiers};
use crate::core::geometry::Edges;
use crate::core::style::{Corners, Style};
use crate::elements::element::{
    Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind, StableId,
    style_to_taffy,
};
use crate::renderer::Primitive;
use crate::renderer::text::BaseDirection;
use taffy::prelude::*;

pub struct Button {
    id: StableId,
    label: SharedStr,
    accessibility_label: Option<String>,
    variant: ControlVariant,
    size: ControlSize,
    theme: Option<Box<Theme>>,
    state: InteractionState,
    style: Style,
    cached_width: Option<f32>,
    on_click: Option<Box<dyn Fn()>>,
}

impl Button {
    pub fn new(label: impl Into<String>) -> Self {
        let label_str = label.into();
        require_non_empty(&label_str, "advanced button label must not be empty");
        let label = if label_str.len() <= 38 {
            SharedStr::from(label_str.as_str())
        } else {
            SharedStr::from(std::sync::Arc::<str>::from(label_str))
        };

        let mut style = Style::new();
        style.border.radius = Corners::all(CONTROL_RADIUS);

        Self {
            id: StableId::new(),
            label,
            accessibility_label: None,
            variant: ControlVariant::default(),
            size: ControlSize::default(),
            theme: None,
            state: InteractionState::default(),
            style,
            cached_width: None,
            on_click: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn variant(mut self, variant: ControlVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn primary(self) -> Self {
        self.variant(ControlVariant::Primary)
    }

    pub fn secondary(self) -> Self {
        self.variant(ControlVariant::Secondary)
    }

    pub fn outline(self) -> Self {
        self.variant(ControlVariant::Outline)
    }

    pub fn ghost(self) -> Self {
        self.variant(ControlVariant::Ghost)
    }

    pub fn danger(self) -> Self {
        self.variant(ControlVariant::Danger)
    }

    pub fn success(self) -> Self {
        self.variant(ControlVariant::Success)
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self.cached_width = None;
        self
    }

    pub fn small(self) -> Self {
        self.size(ControlSize::Small)
    }

    pub fn large(self) -> Self {
        self.size(ControlSize::Large)
    }

    /// Overrides the theme's control radius.
    pub fn rounded(mut self, radius: f32) -> Self {
        self.style.border.radius = Corners::all(radius);
        self
    }

    pub fn rounded_full(self) -> Self {
        self.rounded(9999.0)
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.style.border.radius = Corners::all(theme.control_radius());
        self.theme = Some(Box::new(theme));
        self.cached_width = None;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.state.set_disabled(disabled);
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.state.set_read_only(read_only);
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.state.set_invalid(invalid);
        self
    }

    pub fn on_click(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// What assistive technology reads instead of the visible label, for a
    /// button whose label is a glyph such as "×".
    pub fn accessibility_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        require_non_empty(
            &label,
            "advanced button accessibility label must not be empty",
        );
        self.accessibility_label = Some(label);
        self
    }

    fn spoken_label(&self) -> &str {
        self.accessibility_label.as_deref().unwrap_or(&self.label)
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn state(&self) -> ControlState {
        self.state.into()
    }

    pub fn interaction_state(&self) -> InteractionState {
        self.state
    }

    pub fn cursor(&self) -> Cursor {
        self.state.cursor()
    }

    #[inline]
    fn active_theme(&self) -> &Theme {
        match self.theme.as_deref() {
            Some(theme) => theme,
            None => Theme::default_ref(),
        }
    }

    #[inline]
    fn same_measure_theme(&self, other: &Button) -> bool {
        match (&self.theme, &other.theme) {
            (None, None) => true,
            _ => {
                let a = self.active_theme();
                let b = other.active_theme();
                a.typography.text_scale == b.typography.text_scale
                    && a.typography.control_weight == b.typography.control_weight
                    && a.typography.line_height == b.typography.line_height
                    && a.density.scale == b.density.scale
            }
        }
    }

    pub(crate) fn reuse_cached_width_from(&mut self, previous: &Button) {
        if self.cached_width.is_none()
            && previous.cached_width.is_some()
            && self.size == previous.size
            && self.same_measure_theme(previous)
            && self.label == previous.label
        {
            self.cached_width = previous.cached_width;
        }
    }

    fn preferred_width(&self, cx: &mut LayoutContext) -> f32 {
        let theme = self.active_theme();
        let text_width = theme.measure_label_ref(
            cx,
            &self.label,
            self.size,
            theme.typography.control_weight,
        );
        text_width + theme.horizontal_padding_ref(self.size) * 2.0
    }
}

impl crate::advanced_ui::transient::PressState for Button {
    fn press_state(
        &mut self,
    ) -> (
        StableId,
        &mut crate::advanced_ui::state::InteractionState,
        Option<&mut crate::advanced_ui::state::IndexedInteractionState>,
    ) {
        (self.id, &mut self.state, None)
    }
}

impl Element for Button {
    fn id(&self) -> Option<ElementId> {
        Some(self.id.get())
    }

    fn stable_id_mut(&mut self) -> Option<&mut StableId> {
        Some(&mut self.id)
    }

    fn style(&self) -> &Style {
        &self.style
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        let width = match self.cached_width {
            Some(width) => width,
            None => {
                let width = self.preferred_width(cx);
                self.cached_width = Some(width);
                width
            }
        };
        let height = self.active_theme().control_height_ref(self.size);
        let mut style = style_to_taffy(&self.style);
        style.size.width = Dimension::Length(width);
        style.size.height = Dimension::Length(height);
        match cx.new_leaf(style) {
            Ok(node) => node,
            Err(err) => panic!("failed to create advanced button layout node: {}", err),
        }
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.register_hit_region(self.id.get(), bounds);
        if cx.hit_collection {
            return;
        }

        let theme = self.active_theme();
        let mut state = self.state.control_state();
        state.focused = cx.is_focused(self.id.get()) && !state.disabled;
        let colors = theme.control_colors_ref(self.variant, state);
        let border_widths = if state.focused {
            Edges::all(2.0)
        } else if state.invalid || matches!(self.variant, ControlVariant::Outline) {
            Edges::all(1.0)
        } else {
            Edges::ZERO
        };

        cx.paint(Primitive::Quad {
            bounds,
            background: colors.background.to_rgba(),
            border_color: colors.border.to_rgba(),
            border_widths,
            corner_radii: self.style.border.radius,
        });

        cx.paint(Primitive::Text {
            bounds,
            content: self.label.clone(),
            color: colors.foreground.to_rgba(),
            font_size: theme.text_size_ref(self.size),
            font_weight: theme.typography.control_weight,
            font_family: None,
            font_features: Default::default(),
            line_height: theme.typography.line_height,
            align: crate::elements::text::TextAlign::Center,
            direction: BaseDirection::Auto,
        });
    }

    fn accessibility(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Option<AccessibilityNode>, AccessibilityError> {
        let mut node = AccessibilityNode::label_required(
            self.id.get(),
            AccessibilityRole::Button,
            self.spoken_label(),
        )?
        .with_enabled(!self.state.disabled())
        .with_read_only(self.state.read_only())
        .with_invalid(self.state.invalid())
        .with_focused(cx.a11y_has_focus(self.id.get()));
        if self.state.can_activate() {
            node = node.with_action(AccessibilityAction::Activate);
        }
        Ok(Some(node))
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let inside = cx.contains_pointer(event.position);
        match event.kind {
            PointerEventKind::Move => {
                self.state.update_hover_inside(inside, cx);
                false
            }
            PointerEventKind::Down => {
                if !is_primary_button(event.button) {
                    return false;
                }
                if self.state.press_inside(inside, cx) {
                    cx.request_focus(Some(self.id.get()));
                    true
                } else {
                    if !inside && cx.is_focused(Some(self.id.get())) {
                        cx.clear_focus();
                        cx.request_redraw();
                    }
                    false
                }
            }
            PointerEventKind::Up => {
                if !is_primary_button(event.button) {
                    return false;
                }
                let release = self.state.release_inside(inside, cx);
                if release.activated {
                    if let Some(handler) = &self.on_click {
                        handler();
                    }
                    cx.announce_accessibility_action(
                        self.id.get(),
                        format!("{} activated", self.spoken_label()),
                    );
                    true
                } else {
                    false
                }
            }
        }
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        // Activate on the initial key-down; native key-up never reaches elements.
        // Keep Space local to buttons so text inputs and app bindings retain it.
        if event.key == KeyCode::Space && event.modifiers == Modifiers::none() && !event.is_repeat {
            return self
                .dispatch_action(cx, &StandardAction::Activate.into())
                .is_handled();
        }
        false
    }

    fn handle_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        if !cx.is_focused(Some(self.id.get())) || !self.state.can_activate() {
            return ActionOutcome::Ignored;
        }

        match action {
            ActionId::Standard(StandardAction::Activate) => {
                if let Some(handler) = &self.on_click {
                    handler();
                }
                cx.announce_accessibility_action(
                    self.id.get(),
                    format!("{} activated", self.spoken_label()),
                );
                cx.request_redraw();
                ActionOutcome::handled("advanced_ui.button")
            }
            _ => ActionOutcome::Ignored,
        }
    }
}

pub fn button(label: impl Into<String>) -> Button {
    Button::new(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::MouseButton;
    use crate::core::geometry::{Bounds, Point, Size};
    use std::cell::Cell;
    use std::rc::Rc;
    use taffy::TaffyTree;

    fn event(kind: PointerEventKind, x: f32, y: f32) -> PointerEvent {
        PointerEvent {
            kind,
            position: Point::new(x, y),
            button: Some(MouseButton::Left),
        }
    }

    #[test]
    fn collecting_button_hits_does_not_emit_draw_primitives() {
        let id = ElementId::from(17);
        let bounds = Bounds::from_xywh(0.0, 0.0, 80.0, 36.0);
        let taffy = TaffyTree::<ElementId>::new();
        let mut scene = crate::renderer::Scene::new();
        let mut button = Button::new("Save").id(id);
        button.paint(&mut PaintContext::for_hit_collection(
            &mut scene, bounds, &taffy, bounds,
        ));
        assert_eq!(scene.hit_test(Point::new(4.0, 4.0)), Some(id));
        assert!(scene.primitives().is_empty());

        scene.clear();
        button.paint(&mut PaintContext::new(&mut scene, bounds, &taffy));
        assert_eq!(scene.hit_test(Point::new(4.0, 4.0)), Some(id));
        assert_eq!(scene.primitives().len(), 2);
    }

    #[test]
    fn advanced_ui_button_invokes_click_after_press_release() {
        let clicked = Rc::new(Cell::new(false));
        let clicked_ref = Rc::clone(&clicked);
        let mut button = Button::new("Save").on_click(move || clicked_ref.set(true));
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut cx = EventContext::new(
            Bounds::from_xywh(0.0, 0.0, 80.0, 36.0),
            &taffy,
            &mut focused,
        );

        assert!(button.handle_pointer_event(&mut cx, &event(PointerEventKind::Down, 4.0, 4.0)));
        assert!(button.state().pressed);
        assert!(button.handle_pointer_event(&mut cx, &event(PointerEventKind::Up, 4.0, 4.0)));
        assert!(clicked.get());
        assert!(!button.state().pressed);
    }

    #[test]
    fn advanced_ui_button_disabled_does_not_click() {
        let clicked = Rc::new(Cell::new(false));
        let clicked_ref = Rc::clone(&clicked);
        let mut button = Button::new("Save")
            .disabled(true)
            .on_click(move || clicked_ref.set(true));
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut cx = EventContext::new(
            Bounds::from_xywh(0.0, 0.0, 80.0, 36.0),
            &taffy,
            &mut focused,
        );

        assert!(!button.handle_pointer_event(&mut cx, &event(PointerEventKind::Down, 4.0, 4.0)));
        assert!(!button.handle_pointer_event(&mut cx, &event(PointerEventKind::Up, 4.0, 4.0)));
        assert!(!clicked.get());
        assert_eq!(button.cursor(), Cursor::NotAllowed);
    }

    #[test]
    fn advanced_ui_button_read_only_does_not_click() {
        let clicked = Rc::new(Cell::new(false));
        let clicked_ref = Rc::clone(&clicked);
        let mut button = Button::new("Save")
            .read_only(true)
            .on_click(move || clicked_ref.set(true));
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut cx = EventContext::new(
            Bounds::from_xywh(0.0, 0.0, 80.0, 36.0),
            &taffy,
            &mut focused,
        );

        assert!(!button.handle_pointer_event(&mut cx, &event(PointerEventKind::Down, 4.0, 4.0)));
        assert!(!button.handle_pointer_event(&mut cx, &event(PointerEventKind::Up, 4.0, 4.0)));
        assert!(!clicked.get());
        assert_eq!(button.cursor(), Cursor::Default);
    }

    #[test]
    fn advanced_ui_button_disabled_clears_hover_and_active() {
        let mut button = Button::new("Save");
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut cx = EventContext::new(
            Bounds::from_xywh(0.0, 0.0, 80.0, 36.0),
            &taffy,
            &mut focused,
        );

        button.handle_pointer_event(&mut cx, &event(PointerEventKind::Move, 4.0, 4.0));
        button.handle_pointer_event(&mut cx, &event(PointerEventKind::Down, 4.0, 4.0));
        assert!(button.interaction_state().hovered());
        assert!(button.interaction_state().pressed());

        button = button.disabled(true);

        assert!(!button.interaction_state().hovered());
        assert!(!button.interaction_state().pressed());
    }

    #[test]
    #[should_panic(expected = "advanced button label must not be empty")]
    fn advanced_ui_button_rejects_empty_label() {
        drop(Button::new(" "));
    }

    #[test]
    fn advanced_ui_button_layout_uses_control_size() {
        let mut button = Button::new("Save").size(ControlSize::Large);
        let mut taffy = TaffyTree::<ElementId>::new();
        let mut layout_cx = LayoutContext::new(&mut taffy, Size::new(200.0, 60.0));
        let node = button.layout(&mut layout_cx);

        if let Err(err) = taffy.compute_layout(
            node,
            taffy::Size {
                width: taffy::prelude::AvailableSpace::Definite(200.0),
                height: taffy::prelude::AvailableSpace::Definite(60.0),
            },
        ) {
            panic!("layout should compute: {}", err);
        }
        assert_eq!(
            taffy.layout(node).map(|layout| layout.size.height),
            Ok(44.0)
        );
    }

    #[test]
    fn advanced_ui_button_hover_respects_hit_clip() {
        let mut button = Button::new("Save");
        let taffy = TaffyTree::<ElementId>::new();
        let mut focused = None;
        let mut root = EventContext::new(
            Bounds::from_xywh(0.0, 0.0, 200.0, 200.0),
            &taffy,
            &mut focused,
        );
        // Layout bounds cover the full button, but hit_clip is only the top half.
        let mut cx = root.with_bounds_and_hit_clip(
            Bounds::from_xywh(0.0, 0.0, 80.0, 40.0),
            Bounds::from_xywh(0.0, 0.0, 80.0, 20.0),
        );

        let _ = button.handle_pointer_event(&mut cx, &event(PointerEventKind::Move, 10.0, 30.0));
        assert!(
            !button.interaction_state().hovered(),
            "move over clipped-away layout area must not set hover"
        );
        assert_eq!(cx.cursor(), None);

        let _ = button.handle_pointer_event(&mut cx, &event(PointerEventKind::Move, 10.0, 10.0));
        assert!(
            button.interaction_state().hovered(),
            "move inside hit_clip should set hover"
        );
        assert_eq!(cx.cursor(), Some(crate::core::event::Cursor::Pointer));
    }
}
