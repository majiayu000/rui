use super::model::{Tab, validate_panel_value};
use super::tab_list::TabList;
use super::tab_panel::TabPanel;
use crate::advanced_ui::tokens::{ControlSize, Theme};
use crate::core::ElementId;
use crate::core::accessibility::{AccessibilityContext, AccessibilityError, AccessibilityNode};
use crate::core::action::{ActionId, ActionOutcome};
use crate::core::event::ScrollEvent;
use crate::core::geometry::Size;
use crate::core::style::{AlignItems, FlexDirection, Style};
use crate::core::text_editing::{TextInputCommand, TextInputEvent, TextInputSnapshot};
use crate::elements::element::StableId;
use crate::elements::element::{
    AnyElement, Element, EventContext, LayoutContext, PaintContext, PointerEvent, style_to_taffy,
};
use crate::renderer::text::TextMeasureCache;
use std::any::TypeId;
use taffy::prelude::NodeId;

pub struct Tabs {
    id: StableId,
    tab_list: TabList,
    panels: Vec<AnyElement>,
    theme: Theme,
    style: Style,
    tab_list_node: Option<NodeId>,
    selected_panel_node: Option<NodeId>,
    selected_panel_index: Option<usize>,
}

impl Tabs {
    pub fn new<I, T>(tabs: I, selected: impl Into<String>) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<Tab>,
    {
        let theme = Theme::default();
        let mut style = Style::new();
        style.flex_direction = FlexDirection::Column;
        style.align_items = AlignItems::Stretch;
        style.gap = theme.control_gap();

        Self {
            id: StableId::new(),
            tab_list: TabList::new(tabs, selected).theme(theme),
            panels: Vec::new(),
            theme,
            style,
            tab_list_node: None,
            selected_panel_node: None,
            selected_panel_index: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<String>) -> Self {
        self.tab_list = self.tab_list.accessibility_label(label);
        self
    }

    pub fn selected(mut self, value: impl Into<String>) -> Self {
        self.tab_list = self.tab_list.selected(value);
        self
    }

    pub fn size(mut self, size: ControlSize) -> Self {
        self.tab_list = self.tab_list.size(size);
        self
    }

    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self.style.gap = theme.control_gap();
        self.tab_list = self.tab_list.theme(theme);
        for panel in &mut self.panels {
            panel
                .downcast_mut::<TabPanel>()
                .expect("Tabs owns TabPanel children")
                .set_theme(theme);
        }
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.tab_list = self.tab_list.disabled(disabled);
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.tab_list = self.tab_list.read_only(read_only);
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.tab_list = self.tab_list.invalid(invalid);
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&str) + 'static) -> Self {
        self.tab_list = self.tab_list.on_change(handler);
        self
    }

    pub fn panel(mut self, panel: TabPanel) -> Self {
        validate_panel_value(self.tab_list.tabs(), panel.value());
        self.panels.push(panel.theme(self.theme).into());
        self
    }

    pub fn panels<I>(mut self, panels: I) -> Self
    where
        I: IntoIterator<Item = TabPanel>,
    {
        for panel in panels {
            validate_panel_value(self.tab_list.tabs(), panel.value());
            self.panels.push(panel.theme(self.theme).into());
        }
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.style.width = Some(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.style.height = Some(height);
        self
    }

    pub fn size_box(mut self, size: impl Into<Size>) -> Self {
        let size = size.into();
        self.style.width = Some(size.width);
        self.style.height = Some(size.height);
        self
    }

    pub fn flex_grow(mut self, grow: f32) -> Self {
        self.style.flex_grow = grow;
        self
    }

    pub fn spacing(mut self, spacing: f32) -> Self {
        self.style.gap = spacing;
        self
    }

    pub fn selected_value(&self) -> &str {
        self.tab_list.selected_value()
    }

    pub fn tab_list(&self) -> &TabList {
        &self.tab_list
    }

    fn selected_panel(&self) -> Option<(usize, &TabPanel)> {
        self.panels
            .iter()
            .enumerate()
            .map(|(index, panel)| {
                (
                    index,
                    panel
                        .downcast_ref::<TabPanel>()
                        .expect("Tabs owns TabPanel children"),
                )
            })
            .find(|(_, panel)| panel.value() == self.selected_value())
    }

    pub(crate) fn reconcile_transient_state(&mut self, previous: &mut Self) {
        let same = self.id.is_explicit() == previous.id.is_explicit()
            && (!self.id.is_explicit() || self.id == previous.id);
        if same {
            crate::advanced_ui::transient::carry_press(
                std::any::TypeId::of::<TabList>(),
                &mut self.tab_list,
                &mut previous.tab_list,
            );
        }
    }
}

impl Element for Tabs {
    fn children(&self) -> &[AnyElement] {
        &self.panels
    }

    fn children_mut(&mut self) -> &mut [AnyElement] {
        &mut self.panels
    }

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
        // The tab strip is internal; panels belong to the structural tree,
        // but only the selected panel participates in layout and paint.
        let parent = self.id.get();
        if let Some(id) = self.tab_list.stable_id_mut() {
            id.adopt(ElementId::derived(parent, 0, TypeId::of::<TabList>()));
        }
        for (index, panel) in self.panels.iter_mut().enumerate() {
            if let Some(id) = panel
                .downcast_mut::<TabPanel>()
                .expect("Tabs owns TabPanel children")
                .stable_id_mut()
            {
                id.adopt(ElementId::derived(
                    parent,
                    index as u64 + 1,
                    TypeId::of::<TabPanel>(),
                ));
            }
        }
        let tab_list_node = self.tab_list.layout(cx);
        let selected_panel_index = self.selected_panel().map(|(index, _)| index);
        let selected_panel_node = selected_panel_index.map(|index| self.panels[index].layout(cx));

        let mut child_nodes = vec![tab_list_node];
        if let Some(node) = selected_panel_node {
            child_nodes.push(node);
        }

        let mut style = style_to_taffy(&self.style);
        style.flex_direction = taffy::FlexDirection::Column;
        style.align_items = Some(taffy::AlignItems::Stretch);
        let node = match cx.new_with_children(style, &child_nodes) {
            Ok(node) => node,
            Err(err) => panic!("failed to create advanced tabs layout node: {}", err),
        };

        self.tab_list_node = Some(tab_list_node);
        self.selected_panel_node = selected_panel_node;
        self.selected_panel_index = selected_panel_index;
        node
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        if let Some(tab_list_node) = self.tab_list_node
            && let Some(bounds) = cx.child_bounds(tab_list_node)
        {
            let mut tab_cx = cx.with_bounds(bounds);
            self.tab_list.paint(&mut tab_cx);
        }

        if let (Some(panel_node), Some(panel_index)) =
            (self.selected_panel_node, self.selected_panel_index)
            && let Some(bounds) = cx.child_bounds(panel_node)
        {
            let mut panel_cx = cx.with_bounds(bounds);
            self.panels[panel_index].paint(&mut panel_cx);
        }
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        self.tab_list.refresh_text_geometry(text_measurer);
        if let Some((index, _)) = self.selected_panel() {
            self.panels[index].refresh_text_geometry(text_measurer);
        }
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        if let Some(tab_list_node) = self.tab_list_node
            && let Some(bounds) = cx.child_bounds(tab_list_node)
        {
            let mut tab_cx = cx.with_bounds(bounds);
            if self.tab_list.handle_pointer_event(&mut tab_cx, event) {
                return true;
            }
        }

        if let (Some(panel_node), Some(panel_index)) =
            (self.selected_panel_node, self.selected_panel_index)
            && let Some(bounds) = cx.child_bounds(panel_node)
        {
            let mut panel_cx = cx.with_bounds(bounds);
            return self.panels[panel_index].handle_pointer_event(&mut panel_cx, event);
        }

        false
    }

    fn handle_scroll_event(&mut self, cx: &mut EventContext, event: &ScrollEvent) -> bool {
        if let (Some(panel_node), Some(panel_index)) =
            (self.selected_panel_node, self.selected_panel_index)
            && let Some(bounds) = cx.child_bounds(panel_node)
        {
            let mut panel_cx = cx.with_bounds(bounds);
            return self.panels[panel_index].handle_scroll_event(&mut panel_cx, event);
        }

        false
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        if let Some(focused) = cx.focused_id() {
            if self.tab_list.contains_id(focused) {
                if self.tab_list.handle_key_event(cx, event) {
                    return true;
                }
                if let Some(panel_index) = self.selected_panel_index {
                    return self.panels[panel_index].handle_key_event(cx, event);
                }
                return false;
            }

            if let Some(panel_index) = self.selected_panel_index
                && self.panels[panel_index].contains_id(focused)
            {
                return self.panels[panel_index].handle_key_event(cx, event);
            }
        }

        if let Some(panel_index) = self.selected_panel_index {
            return self.panels[panel_index].handle_key_event(cx, event);
        }

        false
    }

    fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        // The tab strip is not among the children, so a tab's Activate (AXPress
        // from VoiceOver) and the selected panel's actions are routed here.
        let outcome = self.tab_list.dispatch_action(cx, action);
        if outcome.is_handled() {
            return outcome;
        }
        match self.selected_panel().map(|(index, _)| index) {
            Some(index) => self.panels[index].dispatch_action(cx, action),
            None => ActionOutcome::Ignored,
        }
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        let index = self.selected_panel().map(|(index, _)| index);
        index.is_some_and(|index| self.panels[index].handle_text_input_event(cx, event))
    }

    fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        let index = self.selected_panel().map(|(index, _)| index);
        index.is_some_and(|index| self.panels[index].handle_text_input_command(cx, command))
    }

    fn text_input_snapshot(&self, focused: ElementId) -> Option<TextInputSnapshot> {
        self.selected_panel()
            .and_then(|(_, panel)| panel.text_input_snapshot(focused))
    }

    fn accessibility_nodes(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Vec<AccessibilityNode>, AccessibilityError> {
        let mut nodes = self.tab_list.accessibility_nodes(cx)?;
        if let Some((_, panel)) = self.selected_panel() {
            nodes.extend(
                panel.accessibility_nodes_with_label(cx, self.tab_list.selected_tab_label())?,
            );
        }
        Ok(nodes)
    }

    fn any_virtual_id(&self, matches: &mut dyn FnMut(ElementId) -> bool) -> bool {
        Element::id(&self.tab_list).is_some_and(&mut *matches)
            || self.tab_list.any_virtual_id(matches)
    }

    fn contains_id(&self, id: ElementId) -> bool {
        self.id.get() == id
            || self.tab_list.contains_id(id)
            || self
                .selected_panel()
                .map(|(_, panel)| panel.contains_id(id))
                .unwrap_or(false)
    }
}
