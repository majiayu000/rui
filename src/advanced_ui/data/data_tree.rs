use super::common::{
    DEFAULT_DATA_WIDTH, DataRowPaint, DataValueHandler, base_data_style, data_corners,
    index_at_row, paint_data_row, paint_surface, row_bounds, validate_dimension,
};
use crate::advanced_ui::state::{IndexedInteractionState, InteractionState, require_non_empty};
use crate::advanced_ui::tokens::{ControlSize, Theme};
use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityError, AccessibilityNode,
    AccessibilityRole,
};
use crate::core::action::{ActionId, ActionOutcome, StandardAction};
use crate::core::geometry::Point;
use crate::core::style::Style;
use crate::elements::element::StableId;
use crate::elements::element::{
    Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind,
    style_to_taffy,
};
use crate::elements::text::TextAlign;
use std::any::TypeId;
use std::collections::HashSet;
use taffy::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataTreeItem {
    id: StableId,
    value: String,
    label: String,
    detail: Option<String>,
    children: Vec<DataTreeItem>,
    expanded: bool,
    disabled: bool,
    read_only: bool,
    invalid: bool,
}

impl DataTreeItem {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        let value = value.into();
        let label = label.into();
        require_non_empty(&value, "data tree item value must not be empty");
        require_non_empty(&label, "data tree item label must not be empty");

        Self {
            id: StableId::new(),
            value,
            label,
            detail: None,
            children: Vec::new(),
            expanded: true,
            disabled: false,
            read_only: false,
            invalid: false,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        require_non_empty(&detail, "data tree item detail must not be empty");
        self.detail = Some(detail);
        self
    }

    pub fn child(mut self, child: impl Into<DataTreeItem>) -> Self {
        self.children.push(child.into());
        self
    }

    pub fn children<I, O>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = O>,
        O: Into<DataTreeItem>,
    {
        self.children.extend(children.into_iter().map(Into::into));
        self
    }

    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn child_items(&self) -> &[DataTreeItem] {
        &self.children
    }

    fn can_activate(&self) -> bool {
        !self.disabled && !self.read_only
    }
}

impl From<(&str, &str)> for DataTreeItem {
    fn from((value, label): (&str, &str)) -> Self {
        Self::new(value, label)
    }
}

type DataTreeToggleHandler = Box<dyn Fn(&str, bool)>;

pub struct DataTree {
    id: StableId,
    roots: Vec<DataTreeItem>,
    selected_value: Option<String>,
    accessibility_label: Option<String>,
    size: ControlSize,
    theme: Theme,
    row_height: f32,
    indent_width: f32,
    state: InteractionState,
    indexed_state: IndexedInteractionState,
    style: Style,
    on_select: Option<DataValueHandler>,
    on_toggle: Option<DataTreeToggleHandler>,
}

impl DataTree {
    pub fn new<I, O>(roots: I) -> Self
    where
        I: IntoIterator<Item = O>,
        O: Into<DataTreeItem>,
    {
        let theme = Theme::default();
        let size = ControlSize::default();
        let roots: Vec<DataTreeItem> = roots.into_iter().map(Into::into).collect();
        validate_unique_tree_values(&roots);
        Self {
            id: StableId::new(),
            roots,
            selected_value: None,
            accessibility_label: None,
            size,
            theme,
            row_height: theme.control_height(size),
            indent_width: 18.0,
            state: InteractionState::default(),
            indexed_state: IndexedInteractionState::default(),
            style: base_data_style(data_corners(theme).top_left),
            on_select: None,
            on_toggle: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        require_non_empty(&label, "data tree accessibility label must not be empty");
        self.accessibility_label = Some(label);
        self
    }

    pub fn selected(mut self, value: impl Into<String>) -> Self {
        let value = value.into();
        if !self
            .visible_items()
            .iter()
            .any(|visible| visible.item.value == value)
        {
            panic!("data tree selected value must match a visible item");
        }
        self.selected_value = Some(value);
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        self.row_height = self.theme.control_height(size);
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self.row_height = self.theme.control_height(self.size);
        self.style.border.radius = data_corners(self.theme);
        self
    }

    pub fn row_height(mut self, height: f32) -> Self {
        validate_dimension(
            height,
            "data tree row height must be finite and non-negative",
        );
        self.row_height = height;
        self
    }

    pub fn indent_width(mut self, width: f32) -> Self {
        validate_dimension(
            width,
            "data tree indent width must be finite and non-negative",
        );
        self.indent_width = width;
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        validate_dimension(width, "data tree width must be finite and non-negative");
        self.style.width = Some(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        validate_dimension(height, "data tree height must be finite and non-negative");
        self.style.height = Some(height);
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

    /// Called when a branch item is expanded or collapsed (`(value, expanded)`).
    pub fn on_toggle(mut self, handler: impl Fn(&str, bool) + 'static) -> Self {
        self.on_toggle = Some(Box::new(handler));
        self
    }

    fn set_item_expanded(
        &mut self,
        row: usize,
        value: &str,
        expanded: bool,
        cx: &EventContext,
    ) -> bool {
        fn toggle_in(items: &mut [DataTreeItem], value: &str, expanded: bool) -> Option<String> {
            for item in items {
                if item.value == value {
                    if item.children.is_empty() || item.expanded == expanded {
                        return None;
                    }
                    item.expanded = expanded;
                    return Some(item.label.clone());
                }
                if let Some(label) = toggle_in(&mut item.children, value, expanded) {
                    return Some(label);
                }
            }
            None
        }
        let Some(label) = toggle_in(&mut self.roots, value, expanded) else {
            return false;
        };
        // Keyboard disclosure also mutates the tree in place, without a rebuild.
        // Rows below the branch shift, and a pending click must not undo the toggle.
        let pressed = self.indexed_state.pressed_index();
        self.indexed_state
            .retain(|i| i < row || (i == row && pressed != Some(row)));
        if let Some(handler) = &self.on_toggle {
            handler(value, expanded);
        }
        let state_word = if expanded { "expanded" } else { "collapsed" };
        cx.announce_accessibility_action(self.id.get(), format!("{label} {state_word}"));
        if self.style.height.is_none() {
            cx.request_layout();
        } else {
            cx.request_redraw();
        }
        true
    }

    pub fn selected_value(&self) -> Option<&str> {
        self.selected_value.as_deref()
    }

    pub fn visible_item_count(&self) -> usize {
        visible_tree_item_count(&self.roots)
    }

    pub fn hovered_index(&self) -> Option<usize> {
        self.indexed_state.hovered_index()
    }

    fn visible_items(&self) -> Vec<VisibleTreeItem<'_>> {
        let mut visible = Vec::new();
        collect_visible_tree_items(&self.roots, 0, &mut visible);
        visible
    }

    // Hit testing and transient-state reconciliation need only one visible row.
    fn visible_item_at(&self, mut index: usize) -> Option<VisibleTreeItem<'_>> {
        fn find<'a>(
            items: &'a [DataTreeItem],
            depth: usize,
            index: &mut usize,
        ) -> Option<VisibleTreeItem<'a>> {
            for item in items {
                if *index == 0 {
                    return Some(VisibleTreeItem { item, depth });
                }
                *index -= 1;
                if item.expanded
                    && let Some(row) = find(&item.children, depth + 1, index)
                {
                    return Some(row);
                }
            }
            None
        }
        find(&self.roots, 0, &mut index)
    }

    fn index_at(&self, position: Point, bounds: crate::core::geometry::Bounds) -> Option<usize> {
        index_at_row(bounds, position, self.row_height, self.visible_item_count())
    }

    fn interactive_index(&self, index: Option<usize>) -> Option<usize> {
        index.filter(|&index| {
            self.state.can_activate()
                && self
                    .visible_item_at(index)
                    .is_some_and(|row| row.item.can_activate())
        })
    }

    fn select_item_id(&mut self, id: ElementId, cx: &EventContext) -> ActionOutcome {
        let Some((value, label)) = self
            .visible_items()
            .into_iter()
            .find(|visible| visible.item.id.get() == id && visible.item.can_activate())
            .map(|visible| (visible.item.value.clone(), visible.item.label.clone()))
        else {
            return ActionOutcome::Ignored;
        };
        if !self.state.can_activate() {
            return ActionOutcome::Ignored;
        }
        if self.selected_value.as_deref() != Some(value.as_str()) {
            self.selected_value = Some(value.clone());
            if let Some(handler) = &self.on_select {
                handler(&value);
            }
        }
        cx.announce_accessibility_action(self.id.get(), format!("{label} selected"));
        cx.request_redraw();
        ActionOutcome::handled("advanced_ui.data_tree")
    }
}

impl crate::advanced_ui::transient::PressState for DataTree {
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
        let (Some(new), Some(old)) = (self.visible_item_at(index), previous.visible_item_at(index))
        else {
            return false;
        };
        // Values are unique across the whole tree. Automatic ids are assigned
        // during layout, so only app-provided ids can be compared here.
        let explicit_id = |id: StableId| id.is_explicit().then_some(id);
        let (item, prior) = (new.item, old.item);
        new.depth == old.depth
            && item.can_activate()
            && item.value == prior.value
            && item.label == prior.label
            && explicit_id(item.id) == explicit_id(prior.id)
            && item.children.is_empty() == prior.children.is_empty()
            && (item.children.is_empty() || item.expanded == prior.expanded)
    }
}

impl Element for DataTree {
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
        // Item ids the app did not set follow the tree's stable id.
        adopt_item_ids(&mut self.roots, self.id.get());
        let mut style = style_to_taffy(&self.style);
        style.size.width = Dimension::Length(self.style.width.unwrap_or(DEFAULT_DATA_WIDTH));
        style.size.height = Dimension::Length(
            self.style
                .height
                .unwrap_or(self.row_height * self.visible_item_count() as f32),
        );
        cx.new_leaf(style)
            .expect("failed to create advanced data tree layout node")
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.register_hit_region(self.id.get(), bounds);
        paint_surface(
            cx,
            bounds,
            self.state.invalid(),
            self.state.disabled(),
            data_corners(self.theme),
            self.theme,
        );

        for (index, visible) in self.visible_items().iter().enumerate() {
            let Some(row_bounds) = row_bounds(bounds, self.row_height, index) else {
                continue;
            };
            cx.register_hit_region(visible.item.id.get(), row_bounds);
            let marker = tree_marker(visible.item);
            paint_data_row(
                cx,
                row_bounds,
                DataRowPaint {
                    label: visible.item.label(),
                    detail: visible.item.detail.as_deref(),
                    depth: visible.depth,
                    indent_width: self.indent_width,
                    marker,
                    selected: self.selected_value.as_deref() == Some(visible.item.value()),
                    hovered: self.indexed_state.hovered_index() == Some(index),
                    pressed: self.indexed_state.pressed_index() == Some(index),
                    disabled: self.state.disabled() || visible.item.disabled,
                    invalid: self.state.invalid() || visible.item.invalid,
                    size: self.size,
                    theme: self.theme,
                    align: TextAlign::Left,
                },
            );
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
                    role: AccessibilityRole::DataTree,
                })?;
        let mut node =
            AccessibilityNode::label_required(self.id.get(), AccessibilityRole::DataTree, label)?
                .with_enabled(!self.state.disabled())
                .with_read_only(self.state.read_only())
                .with_invalid(self.state.invalid())
                .with_focused(cx.a11y_has_focus(self.id.get()));
        if let Some(selected) = &self.selected_value {
            node = node.with_value(selected.clone());
        }
        for item in &self.roots {
            node = node.with_child(tree_item_accessibility(
                item,
                &self.state,
                self.selected_value.as_deref(),
                cx,
            )?);
        }
        Ok(Some(node))
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        // Honor EventContext hit_clip so clipped ScrollView children cannot
        // activate from press/release outside the visible viewport.
        let index = if cx.contains_pointer(event.position) {
            self.interactive_index(self.index_at(event.position, cx.bounds()))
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
                let pressed = self.indexed_state.press(index, cx, self.state);
                if pressed {
                    cx.request_focus(Some(self.id.get()));
                }
                pressed
            }
            PointerEventKind::Up => {
                if !crate::advanced_ui::state::is_primary_button(event.button) {
                    return false;
                }
                let release = self.indexed_state.release(index, cx, self.state);
                if !release.activated {
                    return false;
                }
                let row_idx = release.released_index.expect("selected tree index");
                let (id, value, has_children, expanded, depth) = {
                    let row = self.visible_item_at(row_idx).expect("released visible row");
                    (
                        row.item.id.get(),
                        row.item.value.clone(),
                        !row.item.children.is_empty(),
                        row.item.expanded,
                        row.depth,
                    )
                };
                // Clicking the disclosure marker area toggles expand/collapse.
                let marker_right = cx.bounds().x()
                    + self.theme.horizontal_padding(self.size)
                    + depth as f32 * self.indent_width
                    + 20.0;
                if has_children && event.position.x <= marker_right {
                    self.set_item_expanded(row_idx, &value, !expanded, cx);
                }
                self.select_item_id(id, cx).is_handled()
            }
        }
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        if !self.state.can_activate()
            || event.modifiers != crate::core::event::Modifiers::none()
            || !cx.focused_id().is_some_and(|id| self.contains_id(id))
        {
            return false;
        }
        let visible_info: Vec<(ElementId, String, bool, bool, bool)> = self
            .visible_items()
            .into_iter()
            .map(|row| {
                (
                    row.item.id.get(),
                    row.item.value.clone(),
                    !row.item.children.is_empty(),
                    row.item.expanded,
                    row.item.can_activate(),
                )
            })
            .collect();
        let current = self
            .selected_value
            .as_deref()
            .and_then(|val| visible_info.iter().position(|(_, v, _, _, _)| v == val));
        match event.key {
            crate::core::event::KeyCode::Home => visible_info
                .iter()
                .find(|(_, _, _, _, active)| *active)
                .is_some_and(|(id, _, _, _, _)| self.select_item_id(*id, cx).is_handled()),
            crate::core::event::KeyCode::End => visible_info
                .iter()
                .rev()
                .find(|(_, _, _, _, active)| *active)
                .is_some_and(|(id, _, _, _, _)| self.select_item_id(*id, cx).is_handled()),
            _ => {
                let _ = current;
                false
            }
        }
    }

    fn handle_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        if !self.state.can_activate() {
            return ActionOutcome::Ignored;
        }
        if matches!(action, ActionId::Standard(StandardAction::Activate))
            && let Some(id) = cx.focused_id()
            && id != self.id.get()
        {
            return self.select_item_id(id, cx);
        }
        if !cx.focused_id().is_some_and(|id| self.contains_id(id)) {
            return ActionOutcome::Ignored;
        }
        let visible_info: Vec<(ElementId, String, bool, bool, bool)> = self
            .visible_items()
            .into_iter()
            .map(|row| {
                (
                    row.item.id.get(),
                    row.item.value.clone(),
                    !row.item.children.is_empty(),
                    row.item.expanded,
                    row.item.can_activate(),
                )
            })
            .collect();
        let current = self
            .selected_value
            .as_deref()
            .and_then(|val| visible_info.iter().position(|(_, v, _, _, _)| v == val));
        match action {
            ActionId::Standard(StandardAction::MoveDown) => {
                let start = current.map_or(0, |i| i + 1);
                visible_info[start..]
                    .iter()
                    .find(|(_, _, _, _, active)| *active)
                    .map(|(id, _, _, _, _)| self.select_item_id(*id, cx))
                    .unwrap_or(ActionOutcome::Ignored)
            }
            ActionId::Standard(StandardAction::MoveUp) => {
                let end = current.unwrap_or(visible_info.len());
                visible_info[..end]
                    .iter()
                    .rev()
                    .find(|(_, _, _, _, active)| *active)
                    .map(|(id, _, _, _, _)| self.select_item_id(*id, cx))
                    .unwrap_or(ActionOutcome::Ignored)
            }
            ActionId::Standard(StandardAction::MoveRight) => {
                if let Some(idx) = current {
                    let (_, ref val, has_children, expanded, active) = visible_info[idx];
                    if active
                        && has_children
                        && !expanded
                        && self.set_item_expanded(idx, val, true, cx)
                    {
                        return ActionOutcome::handled("advanced_ui.data_tree");
                    }
                }
                ActionOutcome::Ignored
            }
            ActionId::Standard(StandardAction::MoveLeft) => {
                if let Some(idx) = current {
                    let (_, ref val, has_children, expanded, active) = visible_info[idx];
                    if active
                        && has_children
                        && expanded
                        && self.set_item_expanded(idx, val, false, cx)
                    {
                        return ActionOutcome::handled("advanced_ui.data_tree");
                    }
                }
                ActionOutcome::Ignored
            }
            _ => ActionOutcome::Ignored,
        }
    }

    fn contains_id(&self, id: ElementId) -> bool {
        self.id.get() == id || tree_contains_id(&self.roots, id)
    }
}

struct VisibleTreeItem<'a> {
    item: &'a DataTreeItem,
    depth: usize,
}

fn tree_marker(item: &DataTreeItem) -> Option<&'static str> {
    if item.children.is_empty() {
        None
    } else if item.expanded {
        Some("v")
    } else {
        Some(">")
    }
}

fn visible_tree_item_count(items: &[DataTreeItem]) -> usize {
    items
        .iter()
        .map(|item| {
            1 + if item.expanded {
                visible_tree_item_count(&item.children)
            } else {
                0
            }
        })
        .sum()
}

fn collect_visible_tree_items<'a>(
    items: &'a [DataTreeItem],
    depth: usize,
    visible: &mut Vec<VisibleTreeItem<'a>>,
) {
    for item in items {
        visible.push(VisibleTreeItem { item, depth });
        if item.expanded {
            collect_visible_tree_items(&item.children, depth + 1, visible);
        }
    }
}

/// Gives each item without an id set by the app one derived from its parent.
fn adopt_item_ids(items: &mut [DataTreeItem], parent: ElementId) {
    for (index, item) in items.iter_mut().enumerate() {
        item.id.adopt(ElementId::derived(
            parent,
            index as u64,
            TypeId::of::<DataTreeItem>(),
        ));
        adopt_item_ids(&mut item.children, item.id.get());
    }
}

fn tree_contains_id(items: &[DataTreeItem], id: ElementId) -> bool {
    items
        .iter()
        .any(|item| item.id.get() == id || tree_contains_id(&item.children, id))
}

fn tree_item_accessibility(
    item: &DataTreeItem,
    state: &InteractionState,
    selected_value: Option<&str>,
    cx: &AccessibilityContext,
) -> Result<AccessibilityNode, AccessibilityError> {
    let mut node = AccessibilityNode::label_required(
        item.id.get(),
        AccessibilityRole::DataTreeItem,
        &item.label,
    )?
    .value_required(&item.value)?
    .with_selected(selected_value == Some(item.value()))
    .with_enabled(!state.disabled() && !item.disabled)
    .with_read_only(state.read_only() || item.read_only)
    .with_invalid(state.invalid() || item.invalid)
    .with_focused(cx.a11y_has_focus(item.id.get()));
    if !item.children.is_empty() {
        node = node.with_expanded(item.expanded);
    }
    if state.can_activate() && item.can_activate() {
        node = node.with_action(AccessibilityAction::Activate);
    }
    if item.expanded {
        for child in &item.children {
            node = node.with_child(tree_item_accessibility(child, state, selected_value, cx)?);
        }
    }
    Ok(node)
}

fn validate_unique_tree_values(items: &[DataTreeItem]) {
    fn visit<'a>(items: &'a [DataTreeItem], seen: &mut HashSet<&'a str>) {
        for item in items {
            if !seen.insert(item.value()) {
                panic!("data tree item values must be unique");
            }
            visit(item.child_items(), seen);
        }
    }

    let mut seen = HashSet::new();
    visit(items, &mut seen);
}

pub fn data_tree<I, O>(roots: I) -> DataTree
where
    I: IntoIterator<Item = O>,
    O: Into<DataTreeItem>,
{
    DataTree::new(roots)
}
