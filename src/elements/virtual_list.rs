//! A list that builds only the rows in view.

use crate::core::ElementId;
use crate::core::action::{ActionId, ActionOutcome};
use crate::core::color::Color;
use crate::core::event::{KeyEvent, MouseButton, ScrollEvent};
use crate::core::geometry::{Bounds, Edges};
use crate::core::style::{
    Background, Corners, Dimension as StyleDimension, FlexDirection, Overflow, Style,
};
use crate::core::text_editing::{TextInputCommand, TextInputEvent};
use crate::elements::element::{
    AnyElement, Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind,
    StableId, dispatch_action_to_children, style_to_taffy,
};
use crate::elements::{Div, ScrollbarVisibility, VariableList};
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
    // Wheel and track events move every sibling. Programmatic requests wait for layout.
    display_offset: f32,
    /// Largest measured height among lists sharing this position.
    viewport_height: f32,
    shared: bool,
    collecting: bool,
    press: Option<ScrollbarPress>,
    /// A row to bring into view at the next layout.
    pending_item: Option<usize>,
}

/// The parent can assign a different height after the list has chosen rows.
/// Keep the original scroll request until we know which rows are needed.
pub(crate) struct ListViewport {
    node: NodeId,
    handle: VirtualListHandle,
    estimated: f32,
    pub(crate) confirm_focus: bool,
    can_skip_shrink: bool,
    intrinsic_height: Option<f32>,
    requested: Option<f32>,
    item: Option<usize>,
}

impl ListViewport {
    /// Let flexible parents size the viewport, even for content taller than the window.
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

    pub(crate) fn measure(&self, tree: &taffy::TaffyTree<ElementId>) {
        let layout = tree.layout(self.node).expect("virtual list viewport");
        let mut state = self.handle.0.borrow_mut();
        if std::mem::take(&mut state.collecting) {
            state.viewport_height = 0.0;
        }
        state.viewport_height = state.viewport_height.max(layout.size.height);
    }

    pub(crate) fn needs_layout(&self) -> bool {
        let height = self.handle.0.borrow().viewport_height;
        height > self.estimated
            || (height > 0.0 && height < self.estimated && !self.can_skip_shrink)
    }

    // Restore the original request once per handle, including when a sibling
    // only appears after an outer list has been measured.
    pub(crate) fn finish(self, retry: bool) {
        if let Some(offset) = self.requested {
            let mut state = self.handle.0.borrow_mut();
            // Rebuilding a row can itself request a different scroll.
            if (retry || state.viewport_height <= 0.0)
                && state.offset == state.display_offset
                && state.pending_item.is_none()
            {
                state.offset = offset;
                state.pending_item = self.item;
            }
        }
    }
}

/// The scroll position of a [`VirtualList`].
///
/// Keep a handle per list across renders. Clones share the scroll position.
/// For matching content heights, the tallest viewport sets the shared scroll limit.
/// Give sibling lists that share a handle distinct IDs if they may move or be
/// removed, so focus and pending edits can follow the right list.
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
    /// A row taller than the view always aligns to the top.
    pub fn scroll_to_item(&self, index: usize) {
        self.0.borrow_mut().pending_item = Some(index);
    }

    /// Whether the scrollbar thumb is being dragged.
    pub fn is_dragging(&self) -> bool {
        matches!(self.0.borrow().press, Some(ScrollbarPress::Thumb(_)))
    }
}

#[derive(Debug, Clone, Copy)]
enum ScrollbarPress {
    Track,
    Thumb(f32),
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
/// Give each logical row or editor a unique, stable ID to keep its focus on
/// reorder. An ID reused for a different offscreen item can look like a move.
/// Rebuild after changing row data. A redraw reuses the current count and
/// callbacks, including the one used to cancel a scrolled-out edit.
pub struct VirtualList {
    id: StableId,
    style: Style,
    handle: VirtualListHandle,
    count: usize,
    row_height: f32,
    row: RowBuilder,
    scrollbar_visibility: ScrollbarVisibility,
    // Keep old callbacks out of the current tree even if a closed overlay skips layout.
    inherited_rows: Option<(Option<ElementId>, Vec<AnyElement>)>,
    pub(super) parent_moved: bool,
    // Preserve the row index, editor and callback validity until measurement.
    pending_focus: Option<Box<(usize, AnyElement, bool)>>,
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
        inherited_rows: None,
        parent_moved: false,
        pending_focus: None,
        first_row: 0,
        rows: Vec::new(),
        row_nodes: Vec::new(),
    }
}

impl VirtualList {
    /// Rebuilt lists choose their rows later, once layout knows the viewport.
    pub(crate) fn take_rows_from(&mut self, previous: &mut Self) {
        let same_id = (!self.id.is_explicit() && !previous.id.is_explicit())
            || self.id.get() == previous.id.get();
        let same = same_id && Rc::ptr_eq(&self.handle.0, &previous.handle.0);
        self.first_row = previous.first_row;
        let origin = same.then(|| previous.id.get());
        self.inherited_rows = Some((origin, std::mem::take(&mut previous.rows)));
    }

    pub(super) fn handle_key(&self) -> *const () {
        Rc::as_ptr(&self.handle.0).cast()
    }

    // A nested list builds its editor during layout. Match that list first.
    fn find_list(row: &AnyElement, f: impl Fn(&AnyElement) -> bool + Copy) -> Option<&AnyElement> {
        if row.list_handle().is_some() {
            return f(row).then_some(row);
        }
        row.children().iter().find_map(|c| Self::find_list(c, f))
    }

    fn match_row(&self, index: usize, old: &AnyElement, owner: Option<ElementId>) -> Option<usize> {
        fn explicit(id: &ElementId) -> bool {
            !id.is_derived() && !id.is_ephemeral()
        }
        let key = old.id().filter(explicit);
        let nested = owner.and_then(|id| Self::find_list(old, |list| list.contains_id(id)));
        let anchor = nested.and_then(AnyElement::id).or(owner).filter(explicit);
        if key.is_some() || anchor.is_some() {
            return self.rows.iter().position(|row| {
                row.id().filter(explicit) == key && anchor.is_none_or(|id| row.contains_id(id))
            });
        }
        if let (Some(list), Some(id)) = (nested, owner) {
            let same = |row: &AnyElement| row.list_handle() == list.list_handle();
            let i = self.rows.iter().position(|row| {
                row.id().filter(explicit).is_none() && Self::find_list(row, same).is_some()
            })?;
            // A handle can move, but a positional ID stays with its old slot.
            return (self.first_row + i == index || old.has_key_on_path(id)).then_some(i);
        }
        let i = index.checked_sub(self.first_row)?;
        let row = self.rows.get(i)?;
        row.id().filter(explicit).is_none().then_some(i)
    }

    fn focused_row(&self, cx: &EventContext) -> Option<usize> {
        let id = cx.focused_id()?;
        self.rows.iter().rposition(|row| row.contains_id(id))
    }

    fn composing(row: &AnyElement, owner: ElementId) -> bool {
        row.text_input_snapshot(owner)
            .is_some_and(|s| s.composition().is_some())
    }

    fn cancel_focus(cx: &mut LayoutContext, row: &mut AnyElement, live: bool) {
        if live && cx.focused.is_some_and(|id| Self::composing(row, id)) {
            let mut event = EventContext::new(Bounds::ZERO, cx.taffy, &mut cx.focused);
            row.handle_text_input_command(&mut event, &TextInputCommand::CancelComposition);
        }
        cx.focused = None;
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = StableId::explicit(id.into());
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
        self.flex_grow(1.0)
    }

    pub fn h_full(mut self) -> Self {
        self.style.set_height_dimension(StyleDimension::fill());
        self.flex_grow(1.0)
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
        let state = self.handle.0.borrow();
        let max_offset = self.max_offset(bounds.height().max(state.viewport_height));
        let share = if content > 0.0 {
            (bounds.height() / content).clamp(MIN_THUMB, 1.0)
        } else {
            1.0
        };
        let thumb_height = share * track.height();
        let progress = if max_offset > 0.0 {
            (state.display_offset / max_offset).clamp(0.0, 1.0)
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

    /// Handle thumb dragging and paging toward a track press.
    fn handle_scrollbar_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let primary = matches!(event.button, None | Some(MouseButton::Left));
        let press = self.handle.0.borrow().press;
        if press.is_some() && matches!(event.kind, PointerEventKind::Up) && primary {
            self.handle.0.borrow_mut().press = None;
            cx.request_redraw();
            return true;
        }
        let Some(scrollbar) = self.scrollbar_at(cx.layout_bounds()) else {
            return false;
        };
        let y = event.position.y;
        if press.is_none()
            && matches!(event.kind, PointerEventKind::Move)
            && cx.contains_pointer(event.position)
            && scrollbar.track.contains(event.position)
        {
            cx.set_cursor(crate::core::event::Cursor::Pointer);
            return false;
        }
        match (press, event.kind) {
            (Some(ScrollbarPress::Thumb(grab)), PointerEventKind::Move) if primary => {
                cx.set_cursor(crate::core::event::Cursor::Grabbing);
                self.apply_scroll(cx, |_| scrollbar.offset_for(y - grab));
            }
            (None, PointerEventKind::Down) if primary && cx.contains_pointer(event.position) => {
                if !scrollbar.track.contains(event.position) {
                    return false;
                }
                if scrollbar.thumb.contains(event.position) {
                    let grab = y - scrollbar.thumb.y();
                    self.handle.0.borrow_mut().press = Some(ScrollbarPress::Thumb(grab));
                    cx.set_cursor(crate::core::event::Cursor::Grabbing);
                    cx.request_redraw();
                    return true;
                }
                self.handle.0.borrow_mut().press = Some(ScrollbarPress::Track);
                let page = scrollbar.track.height();
                let step = if y < scrollbar.thumb.y() { -page } else { page };
                self.apply_scroll(cx, |offset| offset + step);
            }
            _ => return false,
        }
        true
    }

    fn apply_scroll(&self, cx: &EventContext, update: impl FnOnce(f32) -> f32) -> bool {
        let mut state = self.handle.0.borrow_mut();
        let height = cx.layout_bounds().height().max(state.viewport_height);
        let max = self.max_offset(height);
        state.offset = state.offset.min(max);
        let offset = update(state.offset).clamp(0.0, max);
        if offset == state.offset {
            return false;
        }
        state.offset = offset;
        state.display_offset = offset;
        state.pending_item = None;
        // A sibling may have a smaller overscan in pixels.
        let rows = self.built_rows();
        if state.shared
            || offset < rows.start as f32 * self.row_height
            || offset + height > rows.end as f32 * self.row_height
        {
            cx.request_layout();
        } else {
            cx.request_redraw();
        }
        true
    }

    /// Where row `index` of the built rows sits for a list at `bounds`.
    fn row_bounds(&self, bounds: Bounds, built_index: usize, offset: f32) -> Bounds {
        let y = bounds.y() + (self.first_row + built_index) as f32 * self.row_height - offset;
        Bounds::from_xywh(bounds.x(), y, bounds.width(), self.row_height)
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
        let (viewport_height, offset, requested, item) = {
            let mut state = self.handle.0.borrow_mut();
            state.shared = state.collecting;
            state.collecting = true;
            let mut height = state.viewport_height;
            if height <= 0.0 {
                height = self.style.height.unwrap_or(cx.available_space.height);
            }
            let requested = (!state.shared).then_some(state.offset);
            let item = requested.and_then(|_| state.pending_item.take());
            if let Some(index) = item
                && self.count > 0
            {
                let top = index.min(self.count - 1) as f32 * self.row_height;
                if self.row_height > height || top < state.offset {
                    state.offset = top;
                } else if top + self.row_height > state.offset + height {
                    state.offset = top + self.row_height - height;
                }
            }
            if !state.shared {
                state.offset = state.offset.min(self.max_offset(height)).max(0.0);
                state.display_offset = state.offset;
            }
            (height, state.display_offset, requested, item)
        };
        let range = self.rows_in_view(offset, viewport_height);
        let (inherited, rows) = match self.inherited_rows.take() {
            Some((origin, rows)) => (Some(origin), rows),
            None => (None, std::mem::take(&mut self.rows)),
        };
        let previous = self.first_row..self.first_row + rows.len();
        let mut kept: Vec<_> = rows.into_iter().map(Some).collect();
        let confirming = self.pending_focus.is_some();
        let mut focused = self.pending_focus.take().map(|row| *row);
        if !confirming
            && (inherited.is_some() || range != previous)
            && let Some(owner) = cx.focused
            && let Some(i) = kept
                .iter()
                .position(|row| row.as_ref().is_some_and(|row| row.contains_id(owner)))
        {
            let index = previous.start + i;
            let relocated =
                self.parent_moved && inherited.flatten().is_some_and(|id| id != self.id.get());
            if inherited == Some(None)
                || (relocated && !kept[i].as_ref().unwrap().has_key_on_path(owner))
            {
                cx.focused = None;
            } else if inherited.is_some() || !range.contains(&index) {
                focused = kept[i].take().map(|row| (index, row, inherited.is_none()));
            }
        }
        if inherited.is_some() {
            kept.clear();
        }
        self.rows = range
            .clone()
            .map(|index| {
                if !kept.is_empty()
                    && previous.contains(&index)
                    && let Some(row) = kept[index - previous.start].take()
                {
                    return row;
                }
                let mut row = (self.row)(index);
                // Constrain auto-height rows before layout to allow cache reuse.
                if let Some(div) = row.downcast_mut::<Div>() {
                    div.set_fixed_height(self.row_height);
                }
                row
            })
            .collect();
        self.first_row = range.start;
        let unowned = self.parent_moved && focused.is_none();
        if let Some((index, mut old, live)) = focused {
            if let Some(i) = self.match_row(index, &old, cx.focused) {
                let row = &mut self.rows[i];
                let moved = self.parent_moved || self.first_row + i != index;
                if moved {
                    VariableList::prepare_move(row, false);
                }
                row.reconcile(&mut old);
                // A moved editor can reject a preedit before receiving its implicit ID.
                if moved
                    && let Some(owner) = cx.focused
                    && Self::composing(&old, owner)
                    && !Self::composing(row, owner)
                {
                    // Rolling back through the old callback would overwrite the replacement.
                    cx.focused = None;
                    let mut event = EventContext::new(Bounds::ZERO, cx.taffy, &mut cx.focused);
                    crate::core::action::sync_focus(self, &mut event);
                }
            } else if !cx.confirm_list_focus && range.len() < self.count {
                self.pending_focus = Some(Box::new((index, old, live)));
            } else {
                Self::cancel_focus(cx, &mut old, live);
            }
        }
        self.parent_moved &= self.pending_focus.is_some();
        let before = cx.list_viewports.len();
        self.row_nodes = (range.start as u64..)
            .zip(self.rows.iter_mut())
            .map(|(index, row)| {
                let node = cx.layout_child_at(index, row);
                // Only containers need descendants laid out at the row height.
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
        // A newly mounted or moved list can reuse a removed sibling's field ID.
        if unowned && cx.focused.is_some_and(|id| self.contains_id(id)) {
            cx.focused = None;
        }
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
        // Natural height is independent of the number of prebuilt rows.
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
        // Extra built rows are harmless unless they can affect focus or a nested list.
        let leaf = before == cx.list_viewports.len() && cx.focused.is_none();
        cx.list_viewports.push(ListViewport {
            node,
            handle: self.handle.clone(),
            estimated: viewport_height,
            confirm_focus: self.pending_focus.is_some(),
            can_skip_shrink: leaf && item.is_none() && requested.is_none_or(|y| y == offset),
            intrinsic_height,
            requested,
            item,
        });
        node
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        let offset = {
            let state = self.handle.0.borrow();
            cx.scene.pending_scroll_layout |= bounds.height() > 0.0
                && (state.offset != state.display_offset || state.pending_item.is_some());
            state.display_offset
        };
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
            let row_bounds = self.row_bounds(bounds, built_index, offset);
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
        let offset = self.handle.0.borrow().display_offset;
        for built_index in (0..self.rows.len()).rev() {
            let row_bounds = self.row_bounds(bounds, built_index, offset);
            let mut row_cx = cx.with_bounds_and_hit_clip(row_bounds, bounds);
            if self.rows[built_index].handle_pointer_event(&mut row_cx, event) && !is_move {
                return true;
            }
        }
        false
    }

    fn handle_scroll_event(&mut self, cx: &mut EventContext, event: &ScrollEvent) -> bool {
        let bounds = cx.layout_bounds();
        let offset = self.handle.0.borrow().display_offset;
        for built_index in (0..self.rows.len()).rev() {
            let row_bounds = self.row_bounds(bounds, built_index, offset);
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
        self.apply_scroll(cx, |offset| offset + event.delta_y)
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        let focused = self.focused_row(cx);
        if focused.is_some_and(|i| self.rows[i].handle_key_event(cx, event)) {
            return true;
        }
        self.rows
            .iter_mut()
            .enumerate()
            .rev()
            .any(|(i, row)| Some(i) != focused && row.handle_key_event(cx, event))
    }

    fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        dispatch_action_to_children(&mut self.rows, cx, action)
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        self.focused_row(cx)
            .is_some_and(|i| self.rows[i].handle_text_input_event(cx, event))
    }

    fn handle_text_input_command(&mut self, cx: &mut EventContext, cmd: &TextInputCommand) -> bool {
        self.focused_row(cx)
            .is_some_and(|i| self.rows[i].handle_text_input_command(cx, cmd))
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) {
            self.handle.0.borrow_mut().press = None;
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

#[cfg(test)]
mod tests;
