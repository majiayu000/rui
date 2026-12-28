//! A list that builds only the rows in view.

use crate::core::ElementId;
use crate::core::color::Color;
use crate::core::event::{KeyEvent, ScrollEvent};
use crate::core::geometry::{Bounds, Edges};
use crate::core::style::{
    Background, Corners, Dimension as StyleDimension, FlexDirection, Overflow, Style,
};
use crate::core::text_editing::{TextInputCommand, TextInputEvent};
use crate::elements::element::{
    AnyElement, Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind,
    StableId, dispatch_action_to_children, style_to_taffy,
};
use crate::elements::{Div, ScrollbarVisibility};
use crate::renderer::Primitive;
use crate::renderer::text::TextMeasureCache;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use taffy::TraversePartialTree as _;
use taffy::prelude::*;

/// Rows built beyond each edge of the view, so a short scroll shows built rows.
const OVERSCAN_ROWS: usize = 2;
/// Width of the scrollbar track along the list's right edge, as ScrollView's.
const SCROLLBAR_WIDTH: f32 = 8.0;
/// Smallest thumb, as a share of the track, so a long list's thumb can be grabbed.
const MIN_THUMB: f32 = 0.1;

#[derive(Debug, Default)]
struct ScrollState {
    offset: f32,
    /// Height the list had when it was last painted; 0 before the first paint.
    viewport_height: f32,
    /// While the thumb is dragged: where in the thumb the pointer took it.
    drag: Option<f32>,
    /// A row to bring into view at the next layout.
    pending_item: Option<usize>,
}

/// The parent can assign a different height after the list has chosen rows.
/// Keep the original scroll request until we know which rows are needed.
pub(crate) struct ListViewport {
    node: NodeId,
    handle: VirtualListHandle,
    estimated: f32,
    intrinsic_height: Option<f32>,
    offset: f32,
    item: Option<usize>,
}

impl ListViewport {
    /// A growing or stretched list already gets its height from its parent.
    /// Other long lists may need more than the window in a scroll container.
    pub(crate) fn fit_parent(&self, tree: &mut taffy::TaffyTree<ElementId>) {
        let (Some(height), Some(parent)) = (self.intrinsic_height, tree.parent(self.node)) else {
            return;
        };
        let parent = tree.style(parent).expect("list parent");
        let style = tree.style(self.node).expect("list viewport");
        let fills_height = match parent.flex_direction {
            taffy::FlexDirection::Column | taffy::FlexDirection::ColumnReverse => {
                style.flex_grow > 0.0
            }
            _ => matches!(parent.align_items, None | Some(taffy::AlignItems::Stretch)),
        };
        if !fills_height {
            let mut style = style.clone();
            style.size.height = Dimension::Percent(1.0);
            style.max_size.height = Dimension::Length(height);
            tree.set_style(self.node, style).expect("list viewport");
        }
    }

    pub(crate) fn update(self, tree: &taffy::TaffyTree<ElementId>, retry: bool) -> bool {
        let height = tree
            .layout(self.node)
            .expect("virtual list viewport")
            .size
            .height;
        let mut state = self.handle.0.borrow_mut();
        state.viewport_height = height;
        if height > 0.0 && (retry || height == self.estimated) {
            return false;
        }
        // A smaller viewport is already covered unless it changes a scroll request.
        if height < self.estimated && state.offset == self.offset && self.item.is_none() {
            return false;
        }
        state.offset = self.offset;
        state.pending_item = self.item;
        height > 0.0
    }
}

/// The scroll position of a [`VirtualList`].
///
/// Keep one in the view and pass it to the list on every render: the position then
/// survives rebuilds and changes to the data. Clones share one position.
#[derive(Debug, Clone, Default)]
pub struct VirtualListHandle(Rc<RefCell<ScrollState>>);

impl VirtualListHandle {
    pub fn new() -> Self {
        Self::default()
    }

    /// Distance scrolled from the top, in pixels.
    pub fn offset(&self) -> f32 {
        self.0.borrow().offset
    }

    /// Scroll to `offset`; the list clamps it to its content when laid out.
    pub fn scroll_to(&self, offset: f32) {
        let mut state = self.0.borrow_mut();
        state.offset = offset.max(0.0);
        state.pending_item = None;
    }

    /// Scroll as little as needed to show row `index` whole at the next layout:
    /// a row above the view comes to its top, one below it to its bottom.
    pub fn scroll_to_item(&self, index: usize) {
        self.0.borrow_mut().pending_item = Some(index);
    }

    /// Whether the scrollbar thumb is being dragged.
    pub fn is_dragging(&self) -> bool {
        self.0.borrow().drag.is_some()
    }
}

/// The scrollbar of a list at `bounds`: its track and thumb.
#[derive(Clone, Copy)]
struct Scrollbar {
    track: Bounds,
    thumb: Bounds,
    max_offset: f32,
}

impl Scrollbar {
    /// Offset that puts the thumb's top at `thumb_top`.
    fn offset_for(&self, thumb_top: f32) -> f32 {
        let travel = self.track.height() - self.thumb.height();
        if travel <= 0.0 {
            return 0.0;
        }
        ((thumb_top - self.track.y()) / travel * self.max_offset).clamp(0.0, self.max_offset)
    }
}

type RowBuilder = Box<dyn Fn(usize) -> AnyElement>;

/// A vertical list of `count` rows of equal height that builds, lays out and paints
/// only the rows in view. Rows are built during layout by `row(index)`.
pub struct VirtualList {
    id: StableId,
    style: Style,
    handle: VirtualListHandle,
    count: usize,
    row_height: f32,
    row: RowBuilder,
    scrollbar_visibility: ScrollbarVisibility,
    first_row: usize,
    rows: Vec<AnyElement>,
    row_nodes: Vec<NodeId>,
}

/// A [`VirtualList`] of `count` rows, each `row_height` tall, built by `row(index)`.
pub fn virtual_list<E: Into<AnyElement>>(
    handle: &VirtualListHandle,
    count: usize,
    row_height: f32,
    row: impl Fn(usize) -> E + 'static,
) -> VirtualList {
    let style = Style {
        flex_direction: FlexDirection::Column,
        flex_shrink: 1.0,
        overflow_x: Overflow::Hidden,
        overflow_y: Overflow::Hidden,
        ..Style::default()
    };
    VirtualList {
        id: StableId::new(),
        style,
        handle: handle.clone(),
        count,
        row_height: row_height.max(1.0),
        row: Box::new(move |index| row(index).into()),
        scrollbar_visibility: ScrollbarVisibility::default(),
        first_row: 0,
        rows: Vec::new(),
        row_nodes: Vec::new(),
    }
}

impl VirtualList {
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.style.set_width_dimension(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.style.set_height_dimension(height);
        self
    }

    pub fn w_full(mut self) -> Self {
        self.style.set_width_dimension(StyleDimension::fill());
        self.style.flex_grow = 1.0;
        self
    }

    pub fn h_full(mut self) -> Self {
        self.style.set_height_dimension(StyleDimension::fill());
        self.style.flex_grow = 1.0;
        self
    }

    pub fn flex_grow(mut self, grow: f32) -> Self {
        self.style.flex_grow = grow;
        self
    }

    pub fn bg(mut self, color: impl Into<Color>) -> Self {
        self.style.background = Background::Solid(color.into());
        self
    }

    /// When the scrollbar shows: by default only while the rows overflow.
    pub fn scrollbar(mut self, visibility: ScrollbarVisibility) -> Self {
        self.scrollbar_visibility = visibility;
        self
    }

    /// Rows built in the last layout.
    pub fn built_rows(&self) -> Range<usize> {
        self.first_row..self.first_row + self.rows.len()
    }

    /// Rows that intersect a view `height` tall at `offset`, plus overscan.
    fn rows_in_view(&self, offset: f32, height: f32) -> Range<usize> {
        let first = (offset / self.row_height).floor() as usize;
        let last = ((offset + height) / self.row_height).ceil() as usize;
        first.saturating_sub(OVERSCAN_ROWS)..(last + OVERSCAN_ROWS).min(self.count)
    }

    fn max_offset(&self, viewport_height: f32) -> f32 {
        (self.count as f32 * self.row_height - viewport_height).max(0.0)
    }

    /// The scrollbar of the list at `bounds`, when it shows.
    fn scrollbar_at(&self, bounds: Bounds) -> Option<Scrollbar> {
        let content = self.count as f32 * self.row_height;
        let shown = match self.scrollbar_visibility {
            ScrollbarVisibility::Always => true,
            ScrollbarVisibility::Never => false,
            ScrollbarVisibility::Auto | ScrollbarVisibility::Hover => content > bounds.height(),
        };
        if !shown || bounds.height() <= 0.0 {
            return None;
        }
        let track = Bounds::from_xywh(
            bounds.max_x() - SCROLLBAR_WIDTH,
            bounds.y(),
            SCROLLBAR_WIDTH,
            bounds.height(),
        );
        let max_offset = self.max_offset(bounds.height());
        let share = if content > 0.0 {
            (bounds.height() / content).clamp(MIN_THUMB, 1.0)
        } else {
            1.0
        };
        let thumb_height = share * track.height();
        let progress = if max_offset > 0.0 {
            (self.handle.offset() / max_offset).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let thumb = Bounds::from_xywh(
            track.x(),
            track.y() + progress * (track.height() - thumb_height),
            SCROLLBAR_WIDTH,
            thumb_height,
        );
        Some(Scrollbar {
            track,
            thumb,
            max_offset,
        })
    }

    /// Drag the thumb, or move a page toward a press on the track. Returns
    /// whether the scrollbar took the event.
    fn handle_scrollbar_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let primary = matches!(
            event.button,
            None | Some(crate::core::event::MouseButton::Left)
        );
        let drag = self.handle.0.borrow().drag;
        if drag.is_some() && matches!(event.kind, PointerEventKind::Up) && primary {
            self.handle.0.borrow_mut().drag = None;
            cx.request_redraw();
            return true;
        }
        let Some(scrollbar) = self.scrollbar_at(cx.layout_bounds()) else {
            return false;
        };
        let y = event.position.y;
        if drag.is_none()
            && matches!(event.kind, PointerEventKind::Move)
            && cx.contains_pointer(event.position)
            && scrollbar.track.contains(event.position)
        {
            cx.set_cursor(crate::core::event::Cursor::Pointer);
            return false;
        }
        let offset = match (drag, event.kind) {
            (Some(grab), PointerEventKind::Move) if primary => {
                cx.set_cursor(crate::core::event::Cursor::Grabbing);
                scrollbar.offset_for(y - grab)
            }
            (None, PointerEventKind::Down) if primary && cx.contains_pointer(event.position) => {
                if !scrollbar.track.contains(event.position) {
                    return false;
                }
                if scrollbar.thumb.contains(event.position) {
                    self.handle.0.borrow_mut().drag = Some(y - scrollbar.thumb.y());
                    cx.set_cursor(crate::core::event::Cursor::Grabbing);
                    cx.request_redraw();
                    return true;
                }
                let page = scrollbar.track.height();
                let step = if y < scrollbar.thumb.y() { -page } else { page };
                (self.handle.offset() + step).clamp(0.0, scrollbar.max_offset)
            }
            _ => return false,
        };
        let mut state = self.handle.0.borrow_mut();
        if state.offset != offset {
            state.offset = offset;
            state.pending_item = None;
            cx.request_redraw();
        }
        true
    }

    /// Where row `index` of the built rows sits for a list at `bounds`.
    fn row_bounds(&self, bounds: Bounds, built_index: usize) -> Bounds {
        let index = self.first_row + built_index;
        Bounds::from_xywh(
            bounds.x(),
            bounds.y() + index as f32 * self.row_height - self.handle.offset(),
            bounds.width(),
            self.row_height,
        )
    }
}

impl Element for VirtualList {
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
        let viewport_height = {
            let state = self.handle.0.borrow();
            if state.viewport_height > 0.0 {
                state.viewport_height
            } else {
                self.style.height.unwrap_or(cx.available_space.height)
            }
        };
        let (offset, requested, item) = {
            let mut state = self.handle.0.borrow_mut();
            let requested = state.offset;
            let item = state.pending_item.take();
            if let Some(index) = item
                && self.count > 0
            {
                let top = index.min(self.count - 1) as f32 * self.row_height;
                if top < state.offset {
                    state.offset = top;
                } else if top + self.row_height > state.offset + viewport_height {
                    state.offset = top + self.row_height - viewport_height;
                }
            }
            state.offset = state.offset.min(self.max_offset(viewport_height)).max(0.0);
            (state.offset, requested, item)
        };

        let range = self.rows_in_view(offset, viewport_height);
        // Rows still in view keep their instance, and with it element state such as
        // a pressed button; only rows entering the view are built.
        let previous = self.first_row..self.first_row + self.rows.len();
        let mut kept: Vec<Option<AnyElement>> = std::mem::take(&mut self.rows)
            .into_iter()
            .map(Some)
            .collect();
        self.rows = range
            .clone()
            .map(|index| {
                if previous.contains(&index)
                    && let Some(row) = kept[index - previous.start].take()
                {
                    return row;
                }
                let mut row = (self.row)(index);
                // Apply the constraint before layout so rebuilding a container
                // row can reuse its cached layout, even with an auto height.
                if let Some(div) = row.downcast_mut::<Div>() {
                    div.set_fixed_height(self.row_height);
                }
                row
            })
            .collect();
        self.first_row = range.start;
        // Rows take their row index as position, so scrolling keeps identities.
        self.row_nodes = (range.start as u64..)
            .zip(self.rows.iter_mut())
            .map(|(index, row)| {
                let node = cx.layout_child_at(index, row);
                // A leaf is painted directly in row_bounds. Only containers
                // need their descendants laid out at that height.
                if cx.taffy.child_count(node) == 0 {
                    return node;
                }
                let height = Dimension::Length(self.row_height);
                let style = cx.taffy.style(node).expect("virtual list row");
                if style.min_size.height != height || style.max_size.height != height {
                    let mut style = style.clone();
                    style.min_size.height = height;
                    style.max_size.height = height;
                    cx.taffy.set_style(node, style).expect("virtual list row");
                }
                node
            })
            .collect();
        // Extra rows scroll inside this viewport, never in its ancestors.
        let mut style = style_to_taffy(&self.style);
        style.overflow = taffy::Point {
            x: taffy::Overflow::Hidden,
            y: taffy::Overflow::Hidden,
        };
        // Fit the parent along either flex axis without shrinking explicit sizes.
        style.min_size = style.size.map(|size| match size {
            Dimension::Length(_) => size,
            _ => Dimension::Auto,
        });
        // Keep the natural height independent of the number of prebuilt rows.
        // A definite height supplied by the parent still sizes the viewport.
        let content_height = self.count as f32 * self.row_height;
        let intrinsic_height = (style.size.height == Dimension::Auto
            && content_height > cx.available_space.height)
            .then_some(content_height);
        let rows = taffy::Style {
            display: taffy::Display::Block,
            size: taffy::Size {
                width: Dimension::Percent(1.0),
                height: Dimension::Length(content_height.min(cx.available_space.height)),
            },
            overflow: style.overflow,
            flex_shrink: 0.0,
            ..Default::default()
        };
        let content = cx
            .new_with_children(rows, &self.row_nodes)
            .expect("virtual list content");
        let node = cx
            .new_with_children(style, &[content])
            .expect("Failed to create virtual list layout node");
        cx.list_viewports.push(ListViewport {
            node,
            handle: self.handle.clone(),
            estimated: viewport_height,
            intrinsic_height,
            offset: requested,
            item,
        });
        node
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        if (self.handle.0.borrow().viewport_height - bounds.height()).abs() > f32::EPSILON {
            self.handle.0.borrow_mut().viewport_height = bounds.height();
        }
        if let Background::Solid(color) = &self.style.background {
            cx.paint(Primitive::Quad {
                bounds,
                background: color.to_rgba(),
                border_color: self.style.border.color.to_rgba(),
                border_widths: self.style.border.width,
                corner_radii: self.style.border.radius,
            });
        }

        cx.scene.push_layer(bounds);
        for built_index in 0..self.rows.len() {
            let row_bounds = self.row_bounds(bounds, built_index);
            if !row_bounds.intersects(&bounds) {
                continue;
            }
            let mut row_cx = cx.with_bounds(row_bounds);
            self.rows[built_index].paint(&mut row_cx);
        }
        cx.scene.pop_layer();

        if let Some(scrollbar) = self.scrollbar_at(bounds) {
            let thumb_alpha = if self.handle.is_dragging() { 0.5 } else { 0.2 };
            for (bounds, alpha) in [(scrollbar.track, 0.05), (scrollbar.thumb, thumb_alpha)] {
                cx.paint(Primitive::Quad {
                    bounds,
                    background: Color::hex(0x000000).with_alpha(alpha).to_rgba(),
                    border_color: crate::core::color::Rgba::TRANSPARENT,
                    border_widths: Edges::ZERO,
                    corner_radii: Corners::all(SCROLLBAR_WIDTH / 2.0),
                });
            }
        }
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        for row in &mut self.rows {
            row.refresh_text_geometry(text_measurer);
        }
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        // The scrollbar sits over the rows, so it sees the pointer first.
        if self.handle_scrollbar_event(cx, event) {
            return true;
        }
        let bounds = cx.layout_bounds();
        let is_move = matches!(event.kind, PointerEventKind::Move);
        let mut handled = false;
        for built_index in (0..self.rows.len()).rev() {
            let row_bounds = self.row_bounds(bounds, built_index);
            let mut row_cx = cx.with_bounds_and_hit_clip(row_bounds, bounds);
            if self.rows[built_index].handle_pointer_event(&mut row_cx, event) && !is_move {
                handled = true;
                break;
            }
        }
        handled
    }

    fn handle_scroll_event(&mut self, cx: &mut EventContext, event: &ScrollEvent) -> bool {
        let bounds = cx.layout_bounds();
        for built_index in (0..self.rows.len()).rev() {
            let row_bounds = self.row_bounds(bounds, built_index);
            // Overscan rows have no painted overlays to receive a wheel.
            if !row_bounds.intersects(&bounds) {
                continue;
            }
            let mut row_cx = cx.with_bounds_and_hit_clip(row_bounds, bounds);
            if self.rows[built_index].handle_scroll_event(&mut row_cx, event) {
                return true;
            }
        }
        if cx.hit_target().is_some() || !cx.contains_pointer(event.position) || event.delta_y == 0.0
        {
            return false;
        }
        let max = self.max_offset(bounds.height());
        let offset = self.handle.offset();
        let next = (offset + event.delta_y).clamp(0.0, max);
        if next == offset {
            return false;
        }
        self.handle.0.borrow_mut().offset = next;
        cx.request_redraw();
        true
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        let mut tried_focused = None;
        if let Some(focused) = cx.focused_id() {
            for (i, row) in self.rows.iter_mut().enumerate().rev() {
                if row.contains_id(focused) {
                    tried_focused = Some(i);
                    if row.handle_key_event(cx, event) {
                        return true;
                    }
                    break;
                }
            }
        }
        for (i, row) in self.rows.iter_mut().enumerate().rev() {
            if tried_focused == Some(i) {
                continue;
            }
            if row.handle_key_event(cx, event) {
                return true;
            }
        }
        false
    }

    fn dispatch_action(
        &mut self,
        cx: &mut EventContext,
        action: &crate::core::action::ActionId,
    ) -> crate::core::action::ActionOutcome {
        dispatch_action_to_children(&mut self.rows, cx, action)
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        if let Some(focused) = cx.focused_id()
            && let Some(row) = self
                .rows
                .iter_mut()
                .rev()
                .find(|row| row.contains_id(focused))
        {
            return row.handle_text_input_event(cx, event);
        }
        false
    }

    fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        if let Some(focused) = cx.focused_id()
            && let Some(row) = self
                .rows
                .iter_mut()
                .rev()
                .find(|row| row.contains_id(focused))
        {
            return row.handle_text_input_command(cx, command);
        }
        false
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) {
            self.handle.0.borrow_mut().drag = None;
        }
        let mut handled = false;
        for row in self.rows.iter_mut().rev() {
            handled |= row.handle_window_event(event);
        }
        handled
    }

    fn children(&self) -> &[AnyElement] {
        &self.rows
    }

    fn children_mut(&mut self) -> &mut [AnyElement] {
        &mut self.rows
    }
}
