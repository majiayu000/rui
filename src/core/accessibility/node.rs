use crate::core::ElementId;
use crate::core::geometry::Bounds;

use super::error::AccessibilityError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessibilityRole {
    Button,
    Checkbox,
    ComboBox,
    DataList,
    DataListItem,
    DataTableCell,
    DataTableRow,
    DataTree,
    DataTreeItem,
    Dialog,
    /// A table of cells moved through with the arrow keys, such as a calendar.
    Grid,
    GridCell,
    Menu,
    MenuItem,
    Popover,
    ProgressIndicator,
    RadioButton,
    RadioGroup,
    SegmentedControl,
    Slider,
    /// A live region whose arrival is announced, such as a toast.
    Status,
    Splitter,
    Switch,
    SegmentedOption,
    Tab,
    TabList,
    TabPanel,
    Text,
    TextInput,
    ScrollArea,
    Toolbar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessibilityAction {
    Activate,
    SetValue,
    ScrollForward,
    ScrollBackward,
    Increment,
    Decrement,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AccessibilityContext {
    focused: Option<ElementId>,
    pub(crate) request_target: Option<ElementId>,
}

impl AccessibilityContext {
    pub fn new(focused: Option<ElementId>) -> Self {
        Self {
            focused,
            request_target: None,
        }
    }

    pub fn a11y_focused_id(&self) -> Option<ElementId> {
        self.focused
    }

    pub fn a11y_has_focus(&self, id: ElementId) -> bool {
        self.focused == Some(id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccessibilityTextRange {
    start: usize,
    end: usize,
}

impl AccessibilityTextRange {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn end(&self) -> usize {
        self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccessibilityScrollPosition {
    offset_x: f32,
    offset_y: f32,
    max_x: f32,
    max_y: f32,
}

impl AccessibilityScrollPosition {
    pub fn new(offset_x: f32, offset_y: f32, max_x: f32, max_y: f32) -> Self {
        Self {
            offset_x,
            offset_y,
            max_x,
            max_y,
        }
    }

    pub fn offset_x(&self) -> f32 {
        self.offset_x
    }

    pub fn offset_y(&self) -> f32 {
        self.offset_y
    }

    pub fn max_x(&self) -> f32 {
        self.max_x
    }

    pub fn max_y(&self) -> f32 {
        self.max_y
    }
}

/// The number a range control (slider, splitter) holds and its bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccessibilityNumericValue {
    now: f64,
    min: f64,
    max: f64,
}

impl AccessibilityNumericValue {
    pub fn new(now: f64, min: f64, max: f64) -> Self {
        Self { now, min, max }
    }

    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn min(&self) -> f64 {
        self.min
    }

    pub fn max(&self) -> f64 {
        self.max
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AccessibilityNode {
    id: ElementId,
    role: AccessibilityRole,
    label: Option<String>,
    value: Option<String>,
    enabled: bool,
    read_only: bool,
    invalid: bool,
    multiline: bool,
    password: bool,
    modal: bool,
    focused: bool,
    selected: Option<bool>,
    checked: Option<bool>,
    expanded: Option<bool>,
    text_caret: Option<usize>,
    text_selection: Option<AccessibilityTextRange>,
    text_composition: Option<AccessibilityTextRange>,
    scroll_position: Option<AccessibilityScrollPosition>,
    numeric_value: Option<AccessibilityNumericValue>,
    bounds: Option<Bounds>,
    actions: Vec<AccessibilityAction>,
    children: Vec<AccessibilityNode>,
}

impl AccessibilityNode {
    pub fn new(id: ElementId, role: AccessibilityRole) -> Self {
        Self {
            id,
            role,
            label: None,
            value: None,
            enabled: true,
            read_only: false,
            invalid: false,
            multiline: false,
            password: false,
            modal: false,
            focused: false,
            selected: None,
            checked: None,
            expanded: None,
            text_caret: None,
            text_selection: None,
            text_composition: None,
            scroll_position: None,
            numeric_value: None,
            bounds: None,
            actions: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn a11y_id(&self) -> ElementId {
        self.id
    }

    pub fn a11y_role(&self) -> AccessibilityRole {
        self.role
    }

    pub fn a11y_label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    pub fn a11y_value(&self) -> Option<&str> {
        self.value.as_deref()
    }

    pub fn a11y_enabled(&self) -> bool {
        self.enabled
    }

    pub fn a11y_read_only(&self) -> bool {
        self.read_only
    }

    pub fn a11y_invalid(&self) -> bool {
        self.invalid
    }

    /// Whether a text input takes several lines, like a text area.
    pub fn a11y_multiline(&self) -> bool {
        self.multiline
    }

    /// Whether a text input masks sensitive characters, like a password field.
    pub fn a11y_password(&self) -> bool {
        self.password
    }

    /// Whether a dialog is modal and blocks interaction with background content.
    pub fn a11y_modal(&self) -> bool {
        self.modal
    }

    pub fn a11y_focused(&self) -> bool {
        self.focused
    }

    pub fn a11y_selected(&self) -> Option<bool> {
        self.selected
    }

    pub fn a11y_checked(&self) -> Option<bool> {
        self.checked
    }

    pub fn a11y_expanded(&self) -> Option<bool> {
        self.expanded
    }

    pub fn a11y_text_caret(&self) -> Option<usize> {
        self.text_caret
    }

    pub fn a11y_text_selection(&self) -> Option<AccessibilityTextRange> {
        self.text_selection
    }

    pub fn a11y_text_composition(&self) -> Option<AccessibilityTextRange> {
        self.text_composition
    }

    pub fn a11y_scroll_position(&self) -> Option<AccessibilityScrollPosition> {
        self.scroll_position
    }

    pub fn a11y_numeric_value(&self) -> Option<AccessibilityNumericValue> {
        self.numeric_value
    }

    pub fn a11y_bounds(&self) -> Option<Bounds> {
        self.bounds
    }

    pub fn a11y_actions(&self) -> &[AccessibilityAction] {
        &self.actions
    }

    pub fn a11y_children(&self) -> &[AccessibilityNode] {
        &self.children
    }

    fn find(&self, id: ElementId, scope: Option<ElementId>) -> Option<(&Self, bool)> {
        let scope = scope.filter(|owner| *owner != self.id);
        if self.id == id {
            return Some((self, scope.is_none()));
        }
        self.children.iter().find_map(|child| child.find(id, scope))
    }

    pub fn label_required(
        id: ElementId,
        role: AccessibilityRole,
        label: impl Into<String>,
    ) -> Result<Self, AccessibilityError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(AccessibilityError::MissingLabel { role });
        }
        Ok(Self::new(id, role).with_label(label))
    }

    pub fn value_required(mut self, value: impl Into<String>) -> Result<Self, AccessibilityError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(AccessibilityError::MissingValue { role: self.role });
        }
        self.value = Some(value);
        Ok(self)
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn with_value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn with_multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    pub fn with_password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }

    pub fn with_modal(mut self, modal: bool) -> Self {
        self.modal = modal;
        self
    }

    pub fn with_invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    pub fn with_focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    pub fn with_selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    pub fn with_checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn with_expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    pub fn with_text_caret(mut self, caret: usize) -> Self {
        self.text_caret = Some(caret);
        self
    }

    pub fn with_text_selection(mut self, range: AccessibilityTextRange) -> Self {
        self.text_selection = Some(range);
        self
    }

    pub fn with_text_composition(mut self, range: AccessibilityTextRange) -> Self {
        self.text_composition = Some(range);
        self
    }

    pub fn with_scroll_position(mut self, position: AccessibilityScrollPosition) -> Self {
        self.scroll_position = Some(position);
        self
    }

    pub fn with_numeric_value(mut self, value: AccessibilityNumericValue) -> Self {
        self.numeric_value = Some(value);
        self
    }

    pub fn with_bounds(mut self, bounds: Bounds) -> Self {
        self.bounds = Some(bounds);
        self
    }

    pub(crate) fn set_a11y_bounds(&mut self, bounds: Bounds) {
        self.bounds = Some(bounds);
    }

    pub(crate) fn a11y_children_mut(&mut self) -> &mut [AccessibilityNode] {
        &mut self.children
    }

    pub fn with_action(mut self, action: AccessibilityAction) -> Self {
        if !self.actions.contains(&action) {
            self.actions.push(action);
        }
        self
    }

    pub fn with_actions(mut self, actions: impl IntoIterator<Item = AccessibilityAction>) -> Self {
        for action in actions {
            if !self.actions.contains(&action) {
                self.actions.push(action);
            }
        }
        self
    }

    pub fn with_child(mut self, child: AccessibilityNode) -> Self {
        self.children.push(child);
        self
    }

    pub fn with_children(mut self, children: Vec<AccessibilityNode>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn with_inherited_inactive(mut self, read_only: bool) -> Self {
        self.enabled = false;
        self.read_only = self.read_only || read_only;
        self.focused = false;
        self.actions.clear();
        self.children = self
            .children
            .into_iter()
            .map(|child| child.with_inherited_inactive(read_only))
            .collect();
        self
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AccessibilityTree {
    roots: Vec<AccessibilityNode>,
    // A failed publication keeps the previous tree and its painted modal together.
    pub(crate) modal_scope: Option<ElementId>,
    // Only needed for custom modals that have no semantic node of their own.
    pub(crate) implicit_members: std::collections::HashSet<ElementId>,
}

impl AccessibilityTree {
    pub fn new(roots: Vec<AccessibilityNode>) -> Self {
        Self {
            roots,
            modal_scope: None,
            implicit_members: Default::default(),
        }
    }

    pub fn roots(&self) -> &[AccessibilityNode] {
        &self.roots
    }

    pub(crate) fn roots_mut(&mut self) -> &mut [AccessibilityNode] {
        &mut self.roots
    }

    pub fn find(&self, id: ElementId) -> Option<&AccessibilityNode> {
        self.find_scoped(id, None).map(|(node, _)| node)
    }

    /// Locate the node and tell whether it belongs to the given scope in one walk.
    pub(crate) fn find_scoped(
        &self,
        id: ElementId,
        scope: Option<ElementId>,
    ) -> Option<(&AccessibilityNode, bool)> {
        let scope = scope.filter(|_| !self.implicit_members.contains(&id));
        self.roots.iter().find_map(|node| node.find(id, scope))
    }

    /// The live regions ([`AccessibilityRole::Status`] nodes) in the tree, in
    /// tree order.
    pub fn live_regions(&self) -> Vec<&AccessibilityNode> {
        let mut found = Vec::new();
        let mut pending: Vec<&AccessibilityNode> = self.roots.iter().rev().collect();
        while let Some(node) = pending.pop() {
            if node.role == AccessibilityRole::Status {
                found.push(node);
            }
            pending.extend(node.children.iter().rev());
        }
        found
    }
}
