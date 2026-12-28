//! Variable-height rows with stable item anchors and an explicit viewport.
use crate::core::event::{KeyEvent, ScrollEvent};
use crate::core::text_editing::{TextInputCommand, TextInputEvent};
use crate::core::{
    ElementId,
    color::Color,
    geometry::Bounds,
    style::{Background, Style},
};
use crate::elements::{
    Input, TextArea, VirtualList, div,
    element::{
        AnyElement, Element, EventContext, LayoutContext, PaintContext, PointerEvent,
        PointerEventKind, StableId, dispatch_action_to_children, style_to_taffy,
    },
};
use crate::renderer::{Primitive, text::TextMeasureCache};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
};
use taffy::prelude::*;

const ESTIMATE: f32 = 40.0;
const OVERSCAN: f32 = 80.0;

#[derive(Clone, Copy)]
enum ScrollTarget {
    Item(ElementId),
    Offset(f32),
    // Wheel movement is relative to the reading anchor, even across a prepend.
    Delta(f32),
}

#[derive(Default)]
struct State {
    ids: Vec<ElementId>,
    heights: HashMap<ElementId, f32>,
    invalid: HashSet<ElementId>,
    anchor: Option<(ElementId, f32)>,
    width: f32,
    offset: f32,
    total: f32,
    metrics_dirty: bool,
    pending: Option<ScrollTarget>,
}

/// Persistent reading position. Keep one handle per list across view renders.
#[derive(Clone, Default)]
pub struct VariableListHandle(Rc<RefCell<State>>);
impl VariableListHandle {
    pub fn new() -> Self {
        Self::default()
    }
    /// First visible item and pixel offset inside it, after layout.
    pub fn anchor(&self) -> Option<(ElementId, f32)> {
        self.0.borrow().anchor
    }
    /// Estimated distance from the start; unknown rows use an internal estimate.
    pub fn offset(&self) -> f32 {
        self.0.borrow().offset
    }
    /// Estimated total height, exact only once all rows have been measured.
    pub fn estimated_total_height(&self) -> f32 {
        self.0.borrow().total
    }
    /// Rebuild and remeasure this row at its next visible layout.
    /// If focused, cancel the composition locally and clear focus. A removed or
    /// invalidated editor no longer writes to the model through its old callback.
    pub fn invalidate(&self, id: ElementId) {
        let mut s = self.0.borrow_mut();
        s.metrics_dirty = true;
        s.heights.remove(&id);
        s.invalid.insert(id);
    }
    /// Place this item at the top without building intervening rows.
    pub fn scroll_to_item(&self, id: ElementId) {
        self.0.borrow_mut().pending = Some(ScrollTarget::Item(id));
    }
    /// Scroll to an estimated pixel position. Prefer item IDs for distant jumps.
    pub fn scroll_to(&self, offset: f32) {
        assert!(offset.is_finite(), "VariableList offset must be finite");
        self.0.borrow_mut().pending = Some(ScrollTarget::Offset(offset.max(0.0)));
    }
}

/// A variable-height vertical list. Requires finite positive `.w()` and `.h()`.
/// IDs must be unique and stable, rows must have a positive measured height.
/// Metadata reconciliation is O(N); building and measuring visit nearby rows.
pub struct VariableList {
    id: StableId,
    style: Style,
    handle: VariableListHandle,
    ids: Vec<ElementId>,
    row: Box<dyn Fn(ElementId) -> AnyElement>,
    rows: Vec<AnyElement>,
    row_ids: Vec<ElementId>,
    // Last layout position tells whether a retained callback captured a stale index.
    geometry: Vec<(f32, f32, usize)>,
    pending_rows: Vec<(ElementId, AnyElement)>,
    width: f32,
    height: f32,
    reset_rows: bool,
    parent_moved: bool,
}

// A contiguous prepend or append preserves the validated old sequence.
fn added_ids<'a>(old: &[ElementId], new: &'a [ElementId]) -> Option<&'a [ElementId]> {
    new.strip_prefix(old).or_else(|| new.strip_suffix(old))
}

pub fn variable_list<E: Into<AnyElement>>(
    handle: &VariableListHandle,
    ids: impl IntoIterator<Item = ElementId>,
    row: impl Fn(ElementId) -> E + 'static,
) -> VariableList {
    let ids: Vec<_> = ids.into_iter().collect();
    let previous = &handle.0.borrow().ids;
    if *previous != ids {
        let valid = if ids.len() == previous.len() + 1
            && let Some([id]) = added_ids(previous, &ids)
        {
            !id.is_ephemeral() && !previous.contains(id)
        } else {
            let unique: HashSet<_> = ids.iter().copied().collect();
            unique.len() == ids.len() && ids.iter().all(|id| !id.is_ephemeral())
        };
        assert!(valid, "VariableList requires unique stable item IDs");
    }
    VariableList {
        id: StableId::new(),
        style: Style::default(),
        handle: handle.clone(),
        ids,
        row: Box::new(move |id| row(id).into()),
        rows: Vec::new(),
        row_ids: Vec::new(),
        geometry: Vec::new(),
        pending_rows: Vec::new(),
        width: 0.0,
        height: 0.0,
        reset_rows: false,
        parent_moved: false,
    }
}
impl VariableList {
    pub(super) fn handle_key(&self) -> *const () {
        Rc::as_ptr(&self.handle.0).cast()
    }

    // Called only by reconciliation: transfer live instances, never old props or handle.
    pub(crate) fn take_rows_from(&mut self, previous: &mut Self) {
        self.reset_rows = self.handle_key() != previous.handle_key()
            || ((self.id.is_explicit() || previous.id.is_explicit())
                && self.id.get() != previous.id.get());
        self.rows = std::mem::take(&mut previous.rows);
        self.row_ids = std::mem::take(&mut previous.row_ids);
        self.geometry = std::mem::take(&mut previous.geometry);
        // Closing an overlay can skip layout. Only expose still-current handlers
        // to the native input method when it cancels the previous focus.
        for i in (0..self.rows.len()).rev() {
            let id = self.row_ids[i];
            let invalid = self.reset_rows || self.handle.0.borrow().invalid.contains(&id);
            if !invalid && !self.parent_moved && self.ids.get(self.geometry[i].2) == Some(&id) {
                continue;
            }
            if invalid {
                Self::discard_editors(&mut self.rows[i]);
            } else if let Some(deferred) = Self::mark_needs_layout(&self.rows[i]) {
                // Only an editor with a live mark needs an ID lookup before
                // layout. A large prepend must not rescan the list per row.
                if let Some(index) = self.ids.iter().position(|&key| key == id) {
                    if !deferred {
                        let mut next = self.make_row(id);
                        Self::prepare_move(&mut next, true);
                        next.reconcile(&mut self.rows[i]);
                        self.rows[i] = next;
                        self.geometry[i].2 = index;
                        continue;
                    }
                } else {
                    Self::discard_editors(&mut self.rows[i]);
                }
            }
            self.geometry.swap_remove(i);
            self.pending_rows
                .push((self.row_ids.swap_remove(i), self.rows.swap_remove(i)));
        }
    }

    // A nested row can capture a new outer position even if its own index
    // did not change. Variable rows retain their content until invalidate;
    // fixed rows accept a new controlled value on each rebuild.
    pub(super) fn prepare_move(row: &mut AnyElement, keep_value: bool) {
        if let Some(list) = row.downcast_mut::<Self>() {
            list.parent_moved = true;
        } else if let Some(list) = row.downcast_mut::<VirtualList>() {
            list.parent_moved = true;
        } else if keep_value && let Some(input) = row.downcast_mut::<Input>() {
            input.value_supplied = false;
        } else if keep_value && let Some(area) = row.downcast_mut::<TextArea>() {
            area.value_supplied = false;
        } else {
            for child in row.children_mut() {
                Self::prepare_move(child, keep_value);
            }
        }
    }

    fn discard_editors(row: &mut AnyElement) {
        if let Some(input) = row.downcast_mut::<Input>() {
            input.discard_composition();
        } else if let Some(area) = row.downcast_mut::<TextArea>() {
            area.discard_composition();
        } else {
            row.children_mut()
                .iter_mut()
                .for_each(Self::discard_editors);
        }
    }

    // Fixed lists cannot reconcile their focused editor until layout chooses
    // the new visible range. Keep that whole row private until then.
    fn mark_needs_layout(row: &AnyElement) -> Option<bool> {
        if row
            .id()
            .and_then(|owner| row.text_input_snapshot(owner))
            .is_some_and(|s| s.composition().is_some())
        {
            return Some(false);
        }
        let deferred = row.children().iter().find_map(Self::mark_needs_layout)?;
        Some(deferred || row.downcast_ref::<VirtualList>().is_some())
    }

    fn make_row(&self, id: ElementId) -> AnyElement {
        div()
            .id(id)
            .w(self.width)
            .flex_col()
            .child((self.row)(id))
            .into()
    }

    fn cancel_removed_focus(&mut self, cx: &mut LayoutContext) {
        let Some(owner) = cx.focused else {
            return;
        };
        let Some(index) = self.rows.iter().position(|row| row.contains_id(owner)) else {
            return;
        };
        if !self.reset_rows
            && self.ids.contains(&self.row_ids[index])
            && !self
                .handle
                .0
                .borrow()
                .invalid
                .contains(&self.row_ids[index])
        {
            return;
        }
        let row = &mut self.rows[index];
        // Also cover explicit invalidation without rebuilding the list.
        Self::discard_editors(row);
        if row
            .text_input_snapshot(owner)
            .is_some_and(|s| s.composition().is_some())
        {
            let mut focused = Some(owner);
            let mut event = EventContext::new(
                Bounds::from_xywh(0.0, 0.0, self.width, self.height),
                cx.taffy,
                &mut focused,
            );
            row.handle_text_input_command(&mut event, &TextInputCommand::CancelComposition);
            assert!(
                row.text_input_snapshot(owner)
                    .is_some_and(|s| s.composition().is_none()),
                "VariableList cannot remove an editor that refused composition cancellation"
            );
        }
        cx.focused = None;
    }
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }
    pub fn w(mut self, width: f32) -> Self {
        self.width = width;
        self.style.set_width_dimension(width);
        self
    }
    pub fn h(mut self, height: f32) -> Self {
        self.height = height;
        self.style.set_height_dimension(height);
        self
    }
    pub fn bg(mut self, color: impl Into<Color>) -> Self {
        self.style.background = Background::Solid(color.into());
        self
    }
    pub fn built_items(&self) -> &[ElementId] {
        &self.row_ids
    }
    fn row_bounds(&self, bounds: Bounds, index: usize) -> Bounds {
        let (y, height, _) = self.geometry[index];
        Bounds::from_xywh(bounds.x(), bounds.y() + y, self.width, height)
    }
    fn build_measure(
        &mut self,
        cx: &mut LayoutContext,
        index: usize,
        kept: &mut HashMap<ElementId, (AnyElement, bool)>,
    ) -> (AnyElement, NodeId, f32) {
        let id = self.ids[index];
        let invalid = self.handle.0.borrow_mut().invalid.remove(&id);
        let mut row = match kept.remove(&id).filter(|_| !invalid) {
            Some((row, true)) => row,
            previous => {
                let mut next = self.make_row(id);
                // A moved row can have callbacks that captured its old position.
                // Reconcile fresh handlers with the same editor's live session.
                if let Some((mut previous, _)) = previous {
                    Self::prepare_move(&mut next, true);
                    next.reconcile(&mut previous);
                }
                next
            }
        };
        let node = cx.layout_child_at(id.0, &mut row);
        // Clear last pass's absolute placement before intrinsic measurement.
        let mut style = cx.taffy.style(node).unwrap().clone();
        style.position = taffy::Position::Relative;
        style.size.width = Dimension::Length(self.width);
        style.size.height = Dimension::Auto;
        style.inset = taffy::Rect::auto();
        cx.taffy.set_style(node, style).unwrap();
        cx.compute_subtree(
            node,
            taffy::Size {
                width: AvailableSpace::Definite(self.width),
                height: AvailableSpace::MaxContent,
            },
        )
        .expect("measure list row");
        let height = cx.taffy.layout(node).unwrap().size.height;
        assert!(
            height.is_finite() && height > 0.0,
            "VariableList rows must measure to finite positive heights"
        );
        let mut s = self.handle.0.borrow_mut();
        if s.heights.insert(id, height) != Some(height) {
            s.metrics_dirty = true;
        }
        (row, node, height)
    }
}

impl Element for VariableList {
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
        assert!(
            self.width.is_finite()
                && self.width > 0.0
                && self.height.is_finite()
                && self.height > 0.0,
            "VariableList requires explicit finite positive .w() and .h()"
        );
        let current = self.rows.len();
        for (id, row) in self.pending_rows.drain(..) {
            self.row_ids.push(id);
            self.rows.push(row);
        }
        self.cancel_removed_focus(cx);
        if self.reset_rows {
            self.rows.clear();
            self.row_ids.clear();
            self.geometry.clear();
            self.reset_rows = false;
        }
        let focused_item = cx
            .focused
            .and_then(|owner| self.rows.iter().position(|row| row.contains_id(owner)))
            .map(|i| self.row_ids[i]);
        let (mut anchor_index, mut within, local_delta, pixel_scroll) = {
            let mut s = self.handle.0.borrow_mut();
            // Input can trigger a second layout in the same frame. Only edits
            // to the ID sequence need membership checks and a new order snapshot.
            if s.ids != self.ids {
                // Pure prepends and appends keep every old item alive. An
                // invalidation can name an ID outside the old sequence.
                if !s.invalid.is_empty() || added_ids(&s.ids, &self.ids).is_none() {
                    let live: HashSet<_> = self.ids.iter().copied().collect();
                    if let Some((id, _)) = s.anchor
                        && !live.contains(&id)
                    {
                        let old = s.ids.iter().position(|v| *v == id).unwrap_or(0);
                        let replacement = s.ids[old..]
                            .iter()
                            .chain(s.ids[..old].iter().rev())
                            .find(|id| live.contains(id))
                            .copied();
                        s.anchor = replacement.map(|id| (id, 0.0));
                    }
                    s.heights.retain(|id, _| live.contains(id));
                    s.invalid.retain(|id| live.contains(id));
                }
                s.ids.clone_from(&self.ids);
                s.metrics_dirty = true;
            }
            if s.width != self.width {
                s.metrics_dirty = true;
                s.heights.clear();
                s.width = self.width;
            }
            let index_of = |id| self.ids.iter().position(|item| *item == id);
            let anchor = s
                .anchor
                .and_then(|(id, offset)| index_of(id).map(|i| (i, offset)));
            let (mut index, mut within) = anchor.unwrap_or_default();
            let target = s.pending.take();
            let pixel_scroll = matches!(
                target,
                Some(ScrollTarget::Offset(_) | ScrollTarget::Delta(_))
            );
            let height = |id: &ElementId| s.heights.get(id).copied().unwrap_or(ESTIMATE);
            let mut local_delta = None;
            match target {
                Some(ScrollTarget::Item(id)) => {
                    if let Some(i) = index_of(id) {
                        (index, within) = (i, 0.0);
                    }
                }
                Some(ScrollTarget::Offset(px)) => {
                    let total: f32 = self.ids.iter().map(height).sum();
                    (index, within) = (0, px.min((total - self.height).max(0.0)));
                }
                // Disjoint viewport neighborhoods can skip the intervening
                // rows using the same estimates as a programmatic pixel jump.
                Some(ScrollTarget::Delta(delta)) if anchor.is_some() => {
                    if delta.abs() > self.height + 2.0 * OVERSCAN {
                        within += delta;
                    } else {
                        local_delta = Some(delta);
                    }
                }
                _ => {}
            }
            if pixel_scroll && local_delta.is_none() {
                while within < 0.0 && index > 0 {
                    index -= 1;
                    within += height(&self.ids[index]);
                }
                within = within.max(0.0);
                while index + 1 < self.ids.len() {
                    let h = height(&self.ids[index]);
                    if within < h {
                        break;
                    }
                    within -= h;
                    index += 1;
                }
            }
            (index, within, local_delta, pixel_scroll)
        };
        let relative = local_delta.is_some();
        let mut kept: HashMap<_, _> = std::mem::take(&mut self.row_ids)
            .into_iter()
            .zip(std::mem::take(&mut self.rows))
            .enumerate()
            .map(|(i, (id, row))| (id, (row, i < current)))
            .collect();
        self.geometry.clear();
        let mut built = Vec::new();
        if !self.ids.is_empty() {
            let (row, node, h) = self.build_measure(cx, anchor_index, &mut kept);
            // A resize or invalidation can shrink the old anchor. Clamp the
            // original reading position before applying a local wheel delta.
            within = within.min((h - 0.001).max(0.0)) + local_delta.unwrap_or_default();
            let mut top = -within;
            let mut bottom = top + h;
            built.push((anchor_index, row, node, top, h));
            let mut first = anchor_index;
            while top > 0.0 && first > 0 {
                first -= 1;
                let (row, node, h) = self.build_measure(cx, first, &mut kept);
                top -= h;
                built.push((first, row, node, top, h));
            }
            if top > 0.0 {
                // At the start of the list, clamp before filling the viewport below.
                for row in &mut built {
                    row.3 -= top;
                }
                bottom -= top;
                top = 0.0;
            }
            for i in anchor_index + 1..self.ids.len() {
                if bottom >= self.height + OVERSCAN {
                    break;
                }
                let (row, node, h) = self.build_measure(cx, i, &mut kept);
                built.push((i, row, node, bottom, h));
                bottom += h;
            }
            let end_gap = if pixel_scroll {
                (self.height - bottom).max(0.0)
            } else {
                0.0
            };
            for i in (0..first).rev() {
                if top <= -OVERSCAN - end_gap {
                    break;
                }
                let (row, node, h) = self.build_measure(cx, i, &mut kept);
                top -= h;
                built.push((i, row, node, top, h));
            }
            if end_gap > 0.0 {
                let shift = end_gap.min(-top);
                for row in &mut built {
                    row.3 += shift;
                }
            }
            if (relative || end_gap > 0.0)
                && let Some(row) = built.iter().find(|row| row.3 <= 0.0 && row.3 + row.4 > 0.0)
            {
                anchor_index = row.0;
                within = -row.3;
            }
            if relative {
                built.retain(|row| {
                    row.3 < self.height + OVERSCAN && row.3 + row.4 > -OVERSCAN
                        || focused_item == Some(self.ids[row.0])
                });
            }
        }
        if let Some(id) = focused_item
            && let Some(index) = self.ids.iter().position(|item| *item == id)
            && !built.iter().any(|r| r.0 == index)
        {
            let (row, node, h) = self.build_measure(cx, index, &mut kept);
            // Keep one offscreen editor in the tree for keyboard/IME ownership.
            built.push((index, row, node, -h - OVERSCAN, h));
        }
        built.sort_by_key(|r| r.0);
        let mut nodes = Vec::new();
        for (index, row, node, y, height) in built {
            let mut style = cx.taffy.style(node).unwrap().clone();
            style.position = taffy::Position::Absolute;
            // Keep the fractional origin in row_bounds. If Taffy rounds both
            // edges across zero, a row starting at -0.5 can gain a pixel.
            style.inset.top = LengthPercentageAuto::Length(y.round());
            style.inset.left = LengthPercentageAuto::Length(0.0);
            style.size.height = Dimension::Length(height);
            cx.taffy.set_style(node, style).unwrap();
            self.rows.push(row);
            self.row_ids.push(self.ids[index]);
            self.geometry.push((y, height, index));
            nodes.push(node);
        }
        if self.parent_moved
            && focused_item.is_none()
            && cx.focused.is_some_and(|id| self.contains_id(id))
        {
            cx.focused = None;
        }
        self.parent_moved = false;
        {
            let mut s = self.handle.0.borrow_mut();
            let anchor = self.ids.get(anchor_index).map(|id| (*id, within));
            // Wheel dispatch may run layout twice. Reuse only identical
            // estimates, otherwise preserve the original ordered f32 sums.
            if s.metrics_dirty || s.anchor != anchor {
                s.anchor = anchor;
                let mut heights = self
                    .ids
                    .iter()
                    .map(|id| s.heights.get(id).copied().unwrap_or(ESTIMATE));
                let prefix = heights.by_ref().take(anchor_index).sum::<f32>();
                s.total = heights.fold(prefix, |sum, h| sum + h);
                s.offset = prefix + within;
                s.metrics_dirty = false;
            }
        }
        let mut style = style_to_taffy(&self.style);
        style.flex_shrink = 0.0;
        style.min_size = style.size;
        style.max_size = style.size;
        style.overflow = taffy::Point {
            x: taffy::Overflow::Hidden,
            y: taffy::Overflow::Hidden,
        };
        cx.new_with_children(style, &nodes).expect("list layout")
    }
    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.scene.pending_scroll_layout |= self.handle.0.borrow().pending.is_some();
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
        for index in 0..self.rows.len() {
            let row_bounds = self.row_bounds(bounds, index);
            // Even the retained offscreen editor updates its caret geometry.
            // The scene layer clips both pixels and registered hit regions.
            self.rows[index].paint(&mut cx.with_bounds(row_bounds));
        }
        cx.scene.pop_layer();
    }
    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        for row in &mut self.rows {
            row.refresh_text_geometry(text_measurer);
        }
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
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
            let mut row_cx = cx.with_bounds_and_hit_clip(row_bounds, bounds);
            if self.rows[built_index].handle_scroll_event(&mut row_cx, event) {
                return true;
            }
        }
        if cx.hit_target().is_some() || !cx.contains_pointer(event.position) || event.delta_y == 0.0
        {
            return false;
        }
        let mut state = self.handle.0.borrow_mut();
        if self.ids.is_empty() {
            return false;
        }
        // Estimates can be shorter than the actual scroll distance. Clamp a
        // wheel delta only to measured edges, excluding the parked editor.
        let (current, min, max) = if let Some(ScrollTarget::Offset(px)) = state.pending {
            (px, 0.0, (state.total - bounds.height()).max(0.0))
        } else {
            let current = match state.pending {
                Some(ScrollTarget::Delta(delta)) => delta,
                _ => 0.0,
            };
            let edge = |id| {
                let i = self.row_ids.iter().position(|row| *row == id)?;
                let (y, h, _) = self.geometry[i];
                (y + h > -OVERSCAN).then_some((y, h))
            };
            let min = edge(self.ids[0]).map_or(f32::MIN, |(y, _)| y);
            let max = edge(self.ids[self.ids.len() - 1])
                .map_or(f32::MAX, |(y, h)| (y + h - bounds.height()).max(0.0));
            (current, min, max)
        };
        let next = (current + event.delta_y).clamp(min, max);
        if next == current {
            return false;
        }
        state.pending = Some(if matches!(state.pending, Some(ScrollTarget::Offset(_))) {
            ScrollTarget::Offset(next)
        } else {
            ScrollTarget::Delta(next)
        });
        // Events arrive after layout. Paint needs the new row bounds in this frame.
        cx.request_layout();
        true
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        if let Some(focused) = cx.focused_id()
            && let Some(row) = self
                .rows
                .iter_mut()
                .rev()
                .find(|row| row.contains_id(focused))
        {
            return row.handle_key_event(cx, event);
        }
        self.rows
            .iter_mut()
            .rev()
            .any(|row| row.handle_key_event(cx, event))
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
        self.rows
            .iter_mut()
            .rev()
            .any(|row| row.handle_window_event(event))
    }

    fn children_mut(&mut self) -> &mut [AnyElement] {
        &mut self.rows
    }

    fn children(&self) -> &[AnyElement] {
        &self.rows
    }
}

#[cfg(test)]
mod tests;
