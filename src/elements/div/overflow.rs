//! Child layout and event clipping for a [`Div`].

use super::Div;
use crate::core::style::Overflow;
use crate::elements::element::{EventContext, style_to_taffy};
use taffy::prelude::NodeId;

impl Div {
    /// Clip children to this div's rectangular bounds for painting and hit testing.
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

    pub(super) fn hides_overflow(&self) -> bool {
        self.style.overflow_x == Overflow::Hidden && self.style.overflow_y == Overflow::Hidden
    }

    // Keep layout coordinates intact, including for captured releases outside the clip.
    pub(super) fn child_event_context<'a>(
        cx: &'a mut EventContext,
        node: NodeId,
        clip: bool,
    ) -> EventContext<'a> {
        let bounds = cx.layout_bounds();
        let child = cx.child_bounds(node).unwrap_or(bounds);
        if clip {
            cx.with_bounds_and_hit_clip(child, bounds)
        } else {
            cx.with_bounds(child)
        }
    }

    pub(super) fn layout_style(&self) -> taffy::Style {
        let mut taffy_style = style_to_taffy(&self.style);
        if self.hides_overflow() {
            // Let the flex item shrink and keep its overflow out of ancestor scroll ranges.
            taffy_style.overflow = taffy::geometry::Point {
                x: taffy::Overflow::Hidden,
                y: taffy::Overflow::Hidden,
            };
        }
        taffy_style
    }
}
