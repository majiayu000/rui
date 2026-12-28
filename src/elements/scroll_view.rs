//! ScrollView element for scrollable content

use crate::advanced_ui::require_non_empty;
use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityError, AccessibilityNode,
    AccessibilityRole, AccessibilityScrollPosition,
};
use crate::core::action::{
    ACCESSIBILITY_SCROLL_BACKWARD_ACTION, ACCESSIBILITY_SCROLL_FORWARD_ACTION, ActionId,
    ActionOutcome,
};
use crate::core::color::Color;
use crate::core::geometry::{Bounds, Edges, Size};
use crate::core::style::{Corners, Overflow, Style};
use crate::core::text_editing::{TextInputCommand, TextInputEvent};
use crate::elements::element::{
    AnyElement, Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind,
    StableId, style_to_taffy,
};
use crate::renderer::Primitive;
use crate::renderer::text::TextMeasureCache;
use smallvec::SmallVec;
use taffy::prelude::*;

mod scrollbar;
mod state;
pub use state::{ScrollMetrics, ScrollState};

/// Scroll direction
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollDirection {
    #[default]
    Vertical,
    Horizontal,
    Both,
}

/// Scrollbar visibility
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollbarVisibility {
    #[default]
    Auto, // Show when content overflows
    Always, // Always show
    Never,  // Never show (but still scrollable)
    Hover,  // Show on hover
}

/// ScrollView component
pub struct ScrollView {
    id: StableId,
    accessibility_label: Option<String>,
    disabled: bool,
    read_only: bool,
    direction: ScrollDirection,
    scrollbar_visibility: ScrollbarVisibility,
    style: Style,
    state: ScrollState,
    children: SmallVec<[AnyElement; 4]>,
    scrollbar_width: f32,
    on_scroll: Option<Box<dyn Fn(f32, f32)>>,
    layout_node: Option<NodeId>,
    child_nodes: SmallVec<[NodeId; 4]>,
}

impl ScrollView {
    pub fn new() -> Self {
        let mut style = Style::new();
        style.overflow_x = Overflow::Hidden;
        style.overflow_y = Overflow::Scroll;

        Self {
            id: StableId::new(),
            accessibility_label: None,
            disabled: false,
            read_only: false,
            direction: ScrollDirection::default(),
            scrollbar_visibility: ScrollbarVisibility::default(),
            style,
            state: ScrollState::default(),
            children: SmallVec::new(),
            scrollbar_width: 8.0,
            on_scroll: None,
            layout_node: None,
            child_nodes: SmallVec::new(),
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<String>) -> Self {
        let label = label.into();
        require_non_empty(&label, "scroll view accessibility label must not be empty");
        self.accessibility_label = Some(label);
        self
    }

    /// Freezes scrolling. Pointer and text input still reach the children.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Freezes scrolling like [`ScrollView::disabled`], but reads as enabled.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    fn can_scroll(&self) -> bool {
        !self.disabled && !self.read_only
    }

    pub fn direction(mut self, direction: ScrollDirection) -> Self {
        self.direction = direction;
        match direction {
            ScrollDirection::Vertical => {
                self.style.overflow_x = Overflow::Hidden;
                self.style.overflow_y = Overflow::Scroll;
            }
            ScrollDirection::Horizontal => {
                self.style.overflow_x = Overflow::Scroll;
                self.style.overflow_y = Overflow::Hidden;
            }
            ScrollDirection::Both => {
                self.style.overflow_x = Overflow::Scroll;
                self.style.overflow_y = Overflow::Scroll;
            }
        }
        self
    }

    pub fn vertical(self) -> Self {
        self.direction(ScrollDirection::Vertical)
    }

    pub fn horizontal(self) -> Self {
        self.direction(ScrollDirection::Horizontal)
    }

    pub fn both(self) -> Self {
        self.direction(ScrollDirection::Both)
    }

    pub fn scrollbar(mut self, visibility: ScrollbarVisibility) -> Self {
        self.scrollbar_visibility = visibility;
        self
    }

    pub fn scrollbar_always(self) -> Self {
        self.scrollbar(ScrollbarVisibility::Always)
    }

    pub fn scrollbar_never(self) -> Self {
        self.scrollbar(ScrollbarVisibility::Never)
    }

    pub fn scrollbar_width(mut self, width: f32) -> Self {
        self.scrollbar_width = width;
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

    pub fn size(mut self, size: impl Into<Size>) -> Self {
        let s = size.into();
        self.style.width = Some(s.width);
        self.style.height = Some(s.height);
        self
    }

    pub fn bg(mut self, color: impl Into<Color>) -> Self {
        self.style.background = crate::core::style::Background::Solid(color.into());
        self
    }

    pub fn child(mut self, child: impl Into<AnyElement>) -> Self {
        self.children.push(child.into());
        self
    }

    pub fn children<I, E>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = E>,
        E: Into<AnyElement>,
    {
        self.children.extend(children.into_iter().map(Into::into));
        self
    }

    pub fn on_scroll(mut self, handler: impl Fn(f32, f32) + 'static) -> Self {
        self.on_scroll = Some(Box::new(handler));
        self
    }

    /// Initial scroll offset (clamped once content and viewport are measured).
    pub fn offset(mut self, x: f32, y: f32) -> Self {
        self.state.offset_x = x.max(0.0);
        self.state.offset_y = y.max(0.0);
        self
    }

    pub fn scroll_offset(&self) -> (f32, f32) {
        (self.state.offset_x, self.state.offset_y)
    }

    /// Preserve scroll position and active scrollbar drag across view rebuilds.
    pub(crate) fn reconcile_scroll_state(&mut self, previous: &Self) {
        let same = self.id.is_explicit() == previous.id.is_explicit()
            && (!self.id.is_explicit() || self.id == previous.id);
        if same {
            self.state.offset_x = previous.state.offset_x;
            self.state.offset_y = previous.state.offset_y;
            self.state.content_size = previous.state.content_size;
            self.state.viewport_size = previous.state.viewport_size;
            // Frozen scrollbars ignore pointer releases, so end the drag on freeze.
            if self.can_scroll() {
                self.state.scrollbar_hovered = previous.state.scrollbar_hovered;
                self.state.scrollbar_dragging = previous.state.scrollbar_dragging;
                self.state.drag_axis = previous.state.drag_axis;
                self.state.drag_grab = previous.state.drag_grab;
            }
        }
    }

    pub fn can_scroll_forward(&self) -> bool {
        match self.direction {
            ScrollDirection::Vertical => self.state.can_scroll_down(),
            ScrollDirection::Horizontal => self.state.can_scroll_right(),
            ScrollDirection::Both => self.state.can_scroll_down() || self.state.can_scroll_right(),
        }
    }

    pub fn can_scroll_backward(&self) -> bool {
        match self.direction {
            ScrollDirection::Vertical => self.state.can_scroll_up(),
            ScrollDirection::Horizontal => self.state.can_scroll_left(),
            ScrollDirection::Both => self.state.can_scroll_up() || self.state.can_scroll_left(),
        }
    }

    pub fn scroll_metrics(&self) -> Option<ScrollMetrics> {
        self.state.metrics()
    }

    fn scroll_accessibility(&mut self, forward: bool) -> bool {
        const DELTA: f32 = 40.0;
        let (dx, dy) = match self.direction {
            ScrollDirection::Vertical => (0.0, if forward { DELTA } else { -DELTA }),
            ScrollDirection::Horizontal => (if forward { DELTA } else { -DELTA }, 0.0),
            ScrollDirection::Both if forward && self.state.can_scroll_down() => (0.0, DELTA),
            ScrollDirection::Both if !forward && self.state.can_scroll_up() => (0.0, -DELTA),
            ScrollDirection::Both => (if forward { DELTA } else { -DELTA }, 0.0),
        };
        let before = (self.state.offset_x, self.state.offset_y);
        self.state.scroll_by(dx, dy);
        if before == (self.state.offset_x, self.state.offset_y) {
            return false;
        }
        if let Some(handler) = &self.on_scroll {
            handler(self.state.offset_x, self.state.offset_y);
        }
        true
    }

    fn should_show_scrollbar(&self) -> (bool, bool) {
        let show_y = match self.scrollbar_visibility {
            ScrollbarVisibility::Always => true,
            ScrollbarVisibility::Never => false,
            ScrollbarVisibility::Auto | ScrollbarVisibility::Hover => {
                self.state.content_size.height > self.state.viewport_size.height
            }
        };
        let show_x = match self.scrollbar_visibility {
            ScrollbarVisibility::Always => true,
            ScrollbarVisibility::Never => false,
            ScrollbarVisibility::Auto | ScrollbarVisibility::Hover => {
                self.state.content_size.width > self.state.viewport_size.width
            }
        };
        match self.direction {
            ScrollDirection::Vertical => (false, show_y),
            ScrollDirection::Horizontal => (show_x, false),
            ScrollDirection::Both => (show_x, show_y),
        }
    }
}

impl Default for ScrollView {
    fn default() -> Self {
        Self::new()
    }
}

impl Element for ScrollView {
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
        let child_nodes: Vec<NodeId> = self
            .children
            .iter_mut()
            .map(|child| child.layout(cx))
            .collect();

        let mut style = style_to_taffy(&self.style);
        // This view paints through a clip. Its nested content must not enlarge
        // an ancestor scroll view.
        style.overflow = taffy::geometry::Point {
            x: taffy::style::Overflow::Clip,
            y: taffy::style::Overflow::Clip,
        };
        let node = cx
            .new_with_children(style, &child_nodes)
            .expect("Failed to create scroll view layout node");

        self.layout_node = Some(node);
        self.child_nodes = SmallVec::from_vec(child_nodes);
        node
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();

        // Clamp initial and restored offsets before children paint and register hit regions.
        self.state.viewport_size = bounds.size;
        // A stretched child's box can match the viewport while its content extends beyond it.
        self.state.content_size = self
            .layout_node
            .and_then(|node| cx.taffy.layout(node).ok())
            .map_or(Size::ZERO, |layout| {
                Size::new(
                    bounds.width() + layout.scroll_width(),
                    bounds.height() + layout.scroll_height(),
                )
            });
        self.state
            .scroll_to(self.state.offset_x, self.state.offset_y);

        // Paint background if any
        if let crate::core::style::Background::Solid(color) = &self.style.background {
            cx.paint(Primitive::Quad {
                bounds,
                background: color.to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::ZERO,
            });
        }

        // Push clipping mask
        cx.scene.push_layer(bounds);

        // Paint children with scroll offset
        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
        {
            let child_bounds = cx.child_bounds(node).unwrap_or(bounds);

            let scrolled_bounds = Bounds::from_xywh(
                child_bounds.x() - self.state.offset_x,
                child_bounds.y() - self.state.offset_y,
                child_bounds.width(),
                child_bounds.height(),
            );
            let mut child_cx = cx.with_bounds(scrolled_bounds);
            child.paint(&mut child_cx);
        }

        // Pop clipping mask
        cx.scene.pop_layer();

        // Paint scrollbars
        self.paint_scrollbars(cx, bounds);
        // Track hits also register bounds under this id. Keep the full viewport for accessibility.
        cx.register_accessibility_region(self.id.get(), bounds);
    }

    fn children(&self) -> &[AnyElement] {
        &self.children
    }

    fn accessibility(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Option<AccessibilityNode>, AccessibilityError> {
        let id = self.id.get();
        let mut node = AccessibilityNode::new(id, AccessibilityRole::ScrollArea)
            .with_enabled(!self.disabled)
            .with_read_only(self.read_only)
            .with_focused(cx.a11y_has_focus(id));
        if self.can_scroll() {
            let mut actions = Vec::new();
            if self.can_scroll_forward() {
                actions.push(AccessibilityAction::ScrollForward);
            }
            if self.can_scroll_backward() {
                actions.push(AccessibilityAction::ScrollBackward);
            }
            node = node.with_actions(actions);
        }
        if let Some(metrics) = self.scroll_metrics() {
            node = node.with_scroll_position(AccessibilityScrollPosition::new(
                metrics.offset_x,
                metrics.offset_y,
                metrics.max_x,
                metrics.max_y,
            ));
        }
        if let Some(label) = &self.accessibility_label {
            node = node.with_label(label.clone());
        }
        Ok(Some(node))
    }

    fn children_mut(&mut self) -> &mut [AnyElement] {
        &mut self.children
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        for child in &mut self.children {
            child.refresh_text_geometry(text_measurer);
        }
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let is_move = matches!(event.kind, PointerEventKind::Move);
        let mut handled = false;
        // Use layout geometry for the viewport clip so clipped cleanup still
        // intersects against the real viewport when legacy hit bounds are
        // suppressed to the never-hit sentinel.
        let bounds = cx.layout_bounds();
        if self.handle_scrollbar_pointer(cx, event, bounds) {
            return true;
        }

        // Keep scrolled_bounds as the layout/coordinate origin so nested
        // child_bounds stay correct after scroll. Clip pointer hit-testing to
        // the viewport separately so oversized children cannot activate outside
        // the clip, while still forwarding every pointer kind for blur/cleanup.
        // Fully clipped children get an empty hit clip (never Bounds::ZERO).
        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
        {
            let child_bounds = cx.child_bounds(node).unwrap_or(bounds);
            let scrolled_bounds = Bounds::from_xywh(
                child_bounds.x() - self.state.offset_x,
                child_bounds.y() - self.state.offset_y,
                child_bounds.width(),
                child_bounds.height(),
            );
            let mut child_cx = cx.with_bounds_and_hit_clip(scrolled_bounds, bounds);
            let child_handled = child.handle_pointer_event(&mut child_cx, event);
            if !is_move && child_handled {
                handled = true;
                break;
            }
        }

        handled
    }

    fn handle_scroll_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::ScrollEvent,
    ) -> bool {
        let bounds = cx.layout_bounds();
        // Let nested scrollable children (nested ScrollViews, TextAreas, VirtualLists)
        // consume scroll events over their visible bounds first.
        if cx.taffy.total_node_count() > 0 {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                let child_bounds = cx.child_bounds(node).unwrap_or(bounds);
                let scrolled_bounds = Bounds::from_xywh(
                    child_bounds.x() - self.state.offset_x,
                    child_bounds.y() - self.state.offset_y,
                    child_bounds.width(),
                    child_bounds.height(),
                );
                let mut child_cx = cx.with_bounds_and_hit_clip(scrolled_bounds, bounds);
                if child.handle_scroll_event(&mut child_cx, event) {
                    return true;
                }
            }
        }

        if cx.hit_target().is_some() || !self.can_scroll() || !cx.contains_pointer(event.position) {
            return false;
        }

        let (mut dx, mut dy) = if event.modifiers.shift
            && event.delta_x == 0.0
            && event.delta_y != 0.0
            && matches!(
                self.direction,
                ScrollDirection::Horizontal | ScrollDirection::Both
            ) {
            (event.delta_y, 0.0)
        } else {
            (event.delta_x, event.delta_y)
        };

        match self.direction {
            ScrollDirection::Vertical => dx = 0.0,
            ScrollDirection::Horizontal => dy = 0.0,
            ScrollDirection::Both => {}
        }

        if dx == 0.0 && dy == 0.0 {
            return false;
        }

        let before = (self.state.offset_x, self.state.offset_y);
        self.state.scroll_by(dx, dy);
        if (self.state.offset_x, self.state.offset_y) == before {
            // Leave a wheel event at the edge for an enclosing scroll view.
            return false;
        }
        cx.request_redraw();
        if let Some(handler) = &self.on_scroll {
            handler(self.state.offset_x, self.state.offset_y);
        }

        true
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        let mut tried_focused = None;
        if let Some(focused) = cx.focused_id() {
            for (i, child) in self.children.iter_mut().enumerate().rev() {
                if child.contains_id(focused) {
                    tried_focused = Some(i);
                    if child.handle_key_event(cx, event) {
                        return true;
                    }
                    break;
                }
            }
        }

        for (i, child) in self.children.iter_mut().enumerate().rev() {
            if tried_focused == Some(i) {
                continue;
            }
            if child.handle_key_event(cx, event) {
                return true;
            }
        }

        false
    }

    fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        if cx.focused_id() == Some(self.id.get()) {
            let forward = match action {
                ActionId::Custom(name) if name == ACCESSIBILITY_SCROLL_FORWARD_ACTION => Some(true),
                ActionId::Custom(name) if name == ACCESSIBILITY_SCROLL_BACKWARD_ACTION => {
                    Some(false)
                }
                _ => None,
            };
            if let Some(forward) = forward {
                if self.can_scroll() && self.scroll_accessibility(forward) {
                    cx.request_redraw();
                    return ActionOutcome::handled("scroll_view accessibility");
                }
                return ActionOutcome::Ignored;
            }
        }
        // Non-scroll actions always reach nested children.
        let bounds = cx.bounds();
        if let Some(focused) = cx.focused_id() {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                if !child.contains_id(focused) {
                    continue;
                }
                let child_bounds = scrolled_child_bounds(
                    cx,
                    node,
                    bounds,
                    self.state.offset_x,
                    self.state.offset_y,
                );
                let mut child_cx = cx.with_bounds(child_bounds);
                let outcome = child.dispatch_action(&mut child_cx, action);
                if outcome.is_handled() {
                    return outcome;
                }
            }
        }

        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
        {
            let child_bounds =
                scrolled_child_bounds(cx, node, bounds, self.state.offset_x, self.state.offset_y);
            let mut child_cx = cx.with_bounds(child_bounds);
            let outcome = child.dispatch_action(&mut child_cx, action);
            if outcome.is_handled() {
                return outcome;
            }
        }

        ActionOutcome::Ignored
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        let bounds = cx.bounds();
        if let Some(focused) = cx.focused_id() {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                if !child.contains_id(focused) {
                    continue;
                }
                let child_bounds = scrolled_child_bounds(
                    cx,
                    node,
                    bounds,
                    self.state.offset_x,
                    self.state.offset_y,
                );
                let mut child_cx = cx.with_bounds(child_bounds);
                if child.handle_text_input_event(&mut child_cx, event) {
                    return true;
                }
            }
        }

        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
        {
            let child_bounds =
                scrolled_child_bounds(cx, node, bounds, self.state.offset_x, self.state.offset_y);
            let mut child_cx = cx.with_bounds(child_bounds);
            if child.handle_text_input_event(&mut child_cx, event) {
                return true;
            }
        }

        false
    }

    fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        let bounds = cx.bounds();
        if let Some(focused) = cx.focused_id() {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                if child.contains_id(focused) {
                    let child_bounds = scrolled_child_bounds(
                        cx,
                        node,
                        bounds,
                        self.state.offset_x,
                        self.state.offset_y,
                    );
                    return child
                        .handle_text_input_command(&mut cx.with_bounds(child_bounds), command);
                }
            }
        }
        self.children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
            .any(|(child, node)| {
                let child_bounds = scrolled_child_bounds(
                    cx,
                    node,
                    bounds,
                    self.state.offset_x,
                    self.state.offset_y,
                );
                child.handle_text_input_command(&mut cx.with_bounds(child_bounds), command)
            })
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) {
            self.state.scrollbar_dragging = false;
            self.state.scrollbar_hovered = false;
            self.state.drag_axis = None;
        }
        let mut handled = false;
        for child in self.children.iter_mut().rev() {
            handled |= child.handle_window_event(event);
        }
        handled
    }
}

fn scrolled_child_bounds(
    cx: &EventContext,
    node: NodeId,
    fallback: Bounds,
    offset_x: f32,
    offset_y: f32,
) -> Bounds {
    let child_bounds = cx.child_bounds(node).unwrap_or(fallback);
    Bounds::from_xywh(
        child_bounds.x() - offset_x,
        child_bounds.y() - offset_y,
        child_bounds.width(),
        child_bounds.height(),
    )
}

/// Create a new ScrollView
pub fn scroll_view() -> ScrollView {
    ScrollView::new()
}

#[cfg(test)]
mod tests;
