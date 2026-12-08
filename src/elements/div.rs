//! Div element - the primary container element

use crate::core::ElementId;
use crate::core::color::Color;
use crate::core::event::MouseButton;
use crate::core::geometry::{Bounds, Edges, Point, Size};
use crate::core::style::{
    AlignItems, Background, Corners, Dimension as StyleDimension, Display, FlexDirection,
    JustifyContent, Overflow, Position, Shadow, Style,
};
use crate::core::text_editing::{TextInputCommand, TextInputEvent};
use crate::elements::element::{
    AnyElement, Capabilities, DirtyViews, Element, EventContext, LayoutContext, PaintContext,
    PointerEvent, PointerEventKind, StableId, Unrounded, dispatch_action_to_children,
};
use crate::elements::text::{FontWeight, TextStyle, TextStyleRefinement};
use crate::renderer::text::{FastMap, TextMeasureCache};
use smallvec::SmallVec;
use std::any::Any;
use std::rc::Rc;
use taffy::prelude::*;

const LEAF_DISPATCH_MIN_CHILDREN: usize = 16;
const LEAF_DISPATCH_MAX_NON_LEAVES: usize = 8;
pub(super) const DIV_LARGE_MIN_CHILDREN: usize = 64;
pub(super) const DIV_CHUNK_SHIFT: usize = 5;
pub(super) const DIV_CHUNK_SIZE: usize = 1 << DIV_CHUNK_SHIFT;

#[derive(Default)]
struct LeafDispatchCache {
    valid: bool,
    usable: bool,
    cleanup_dirty: bool,
    id_to_index: FastMap<ElementId, u32>,
    cleanup_indices: SmallVec<[u32; 2]>,
    non_leaf_indices: SmallVec<[u32; 4]>,
}

#[derive(Clone, Copy, Default)]
pub(super) struct DivChunkMeta {
    pub(super) layout_valid: bool,
    pub(super) all_memo: bool,
    pub(super) all_paint_pure: bool,
    pub(super) all_hit_layout_pure: bool,
    pub(super) all_state_paint_pure: bool,
    pub(super) all_inert: bool,
    pub(super) node_start: u32,
    pub(super) node_end: u32,
    pub(super) last_node: Option<NodeId>,
    pub(super) unseen_valid: bool,
    pub(super) unseen_epoch: u64,
    pub(super) replay_frame: u64,
    pub(super) replay_epoch: u64,
    pub(super) replay_prims: (u32, u32),
    pub(super) replay_hits: (u32, u32),
    pub(super) replay_a11y: (u32, u32),
    pub(super) div_origin: Point,
    pub(super) div_unrounded: Unrounded,
    pub(super) first_box: [f32; 4],
    pub(super) last_box: [f32; 4],
    pub(super) reach: Bounds,
}

#[derive(Default)]
pub(super) struct DivLargeCache {
    pub(super) view_map_valid: bool,
    pub(super) view_map_usable: bool,
    pub(super) view_map: FastMap<crate::core::entity::EntityId, u32>,
    pub(super) epoch: u64,
    pub(super) identity_parent: ElementId,
    pub(super) text_style: Option<Rc<TextStyle>>,
    pub(super) all_memo: bool,
    pub(super) all_paint_pure: bool,
    pub(super) all_hit_layout_pure: bool,
    pub(super) all_state_paint_pure: bool,
    pub(super) all_inert: bool,
    pub(super) chunks: Vec<DivChunkMeta>,
}

#[derive(Default)]
struct DivHandlers {
    on_click: Option<Box<dyn Fn()>>,
    on_hover: Option<Box<dyn Fn(bool)>>,
    on_context_menu: Option<Box<dyn Fn(Point)>>,
    drag: Option<Box<drag::DragHandlers>>,
    actions: actions::ActionHandlers,
}

impl DivHandlers {
    #[inline]
    fn pointer_inert(&self) -> bool {
        self.on_click.is_none()
            && self.on_hover.is_none()
            && self.on_context_menu.is_none()
            && self.drag.is_none()
    }
}

/// A flexible container element (like HTML div)
pub struct Div {
    id: Option<ElementId>,
    style: Style,
    text_style: Option<Box<TextStyleRefinement>>,
    children: SmallVec<[AnyElement; 4]>,
    handlers: Option<Box<DivHandlers>>,
    hovered: bool,
    layout_node: Option<NodeId>,
    pub(super) layout_epoch: u64,
    child_nodes: SmallVec<[NodeId; 4]>,
    leaf_dispatch: Option<Box<LeafDispatchCache>>,
    pub(super) large_cache: Option<Box<DivLargeCache>>,
}

impl Div {
    pub fn new() -> Self {
        Self {
            id: None,
            style: Style::new(),
            text_style: None,
            children: SmallVec::new(),
            handlers: None,
            hovered: false,
            layout_node: None,
            layout_epoch: 0,
            child_nodes: SmallVec::new(),
            leaf_dispatch: None,
            large_cache: None,
        }
    }

    // Identity
    pub fn id(mut self, id: ElementId) -> Self {
        self.id = Some(id);
        self
    }

    // Size
    pub fn size(mut self, size: impl Into<Size>) -> Self {
        let s = size.into();
        self.style.set_width_dimension(s.width);
        self.style.set_height_dimension(s.height);
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.style.set_width_dimension(width);
        self
    }

    pub fn width(mut self, width: impl Into<StyleDimension>) -> Self {
        self.style.set_width_dimension(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.style.set_height_dimension(height);
        self
    }

    pub fn height(mut self, height: impl Into<StyleDimension>) -> Self {
        self.style.set_height_dimension(height);
        self
    }

    pub fn w_percent(self, percent: f32) -> Self {
        self.width(StyleDimension::percent(percent))
    }

    pub fn h_percent(self, percent: f32) -> Self {
        self.height(StyleDimension::percent(percent))
    }

    pub fn w_auto(self) -> Self {
        self.width(StyleDimension::auto())
    }

    pub fn h_auto(self) -> Self {
        self.height(StyleDimension::auto())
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

    pub fn min_w(mut self, width: f32) -> Self {
        self.style.set_min_width_dimension(width);
        self
    }

    pub fn min_w_percent(mut self, percent: f32) -> Self {
        self.style
            .set_min_width_dimension(StyleDimension::percent(percent));
        self
    }

    pub fn min_h(mut self, height: f32) -> Self {
        self.style.set_min_height_dimension(height);
        self
    }

    pub fn min_h_percent(mut self, percent: f32) -> Self {
        self.style
            .set_min_height_dimension(StyleDimension::percent(percent));
        self
    }

    pub fn max_w(mut self, width: f32) -> Self {
        self.style.set_max_width_dimension(width);
        self
    }

    pub fn max_w_percent(mut self, percent: f32) -> Self {
        self.style
            .set_max_width_dimension(StyleDimension::percent(percent));
        self
    }

    pub fn max_h(mut self, height: f32) -> Self {
        self.style.set_max_height_dimension(height);
        self
    }

    pub fn max_h_percent(mut self, percent: f32) -> Self {
        self.style
            .set_max_height_dimension(StyleDimension::percent(percent));
        self
    }

    // Flex properties
    pub fn flex(mut self) -> Self {
        self.style.display = Display::Flex;
        self
    }

    pub fn flex_row(mut self) -> Self {
        self.style.display = Display::Flex;
        self.style.flex_direction = FlexDirection::Row;
        self
    }

    pub fn flex_col(mut self) -> Self {
        self.style.display = Display::Flex;
        self.style.flex_direction = FlexDirection::Column;
        self
    }

    pub fn flex_grow(mut self, grow: f32) -> Self {
        self.style.flex_grow = grow;
        self
    }

    pub fn flex_shrink(mut self, shrink: f32) -> Self {
        self.style.flex_shrink = shrink;
        self
    }

    pub fn gap(mut self, gap: f32) -> Self {
        self.style.gap = gap;
        self
    }

    // Alignment
    pub fn justify_start(mut self) -> Self {
        self.style.justify_content = JustifyContent::FlexStart;
        self
    }

    pub fn justify_end(mut self) -> Self {
        self.style.justify_content = JustifyContent::FlexEnd;
        self
    }

    pub fn justify_center(mut self) -> Self {
        self.style.justify_content = JustifyContent::Center;
        self
    }

    pub fn justify_between(mut self) -> Self {
        self.style.justify_content = JustifyContent::SpaceBetween;
        self
    }

    pub fn justify_around(mut self) -> Self {
        self.style.justify_content = JustifyContent::SpaceAround;
        self
    }

    pub fn items_start(mut self) -> Self {
        self.style.align_items = AlignItems::FlexStart;
        self
    }

    pub fn items_end(mut self) -> Self {
        self.style.align_items = AlignItems::FlexEnd;
        self
    }

    pub fn items_center(mut self) -> Self {
        self.style.align_items = AlignItems::Center;
        self
    }

    pub fn items_stretch(mut self) -> Self {
        self.style.align_items = AlignItems::Stretch;
        self
    }

    // Spacing
    pub fn p(mut self, padding: f32) -> Self {
        self.style.padding = Edges::all(padding);
        self
    }

    pub fn px(mut self, padding: f32) -> Self {
        self.style.padding.left = padding;
        self.style.padding.right = padding;
        self
    }

    pub fn py(mut self, padding: f32) -> Self {
        self.style.padding.top = padding;
        self.style.padding.bottom = padding;
        self
    }

    pub fn pt(mut self, padding: f32) -> Self {
        self.style.padding.top = padding;
        self
    }

    pub fn pb(mut self, padding: f32) -> Self {
        self.style.padding.bottom = padding;
        self
    }

    pub fn pl(mut self, padding: f32) -> Self {
        self.style.padding.left = padding;
        self
    }

    pub fn pr(mut self, padding: f32) -> Self {
        self.style.padding.right = padding;
        self
    }

    pub fn m(mut self, margin: f32) -> Self {
        self.style.margin = Edges::all(margin);
        self
    }

    pub fn mx(mut self, margin: f32) -> Self {
        self.style.margin.left = margin;
        self.style.margin.right = margin;
        self
    }

    pub fn my(mut self, margin: f32) -> Self {
        self.style.margin.top = margin;
        self.style.margin.bottom = margin;
        self
    }

    // Background
    pub fn bg(mut self, color: impl Into<Color>) -> Self {
        self.style.background = Background::Solid(color.into());
        self
    }

    pub fn bg_gradient(
        mut self,
        start: impl Into<Color>,
        end: impl Into<Color>,
        angle: f32,
    ) -> Self {
        self.style.background = Background::linear_gradient(start, end, angle);
        self
    }

    // Border
    pub fn border(mut self, width: f32, color: impl Into<Color>) -> Self {
        self.style.border.width = Edges::all(width);
        self.style.border.color = color.into();
        self
    }

    pub fn border_color(mut self, color: impl Into<Color>) -> Self {
        self.style.border.color = color.into();
        self
    }

    pub fn border_width(mut self, width: f32) -> Self {
        self.style.border.width = Edges::all(width);
        self
    }

    pub fn rounded(mut self, radius: f32) -> Self {
        self.style.border.radius = Corners::all(radius);
        self
    }

    pub fn rounded_t(mut self, radius: f32) -> Self {
        self.style.border.radius.top_left = radius;
        self.style.border.radius.top_right = radius;
        self
    }

    pub fn rounded_b(mut self, radius: f32) -> Self {
        self.style.border.radius.bottom_left = radius;
        self.style.border.radius.bottom_right = radius;
        self
    }

    pub fn rounded_full(mut self) -> Self {
        self.style.border.radius = Corners::all(9999.0);
        self
    }

    // Shadow
    pub fn shadow(mut self, shadow: Shadow) -> Self {
        self.style.shadow = Some(shadow);
        self
    }

    pub fn shadow_sm(mut self) -> Self {
        self.style.shadow = Some(Shadow::new(0.0, 1.0, 2.0, Color::rgba(0.0, 0.0, 0.0, 0.1)));
        self
    }

    pub fn shadow_md(mut self) -> Self {
        self.style.shadow = Some(Shadow::new(0.0, 4.0, 6.0, Color::rgba(0.0, 0.0, 0.0, 0.1)));
        self
    }

    pub fn shadow_lg(mut self) -> Self {
        self.style.shadow = Some(Shadow::new(
            0.0,
            10.0,
            15.0,
            Color::rgba(0.0, 0.0, 0.0, 0.1),
        ));
        self
    }

    // Opacity
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.style.opacity = opacity;
        self
    }

    // Overflow
    pub fn overflow_hidden(mut self) -> Self {
        self.style.overflow_x = Overflow::Hidden;
        self.style.overflow_y = Overflow::Hidden;
        self
    }

    pub fn overflow_scroll(mut self) -> Self {
        self.style.overflow_x = Overflow::Scroll;
        self.style.overflow_y = Overflow::Scroll;
        self
    }

    // Position
    pub fn absolute(mut self) -> Self {
        self.style.position = Position::Absolute;
        self
    }

    pub fn relative(mut self) -> Self {
        self.style.position = Position::Relative;
        self
    }

    // Children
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

    // Text style inherited by descendant text that does not set its own
    pub fn text_color(mut self, color: impl Into<Color>) -> Self {
        self.text_style.get_or_insert_with(Box::default).color = Some(color.into());
        self
    }

    /// Font size of descendant text: the em, in logical pixels.
    pub fn text_size(mut self, size: f32) -> Self {
        self.text_style.get_or_insert_with(Box::default).font_size = Some(size);
        self
    }

    pub fn font_weight(mut self, weight: FontWeight) -> Self {
        self.text_style.get_or_insert_with(Box::default).font_weight = Some(weight);
        self
    }

    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        self.text_style.get_or_insert_with(Box::default).font_family =
            Some(std::sync::Arc::from(family.into()));
        self
    }

    pub fn line_height(mut self, height: f32) -> Self {
        self.text_style.get_or_insert_with(Box::default).line_height = Some(height);
        self
    }

    // Events
    pub fn on_click(mut self, handler: impl Fn() + 'static) -> Self {
        self.handlers.get_or_insert_with(Box::default).on_click = Some(Box::new(handler));
        self
    }

    /// Called with the position of a right press inside, which neither clicks
    /// nor drags: show a menu there with `cx.show_context_menu`.
    pub fn on_context_menu(mut self, handler: impl Fn(Point) + 'static) -> Self {
        self.handlers
            .get_or_insert_with(Box::default)
            .on_context_menu = Some(Box::new(handler));
        self
    }

    pub fn on_hover(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.handlers.get_or_insert_with(Box::default).on_hover = Some(Box::new(handler));
        self
    }

    /// Conditionally apply a builder transform when `condition` is true.
    pub fn when(self, condition: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if condition { f(self) } else { self }
    }

    /// Conditionally apply a builder transform when `option` is `Some`.
    pub fn when_some<T>(self, option: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match option {
            Some(value) => f(self, value),
            None => self,
        }
    }

    /// Append a child when `child` is `Some`.
    pub fn child_opt(self, child: Option<impl Into<AnyElement>>) -> Self {
        match child {
            Some(child) => self.child(child),
            None => self,
        }
    }

    /// Cached `(all_layout_memo, all_paint_pure, all_hit_layout_pure, all_state_paint_pure, all_pointer_inert)`
    /// summary over large child sets.
    #[inline]
    pub(crate) fn cached_child_layout_flags(
        &self,
        epoch: u64,
    ) -> Option<(bool, bool, bool, bool, bool)> {
        let cache = self.large_cache.as_ref()?;
        (epoch != 0 && cache.epoch == epoch).then_some((
            cache.all_memo,
            cache.all_paint_pure,
            cache.all_hit_layout_pure,
            cache.all_state_paint_pure,
            cache.all_inert,
        ))
    }

}

impl Default for Div {
    fn default() -> Self {
        Self::new()
    }
}

/// Create a new Div element
pub fn div() -> Div {
    Div::new()
}

mod actions;
mod drag;
mod paint;
mod element;
mod reconcile;
#[cfg(test)]
mod tests;
