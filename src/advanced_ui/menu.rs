use crate::advanced_ui::state::{
    IndexedInteractionState, InteractionState, is_primary_button, require_non_empty,
};
use crate::advanced_ui::tokens::{ControlSize, ControlState, Theme};
use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityError, AccessibilityNode,
    AccessibilityRole,
};
use crate::core::action::{ActionId, ActionOutcome, StandardAction};
use crate::core::color::Color;
use crate::core::event::{Cursor, KeyCode, KeyEvent, Modifiers};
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

const MENU_PADDING: f32 = 6.0;
const MENU_MIN_WIDTH: f32 = 160.0;

type MenuSelectHandler = Box<dyn Fn(&str)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    value: String,
    label: String,
    disabled: bool,
}

impl MenuItem {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        let value = value.into();
        let label = label.into();
        require_non_empty(&value, "menu item value must not be empty");
        require_non_empty(&label, "menu item label must not be empty");

        Self {
            value,
            label,
            disabled: false,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn is_disabled(&self) -> bool {
        self.disabled
    }
}

impl From<(&str, &str)> for MenuItem {
    fn from((value, label): (&str, &str)) -> Self {
        Self::new(value, label)
    }
}

pub struct Menu {
    id: StableId,
    label: String,
    items: Vec<MenuItem>,
    item_ids: Vec<ElementId>,
    /// Kept only until layout can check where focus was before a rebuild.
    previous_item_ids: Vec<ElementId>,
    selected: Option<String>,
    size: ControlSize,
    theme: Theme,
    state: InteractionState,
    indexed_state: IndexedInteractionState,
    style: Style,
    on_select: Option<MenuSelectHandler>,
}

impl Menu {
    pub fn new<I, M>(label: impl Into<String>, items: I) -> Self
    where
        I: IntoIterator<Item = M>,
        M: Into<MenuItem>,
    {
        let label = label.into();
        require_non_empty(&label, "menu accessibility label must not be empty");
        let items: Vec<MenuItem> = items.into_iter().map(Into::into).collect();
        validate_items(&items);
        let item_ids = items.iter().map(|_| ElementId::new()).collect();

        let theme = Theme::default();
        let mut style = Style::new();
        style.border.radius = Corners::all(theme.control_radius());

        Self {
            id: StableId::new(),
            label,
            items,
            item_ids,
            previous_item_ids: Vec::new(),
            selected: None,
            size: ControlSize::default(),
            theme,
            state: InteractionState::default(),
            indexed_state: IndexedInteractionState::default(),
            style,
            on_select: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        // A popup may publish its items before its first layout.
        self.assign_item_ids();
        self
    }

    fn assign_item_ids(&mut self) {
        // A replacement at the same index must not inherit a focused command.
        // Include position because a menu can contain repeated values.
        for (index, id) in self.item_ids.iter_mut().enumerate() {
            let item = &self.items[index];
            // Hash byte slices so the lengths distinguish trailing NULs from padding.
            let key = ElementId::key(&(
                index,
                item.value().as_bytes(),
                item.label().as_bytes(),
                item.is_disabled(),
            ));
            *id = ElementId::derived(self.id.get(), key.0, TypeId::of::<MenuItem>());
        }
    }

    pub fn selected(mut self, value: impl Into<String>) -> Self {
        let value = value.into();
        validate_selected(&self.items, &value);
        self.selected = Some(value);
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self.style.border.radius = Corners::all(self.theme.control_radius());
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

    pub fn on_select(mut self, handler: impl Fn(&str) + 'static) -> Self {
        self.on_select = Some(Box::new(handler));
        self
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub(crate) fn item_ids(&self) -> &[ElementId] {
        &self.item_ids
    }

    pub fn selected_value(&self) -> Option<&str> {
        self.selected.as_deref()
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

    fn preferred_width(&self, cx: &mut LayoutContext) -> f32 {
        self.items
            .iter()
            .map(|item| {
                [
                    self.theme.typography.label_weight,
                    self.theme.typography.selected_weight,
                ]
                .into_iter()
                .map(|weight| self.theme.measure_label(cx, &item.label, self.size, weight))
                .fold(0.0, f32::max)
                    + self.theme.horizontal_padding(self.size) * 2.0
                    + MENU_PADDING * 2.0
            })
            .fold(MENU_MIN_WIDTH, f32::max)
    }

    fn item_height(&self) -> f32 {
        self.theme.control_height(self.size)
    }

    fn index_at(&self, bounds: Bounds, position: Point) -> Option<usize> {
        if !bounds.contains(position) {
            return None;
        }
        let top = bounds.y() + MENU_PADDING;
        let bottom = bounds.y() + bounds.height() - MENU_PADDING;
        if position.y < top || position.y >= bottom {
            return None;
        }
        let index = ((position.y - top) / self.item_height()).floor() as usize;
        (index < self.items.len()).then_some(index)
    }

    fn can_activate_index(&self, index: usize) -> bool {
        self.state.can_activate() && !self.items[index].disabled
    }

    pub(crate) fn activate_index(&mut self, index: usize, cx: &EventContext) -> bool {
        if !self.can_activate_index(index) {
            return false;
        }

        let value = self.items[index].value.clone();
        let label = self.items[index].label.clone();
        self.selected = Some(value.clone());
        if let Some(handler) = &self.on_select {
            handler(&value);
        }
        cx.announce_accessibility_action(self.id.get(), format!("{label} selected"));
        cx.request_redraw();
        true
    }

    /// Highlight `index` as the pointer or the keyboard would.
    pub(crate) fn highlight(&mut self, index: Option<usize>, cx: &EventContext) {
        self.indexed_state.update_hover(index, cx, self.state);
    }

    pub(super) fn reconcile_transient_state(&mut self, previous: &mut Self) {
        let same = self.id.is_explicit() == previous.id.is_explicit()
            && (!self.id.is_explicit() || self.id == previous.id);
        if same && self.state.can_activate() {
            self.previous_item_ids = std::mem::take(&mut previous.item_ids);
        }
    }

    pub(super) fn layout_for_owner(&mut self, owner: ElementId, cx: &mut LayoutContext) -> NodeId {
        if !self.id.is_explicit() {
            self.assign_item_ids();
        }
        if self.state.disabled() && cx.focused.is_some_and(|id| self.contains_id(id)) {
            cx.focused = None;
        }
        let previous = std::mem::take(&mut self.previous_item_ids);
        if let Some(focused) = cx.focused
            && previous.contains(&focused)
            && !self.contains_id(focused)
        {
            // A different command must not inherit the removed row's focus.
            self.indexed_state.clear();
            cx.focused = Some(owner);
        }
        let mut style = style_to_taffy(&self.style);
        style.size.width = Dimension::Length(self.preferred_width(cx));
        style.size.height =
            Dimension::Length(self.item_height() * self.items.len() as f32 + MENU_PADDING * 2.0);

        cx.new_leaf(style)
            .unwrap_or_else(|err| panic!("failed to create advanced menu layout node: {err}"))
    }

    /// For keyboard focus on the control, use its highlight. A screen reader
    /// can instead put focus on a particular row, even without a highlight.
    pub(super) fn keyboard_index(&self, owner: ElementId, cx: &EventContext) -> Option<usize> {
        if !cx.is_focused(Some(owner))
            && let Some(focused) = cx.focused_id()
            && let Some(index) = self.item_ids.iter().position(|id| *id == focused)
        {
            return Some(index);
        }
        self.hovered_index()
    }

    pub(super) fn highlight_from_keyboard(
        &mut self,
        owner: ElementId,
        index: Option<usize>,
        cx: &mut EventContext,
    ) -> bool {
        self.highlight(index, cx);
        if let Some(index) = index
            && !cx.is_focused(Some(owner))
        {
            cx.request_focus(Some(self.item_ids[index]));
        }
        index.is_some()
    }

    fn handle_focused_key(&mut self, cx: &mut EventContext, key: KeyCode) -> bool {
        let owner = self.id.get();
        let next = match key {
            KeyCode::ArrowDown => {
                self.next_enabled_index(self.keyboard_index(owner, cx), MenuDirection::Forward)
            }
            KeyCode::ArrowUp => {
                self.next_enabled_index(self.keyboard_index(owner, cx), MenuDirection::Backward)
            }
            KeyCode::Home => self.next_enabled_index(None, MenuDirection::Forward),
            KeyCode::End => self.next_enabled_index(None, MenuDirection::Backward),
            KeyCode::Enter | KeyCode::Space => {
                return self
                    .keyboard_index(owner, cx)
                    .is_some_and(|index| self.activate_index(index, cx));
            }
            KeyCode::Escape if self.hovered_index().is_some() && cx.is_escape_target(owner) => {
                self.indexed_state.clear();
                cx.request_redraw();
                return true;
            }
            _ => return false,
        };
        self.highlight_from_keyboard(owner, next, cx)
    }

    pub(crate) fn next_enabled_index(
        &self,
        from: Option<usize>,
        direction: MenuDirection,
    ) -> Option<usize> {
        if self.items.iter().all(|item| item.disabled) {
            return None;
        }

        let len = self.items.len();
        let start = match (from, direction) {
            (Some(index), MenuDirection::Forward) => (index + 1) % len,
            (Some(index), MenuDirection::Backward) => (index + len - 1) % len,
            (None, MenuDirection::Forward) => 0,
            (None, MenuDirection::Backward) => len - 1,
        };

        for offset in 0..len {
            let index = match direction {
                MenuDirection::Forward => (start + offset) % len,
                MenuDirection::Backward => (start + len - offset) % len,
            };
            if !self.items[index].disabled {
                return Some(index);
            }
        }
        None
    }
    pub(crate) fn estimated_height(&self) -> f32 {
        self.item_height() * self.items.len() as f32 + MENU_PADDING * 2.0
    }
}

impl crate::advanced_ui::transient::PressState for Menu {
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
        self.items
            .get(index)
            .is_some_and(|item| !item.disabled && Some(item) == previous.items.get(index))
    }
}

impl Element for Menu {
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
        self.layout_for_owner(self.id.get(), cx)
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.register_hit_region(self.id.get(), bounds);

        let mut container_state: ControlState = self.state.into();
        container_state.focused = cx.is_focused(self.id.get()) && !container_state.disabled;

        cx.paint(Primitive::Quad {
            bounds,
            background: self.theme.colors.surface.to_rgba(),
            border_color: self
                .theme
                .state_border_color(container_state, self.theme.colors.border)
                .to_rgba(),
            border_widths: Edges::all(if container_state.focused { 2.0 } else { 1.0 }),
            corner_radii: self.style.border.radius,
        });

        let text_padding = self.theme.horizontal_padding(self.size);
        for index in 0..self.items.len() {
            let item_bounds = Bounds::from_xywh(
                bounds.x() + MENU_PADDING,
                bounds.y() + MENU_PADDING + index as f32 * self.item_height(),
                (bounds.width() - MENU_PADDING * 2.0).max(0.0),
                self.item_height(),
            );
            cx.register_accessibility_region(self.item_ids[index], item_bounds);
            let hovered = self.indexed_state.hovered_index() == Some(index);
            let selected = self.selected.as_deref() == Some(self.items[index].value());
            let disabled = self.state.disabled() || self.items[index].disabled;
            let focused = !disabled && cx.is_focused(self.item_ids[index]);

            if hovered || selected || focused {
                let item_background = if hovered && selected {
                    self.theme.colors.primary.rest.background.with_alpha(0.24)
                } else if selected {
                    self.theme.colors.primary.rest.background.with_alpha(0.14)
                } else if hovered {
                    self.theme.surface_color_for_state(ControlState {
                        hovered: true,
                        ..self.state.into()
                    })
                } else {
                    Color::TRANSPARENT
                };
                let (border, border_widths) = if focused {
                    (self.theme.state.focus_ring, Edges::all(2.0))
                } else {
                    (Color::TRANSPARENT, Edges::ZERO)
                };
                cx.paint(Primitive::Quad {
                    bounds: item_bounds,
                    background: item_background.to_rgba(),
                    border_color: border.to_rgba(),
                    border_widths,
                    corner_radii: Corners::all(self.theme.control_radius()),
                });
            }

            let text_bounds = Bounds::from_xywh(
                item_bounds.x() + text_padding,
                item_bounds.y(),
                (item_bounds.width() - text_padding * 2.0).max(0.0),
                item_bounds.height(),
            );
            cx.paint(Primitive::Text {
                bounds: text_bounds,
                content: self.items[index].label.clone().into(),
                color: self
                    .theme
                    .colors
                    .text
                    .with_alpha(if disabled { 0.5 } else { 1.0 })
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
                align: crate::elements::text::TextAlign::Left,
                direction: BaseDirection::Auto,
            });
        }
    }

    fn accessibility(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Option<AccessibilityNode>, AccessibilityError> {
        let mut node =
            AccessibilityNode::label_required(self.id.get(), AccessibilityRole::Menu, &self.label)?
                .with_enabled(!self.state.disabled())
                .with_read_only(self.state.read_only())
                .with_invalid(self.state.invalid())
                .with_focused(cx.a11y_has_focus(self.id.get()));
        if let Some(selected) = &self.selected {
            node = node.with_value(selected.clone());
        }

        for (item, id) in self.items.iter().zip(self.item_ids.iter().copied()) {
            let selected = self.selected.as_deref() == Some(item.value());
            let enabled = !self.state.disabled() && !item.disabled;
            let mut child =
                AccessibilityNode::label_required(id, AccessibilityRole::MenuItem, &item.label)?
                    .value_required(&item.value)?
                    .with_selected(selected)
                    .with_enabled(enabled)
                    .with_read_only(self.state.read_only())
                    .with_invalid(self.state.invalid())
                    .with_focused(cx.a11y_has_focus(id));
            if enabled && !self.state.read_only() {
                child = child.with_action(AccessibilityAction::Activate);
            }
            node = node.with_child(child);
        }

        Ok(Some(node))
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let inside = cx.contains_pointer(event.position);
        // Gate index hits on hit_clip as well — index_at uses layout bounds only.
        let raw_index = if inside {
            self.index_at(cx.bounds(), event.position)
        } else {
            None
        };
        let index = raw_index.filter(|&i| !self.items[i].disabled);
        match event.kind {
            PointerEventKind::Move => {
                self.indexed_state.update_hover(index, cx, self.state);
                if raw_index.is_some() && index.is_none() {
                    cx.set_cursor(Cursor::NotAllowed);
                }
                false
            }
            PointerEventKind::Down => {
                if !is_primary_button(event.button) {
                    return false;
                }
                if inside && self.state.can_activate() {
                    cx.request_focus(Some(self.id.get()));
                }
                self.indexed_state.press(index, cx, self.state) || inside
            }
            PointerEventKind::Up => {
                if !is_primary_button(event.button) {
                    return false;
                }
                let release = self.indexed_state.release(index, cx, self.state);
                if release.activated
                    && let Some(index) = release.released_index
                {
                    return self.activate_index(index, cx);
                }
                inside
            }
        }
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        if !self.state.can_activate() || !self.has_keyboard_focus(cx) {
            self.indexed_state.clear();
            return false;
        }
        if event.modifiers != Modifiers::none()
            || (event.is_repeat && matches!(event.key, KeyCode::Enter | KeyCode::Space))
        {
            return false;
        }
        self.handle_focused_key(cx, event.key)
    }

    fn handle_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        let key = match action {
            ActionId::Standard(StandardAction::MoveDown) => KeyCode::ArrowDown,
            ActionId::Standard(StandardAction::MoveUp) => KeyCode::ArrowUp,
            ActionId::Standard(StandardAction::Activate) => KeyCode::Enter,
            ActionId::Standard(StandardAction::Cancel) => KeyCode::Escape,
            _ => return ActionOutcome::Ignored,
        };
        if self.state.can_activate()
            && self.has_keyboard_focus(cx)
            && self.handle_focused_key(cx, key)
        {
            ActionOutcome::handled("advanced_ui.menu")
        } else {
            ActionOutcome::Ignored
        }
    }

    fn contains_id(&self, id: ElementId) -> bool {
        self.id.get() == id || self.item_ids.contains(&id)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum MenuDirection {
    Forward,
    Backward,
}

fn validate_items(items: &[MenuItem]) {
    if items.is_empty() {
        panic!("menu requires at least one item");
    }
}

fn validate_selected(items: &[MenuItem], selected: &str) {
    if !items.iter().any(|item| item.value == selected) {
        panic!("menu selected value must match an item");
    }
}

impl Menu {
    fn has_keyboard_focus(&self, cx: &EventContext) -> bool {
        cx.focused_id()
            .is_some_and(|focused| self.contains_id(focused))
    }
}

pub fn menu<I, M>(label: impl Into<String>, items: I) -> Menu
where
    I: IntoIterator<Item = M>,
    M: Into<MenuItem>,
{
    Menu::new(label, items)
}

#[cfg(test)]
#[path = "menu_tests.rs"]
mod tests;
