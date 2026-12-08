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
    StableId,
};
use crate::renderer::Primitive;
use crate::renderer::text::TextMeasureCache;
use smallvec::SmallVec;
use taffy::prelude::*;

mod state;
pub use state::{ScrollMetrics, ScrollState};
mod element;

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

    pub fn id(mut self, id: ElementId) -> Self {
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
            self.state.scrollbar_hovered = previous.state.scrollbar_hovered;
            self.state.scrollbar_dragging = previous.state.scrollbar_dragging;
            self.state.drag_axis = previous.state.drag_axis;
            self.state.drag_grab = previous.state.drag_grab;
        }
    }

    fn vertical_scrollbar_geometry(&self, bounds: Bounds) -> Option<(Bounds, Bounds)> {
        let (show_x, show_y) = self.should_show_scrollbar();
        if !show_y || self.state.max_scroll_y() <= 0.0 {
            return None;
        }
        let (thumb_pos, thumb_size) = self.state.scrollbar_y();
        let track_height = (bounds.height() - if show_x { self.scrollbar_width } else { 0.0 }).max(0.0);
        if track_height <= 0.0 {
            return None;
        }
        let track_x = bounds.max_x() - self.scrollbar_width;
        let track_y = bounds.y();
        let track = Bounds::from_xywh(track_x, track_y, self.scrollbar_width, track_height);
        let thumb_height = (thumb_size * track_height).max(20.0_f32.min(track_height));
        let travel = (track_height - thumb_height).max(0.0);
        let scroll_ratio = (self.state.offset_y / self.state.max_scroll_y()).clamp(0.0, 1.0);
        let thumb_y = if travel > 0.0 {
            track_y + scroll_ratio * travel
        } else {
            track_y + thumb_pos * track_height
        };
        let thumb = Bounds::from_xywh(
            track_x + 1.0,
            thumb_y,
            (self.scrollbar_width - 2.0).max(1.0),
            thumb_height,
        );
        Some((track, thumb))
    }

    fn horizontal_scrollbar_geometry(&self, bounds: Bounds) -> Option<(Bounds, Bounds)> {
        let (show_x, show_y) = self.should_show_scrollbar();
        if !show_x || self.state.max_scroll_x() <= 0.0 {
            return None;
        }
        let (thumb_pos, thumb_size) = self.state.scrollbar_x();
        let track_width = (bounds.width() - if show_y { self.scrollbar_width } else { 0.0 }).max(0.0);
        if track_width <= 0.0 {
            return None;
        }
        let track_x = bounds.x();
        let track_y = bounds.max_y() - self.scrollbar_width;
        let track = Bounds::from_xywh(track_x, track_y, track_width, self.scrollbar_width);
        let thumb_width = (thumb_size * track_width).max(20.0_f32.min(track_width));
        let travel = (track_width - thumb_width).max(0.0);
        let scroll_ratio = (self.state.offset_x / self.state.max_scroll_x()).clamp(0.0, 1.0);
        let thumb_x = if travel > 0.0 {
            track_x + scroll_ratio * travel
        } else {
            track_x + thumb_pos * track_width
        };
        let thumb = Bounds::from_xywh(
            thumb_x,
            track_y + 1.0,
            thumb_width,
            (self.scrollbar_width - 2.0).max(1.0),
        );
        Some((track, thumb))
    }

    fn handle_scrollbar_pointer(&mut self, cx: &mut EventContext, event: &PointerEvent, bounds: Bounds) -> bool {
        if !self.can_scroll() {
            return false;
        }
        let primary = matches!(
            event.button,
            None | Some(crate::core::event::MouseButton::Left)
        );
        let v_bar = self.vertical_scrollbar_geometry(bounds);
        let h_bar = self.horizontal_scrollbar_geometry(bounds);

        match event.kind {
            PointerEventKind::Move => {
                if self.state.scrollbar_dragging && primary {
                    cx.set_cursor(crate::core::event::Cursor::Grabbing);
                    let before = (self.state.offset_x, self.state.offset_y);
                    match self.state.drag_axis {
                        Some(state::ScrollbarDragAxis::Vertical) => {
                            if let Some((track, thumb)) = v_bar {
                                let travel = (track.height() - thumb.height()).max(1.0);
                                let thumb_top = event.position.y - self.state.drag_grab;
                                let ratio = ((thumb_top - track.y()) / travel).clamp(0.0, 1.0);
                                self.state.scroll_to(
                                    self.state.offset_x,
                                    ratio * self.state.max_scroll_y(),
                                );
                            }
                        }
                        Some(state::ScrollbarDragAxis::Horizontal) => {
                            if let Some((track, thumb)) = h_bar {
                                let travel = (track.width() - thumb.width()).max(1.0);
                                let thumb_left = event.position.x - self.state.drag_grab;
                                let ratio = ((thumb_left - track.x()) / travel).clamp(0.0, 1.0);
                                self.state.scroll_to(
                                    ratio * self.state.max_scroll_x(),
                                    self.state.offset_y,
                                );
                            }
                        }
                        None => {}
                    }
                    if (self.state.offset_x, self.state.offset_y) != before {
                        if let Some(handler) = &self.on_scroll {
                            handler(self.state.offset_x, self.state.offset_y);
                        }
                        cx.request_redraw();
                    }
                    return true;
                }
                let on_bar = cx.contains_pointer(event.position)
                    && (v_bar.is_some_and(|(track, _)| track.contains(event.position))
                        || h_bar.is_some_and(|(track, _)| track.contains(event.position)));
                if self.state.scrollbar_hovered != on_bar {
                    self.state.scrollbar_hovered = on_bar;
                    cx.request_redraw();
                }
                if on_bar {
                    cx.set_cursor(crate::core::event::Cursor::Pointer);
                }
                false
            }
            PointerEventKind::Down if primary && cx.contains_pointer(event.position) => {
                if let Some((track, thumb)) = v_bar
                    && track.contains(event.position)
                {
                    let grab = if thumb.contains(event.position) {
                        event.position.y - thumb.y()
                    } else {
                        let travel = (track.height() - thumb.height()).max(1.0);
                        let target_top = event.position.y - thumb.height() * 0.5;
                        let ratio = ((target_top - track.y()) / travel).clamp(0.0, 1.0);
                        let before = self.state.offset_y;
                        self.state
                            .scroll_to(self.state.offset_x, ratio * self.state.max_scroll_y());
                        if self.state.offset_y != before
                            && let Some(handler) = &self.on_scroll
                        {
                            handler(self.state.offset_x, self.state.offset_y);
                        }
                        thumb.height() * 0.5
                    };
                    self.state.scrollbar_dragging = true;
                    self.state.drag_axis = Some(state::ScrollbarDragAxis::Vertical);
                    self.state.drag_grab = grab;
                    cx.set_cursor(crate::core::event::Cursor::Grabbing);
                    cx.request_redraw();
                    return true;
                }
                if let Some((track, thumb)) = h_bar
                    && track.contains(event.position)
                {
                    let grab = if thumb.contains(event.position) {
                        event.position.x - thumb.x()
                    } else {
                        let travel = (track.width() - thumb.width()).max(1.0);
                        let target_left = event.position.x - thumb.width() * 0.5;
                        let ratio = ((target_left - track.x()) / travel).clamp(0.0, 1.0);
                        let before = self.state.offset_x;
                        self.state
                            .scroll_to(ratio * self.state.max_scroll_x(), self.state.offset_y);
                        if self.state.offset_x != before
                            && let Some(handler) = &self.on_scroll
                        {
                            handler(self.state.offset_x, self.state.offset_y);
                        }
                        thumb.width() * 0.5
                    };
                    self.state.scrollbar_dragging = true;
                    self.state.drag_axis = Some(state::ScrollbarDragAxis::Horizontal);
                    self.state.drag_grab = grab;
                    cx.set_cursor(crate::core::event::Cursor::Grabbing);
                    cx.request_redraw();
                    return true;
                }
                false
            }
            PointerEventKind::Up if self.state.scrollbar_dragging && primary => {
                self.state.scrollbar_dragging = false;
                self.state.drag_axis = None;
                cx.request_redraw();
                true
            }
            _ => false,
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

/// Create a new ScrollView
pub fn scroll_view() -> ScrollView {
    ScrollView::new()
}

#[cfg(test)]
mod tests;
