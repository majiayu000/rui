use super::model::{Tab, validate_selected_tab, validate_tabs};
use crate::advanced_ui::state::{IndexedInteractionState, InteractionState, require_non_empty};
use crate::advanced_ui::tokens::{ControlSize, Theme};
use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityError, AccessibilityNode,
    AccessibilityRole,
};
use crate::core::action::{ActionId, ActionOutcome, StandardAction};
use crate::core::color::Color;
use crate::core::event::{KeyCode, KeyEvent, Modifiers};
use crate::core::geometry::{Bounds, Edges, Point};
use crate::core::style::{Corners, Style};
use crate::elements::element::StableId;
use crate::elements::element::{
    Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind,
    style_to_taffy,
};
use crate::renderer::Primitive;
use crate::renderer::text::BaseDirection;
use std::any::TypeId;
use taffy::prelude::*;

type TabChangeHandler = Box<dyn Fn(&str)>;

pub struct TabList {
    id: StableId,
    tabs: Vec<Tab>,
    selected: String,
    accessibility_label: Option<String>,
    size: ControlSize,
    theme: Theme,
    state: InteractionState,
    indexed_state: IndexedInteractionState,
    style: Style,
    on_change: Option<TabChangeHandler>,
}

impl TabList {
    pub fn new<I, T>(tabs: I, selected: impl Into<String>) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<Tab>,
    {
        let tabs: Vec<Tab> = tabs.into_iter().map(Into::into).collect();
        let selected = selected.into();
        validate_tabs(&tabs, &selected);

        let theme = Theme::default();
        let mut style = Style::new();
        style.border.radius = Corners::top(theme.control_radius());

        Self {
            id: StableId::new(),
            tabs,
            selected,
            accessibility_label: None,
            size: ControlSize::default(),
            theme,
            state: InteractionState::default(),
            indexed_state: IndexedInteractionState::default(),
            style,
            on_change: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn selected(mut self, value: impl Into<String>) -> Self {
        let value = value.into();
        validate_selected_tab(&self.tabs, &value);
        self.selected = value;
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self.style.border.radius = Corners::top(self.theme.control_radius());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.state.set_disabled(disabled);
        if disabled {
            self.indexed_state.clear();
        }
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.state.set_read_only(read_only);
        if read_only {
            self.indexed_state.clear();
        }
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.state.set_invalid(invalid);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        require_non_empty(&label, "tab list accessibility label must not be empty");
        self.accessibility_label = Some(label);
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&str) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }

    pub fn selected_value(&self) -> &str {
        &self.selected
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn hovered_index(&self) -> Option<usize> {
        self.indexed_state.hovered_index()
    }

    pub fn pressed_index(&self) -> Option<usize> {
        self.indexed_state.pressed_index()
    }

    pub fn interaction_state(&self) -> InteractionState {
        self.state
    }

    pub(crate) fn selected_index(&self) -> usize {
        self.tabs
            .iter()
            .position(|tab| tab.value == self.selected)
            .expect("tab list selected value must match a tab")
    }

    pub(crate) fn selected_tab_label(&self) -> &str {
        self.tabs[self.selected_index()].label()
    }

    fn tab_width(&self, cx: &mut LayoutContext) -> f32 {
        self.tabs
            .iter()
            .map(|tab| {
                [
                    self.theme.typography.label_weight,
                    self.theme.typography.selected_weight,
                ]
                .into_iter()
                .map(|weight| self.theme.measure_label(cx, &tab.label, self.size, weight))
                .fold(0.0, f32::max)
                    + self.theme.horizontal_padding(self.size) * 2.0
            })
            .fold(72.0, f32::max)
    }

    fn tab_bounds(&self, bounds: Bounds, index: usize) -> Bounds {
        let width = bounds.width() / self.tabs.len() as f32;
        Bounds::from_xywh(
            bounds.x() + index as f32 * width,
            bounds.y(),
            width,
            bounds.height(),
        )
    }

    fn enabled_index_at(&self, bounds: Bounds, position: Point) -> Option<usize> {
        if !bounds.contains(position) {
            return None;
        }
        let width = bounds.width() / self.tabs.len() as f32;
        let index = ((position.x - bounds.x()) / width).floor() as usize;
        (index < self.tabs.len() && !self.tabs[index].disabled).then_some(index)
    }

    fn select_index(&mut self, index: usize, cx: &mut EventContext) -> bool {
        if !self.state.can_activate() || self.tabs[index].disabled {
            return false;
        }

        let focus_was_on_tab = cx
            .focused_id()
            .is_some_and(|focused| self.tabs.iter().any(|tab| tab.id.get() == focused));
        if self.tabs[index].value != self.selected {
            self.selected = self.tabs[index].value.clone();
            if let Some(handler) = &self.on_change {
                handler(&self.selected);
            }
            cx.announce_accessibility_action(
                self.tabs[index].id.get(),
                format!("{} tab selected", self.tabs[index].label),
            );
            cx.request_redraw();
        }
        if focus_was_on_tab {
            cx.request_focus(Some(self.tabs[index].id.get()));
        }
        true
    }

    fn next_enabled_index(&self, from: usize, direction: isize) -> Option<usize> {
        let len = self.tabs.len();
        for offset in 1..=len {
            let candidate = if direction >= 0 {
                (from + offset) % len
            } else {
                (from + len - (offset % len)) % len
            };
            if !self.tabs[candidate].disabled {
                return Some(candidate);
            }
        }
        None
    }

    fn first_enabled_index(&self) -> Option<usize> {
        self.tabs.iter().position(|tab| !tab.disabled)
    }

    fn last_enabled_index(&self) -> Option<usize> {
        self.tabs.iter().rposition(|tab| !tab.disabled)
    }

    fn handles_keyboard(&self, cx: &EventContext) -> bool {
        cx.focused_id()
            .map(|id| id == self.id.get() || self.tabs.iter().any(|tab| tab.id.get() == id))
            .unwrap_or(false)
    }
}

impl crate::advanced_ui::transient::PressState for TabList {
    fn press_state(
        &mut self,
    ) -> (
        StableId,
        &mut crate::advanced_ui::state::InteractionState,
        Option<&mut crate::advanced_ui::state::IndexedInteractionState>,
    ) {
        (self.id, &mut self.state, Some(&mut self.indexed_state))
    }

    fn same_item(&self, previous: &Self, index: usize) -> bool {
        let (Some(tab), Some(old)) = (self.tabs.get(index), previous.tabs.get(index)) else {
            return false;
        };
        // Automatic ids are assigned during layout, after reconciliation.
        let explicit_id = |id: StableId| id.is_explicit().then_some(id);
        !tab.disabled
            && tab.value == old.value
            && tab.label == old.label
            && explicit_id(tab.id) == explicit_id(old.id)
    }
}

impl Element for TabList {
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
        // Tab ids the app did not set follow the list's stable id.
        let parent = self.id.get();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            tab.id.adopt(ElementId::derived(
                parent,
                index as u64,
                TypeId::of::<Tab>(),
            ));
        }
        let mut style = style_to_taffy(&self.style);
        style.size.width = Dimension::Length(self.tab_width(cx) * self.tabs.len() as f32);
        style.size.height = Dimension::Length(self.theme.control_height(self.size));

        match cx.new_leaf(style) {
            Ok(node) => node,
            Err(err) => panic!("failed to create advanced tab list layout node: {}", err),
        }
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.register_hit_region(self.id.get(), bounds);
        paint_tab_list_rule(cx, bounds, self.state.invalid(), self.theme);

        for (index, tab) in self.tabs.iter().enumerate() {
            let tab_bounds = self.tab_bounds(bounds, index);
            cx.register_hit_region(tab.id.get(), tab_bounds);
            self.paint_tab(cx, tab, index, tab_bounds);
        }
    }

    fn accessibility(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Option<AccessibilityNode>, AccessibilityError> {
        let label =
            self.accessibility_label
                .as_deref()
                .ok_or(AccessibilityError::MissingLabel {
                    role: AccessibilityRole::TabList,
                })?;
        let mut node =
            AccessibilityNode::label_required(self.id.get(), AccessibilityRole::TabList, label)?
                // Announced as the selected tab's visible label.
                .value_required(
                    self.tabs
                        .iter()
                        .find(|tab| tab.value == self.selected)
                        .map_or(self.selected.as_str(), |tab| tab.label.as_str()),
                )?
                .with_enabled(!self.state.disabled())
                .with_read_only(self.state.read_only())
                .with_invalid(self.state.invalid())
                .with_focused(cx.a11y_has_focus(self.id.get()));

        for tab in &self.tabs {
            let tab_enabled = !self.state.disabled() && !tab.disabled;
            let mut child = AccessibilityNode::label_required(
                tab.id.get(),
                AccessibilityRole::Tab,
                &tab.label,
            )?
            .value_required(&tab.value)?
            .with_selected(tab.value == self.selected)
            .with_enabled(tab_enabled)
            .with_read_only(self.state.read_only())
            .with_invalid(self.state.invalid())
            .with_focused(cx.a11y_has_focus(tab.id.get()));
            if self.state.can_activate() && !tab.disabled {
                child = child.with_action(AccessibilityAction::Activate);
            }
            node = node.with_child(child);
        }

        Ok(Some(node))
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        // Honor EventContext hit_clip so clipped ScrollView children cannot
        // activate from press/release outside the visible viewport.
        let index = if cx.contains_pointer(event.position) {
            self.enabled_index_at(cx.bounds(), event.position)
        } else {
            None
        };
        match event.kind {
            PointerEventKind::Move => {
                self.indexed_state.update_hover(index, cx, self.state);
                false
            }
            PointerEventKind::Down => {
                if !crate::advanced_ui::state::is_primary_button(event.button) {
                    return false;
                }
                if index.is_some() && self.state.can_activate() {
                    cx.request_focus(Some(self.id.get()));
                }
                self.indexed_state.press(index, cx, self.state)
            }
            PointerEventKind::Up => {
                if !crate::advanced_ui::state::is_primary_button(event.button) {
                    return false;
                }
                let release = self.indexed_state.release(index, cx, self.state);
                if release.activated {
                    return release
                        .released_index
                        .map(|released| self.select_index(released, cx))
                        .unwrap_or(false);
                }
                false
            }
        }
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        if !self.state.can_activate() || !self.handles_keyboard(cx) {
            return false;
        }
        if event.modifiers != Modifiers::none() {
            return false;
        }

        let selected = self.selected_index();
        let target = match event.key {
            KeyCode::ArrowRight | KeyCode::ArrowDown => self.next_enabled_index(selected, 1),
            KeyCode::ArrowLeft | KeyCode::ArrowUp => self.next_enabled_index(selected, -1),
            KeyCode::Home => self.first_enabled_index(),
            KeyCode::End => self.last_enabled_index(),
            KeyCode::Enter | KeyCode::Space => Some(selected),
            _ => None,
        };

        match target {
            Some(index) => self.select_index(index, cx),
            None => false,
        }
    }

    fn handle_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        if !matches!(action, ActionId::Standard(StandardAction::Activate)) {
            return ActionOutcome::Ignored;
        }
        let Some(index) = cx
            .focused_id()
            .and_then(|focused| self.tabs.iter().position(|tab| tab.id.get() == focused))
        else {
            return ActionOutcome::Ignored;
        };
        if self.select_index(index, cx) {
            ActionOutcome::handled("advanced_ui.tab_list")
        } else {
            ActionOutcome::Ignored
        }
    }

    fn any_virtual_id(&self, matches: &mut dyn FnMut(ElementId) -> bool) -> bool {
        self.tabs.iter().any(|item| matches(item.id.get()))
    }
}

impl TabList {
    fn paint_tab(&self, cx: &mut PaintContext, tab: &Tab, index: usize, bounds: Bounds) {
        let selected = tab.value == self.selected;
        let hovered = self.indexed_state.hovered_index() == Some(index);
        let pressed = self.indexed_state.pressed_index() == Some(index);
        let focused = !self.state.disabled()
            && !tab.disabled
            && (cx.is_focused(tab.id.get()) || (selected && cx.is_focused(self.id.get())));
        let mut tab_state = self.state;
        tab_state.set_selected(selected);
        tab_state.set_hovered(hovered && !tab.disabled);
        tab_state.set_pressed(pressed && !tab.disabled);
        tab_state.set_focused(focused);
        if tab.disabled {
            tab_state.set_disabled(true);
        }

        if selected || hovered || focused {
            let tab_background = if selected {
                self.theme.colors.surface
            } else {
                self.theme.surface_color_for_state(tab_state.into())
            };
            let tab_border = if focused {
                self.theme.state.focus_ring
            } else if selected {
                self.theme
                    .state_border_color(self.state.into(), self.theme.colors.border)
            } else {
                Color::TRANSPARENT
            };
            cx.paint(Primitive::Quad {
                bounds,
                background: tab_background.to_rgba(),
                border_color: tab_border.to_rgba(),
                border_widths: if focused {
                    Edges::all(2.0)
                } else if selected {
                    Edges::all(1.0)
                } else {
                    Edges::ZERO
                },
                corner_radii: Corners::top(self.theme.control_radius()),
            });
        }

        let text = if selected {
            self.theme.colors.primary.rest.background
        } else {
            self.theme.colors.text
        };
        cx.paint(Primitive::Text {
            bounds,
            content: tab.label.clone().into(),
            color: if tab.disabled {
                text.with_alpha(0.5)
            } else {
                text
            }
            .to_rgba(),
            font_size: self.theme.text_size(self.size),
            font_weight: if selected {
                self.theme.typography.selected_weight
            } else {
                self.theme.typography.label_weight
            },
            font_family: None,
            font_features: Default::default(),
            line_height: self.theme.typography.line_height,
            align: crate::elements::text::TextAlign::Center,
            direction: BaseDirection::Auto,
        });
    }
}

fn paint_tab_list_rule(cx: &mut PaintContext, bounds: Bounds, invalid: bool, theme: Theme) {
    cx.paint(Primitive::Quad {
        bounds,
        background: Color::TRANSPARENT.to_rgba(),
        border_color: theme
            .validation_border_color(invalid, theme.colors.border)
            .to_rgba(),
        border_widths: Edges {
            top: 0.0,
            right: 0.0,
            bottom: 1.0,
            left: 0.0,
        },
        corner_radii: Corners::ZERO,
    });
}
