//! Interactive scrollbar geometry and pointer drag/track-click handling for [`ScrollView`].

use super::{ScrollView, state};
use crate::core::color::Color;
use crate::core::geometry::{Bounds, Edges};
use crate::core::style::Corners;
use crate::elements::element::{EventContext, PaintContext, PointerEvent, PointerEventKind};
use crate::renderer::Primitive;

impl ScrollView {
    pub(super) fn paint_scrollbars(&self, cx: &mut PaintContext, bounds: Bounds) {
        let vertical_color = if self.state.scrollbar_dragging {
            Color::hex(0x000000).with_alpha(0.5)
        } else if self.state.scrollbar_hovered {
            Color::hex(0x000000).with_alpha(0.3)
        } else {
            Color::hex(0x000000).with_alpha(0.2)
        };

        for (geometry, thumb_color, vertical) in [
            (
                self.vertical_scrollbar_geometry(bounds),
                vertical_color,
                true,
            ),
            (
                self.horizontal_scrollbar_geometry(bounds),
                Color::hex(0x000000).with_alpha(0.2),
                false,
            ),
        ] {
            let Some((track, thumb)) = geometry else {
                continue;
            };
            // Claim only interactive tracks above the content, including in a dialog.
            let has_travel = if vertical {
                track.height() > thumb.height()
            } else {
                track.width() > thumb.width()
            };
            if self.can_scroll() && has_travel {
                cx.register_hit_region(self.id.get(), track);
            }
            cx.paint(Primitive::Quad {
                bounds: track,
                background: Color::hex(0x000000).with_alpha(0.05).to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::all(self.scrollbar_width / 2.0),
            });
            cx.paint(Primitive::Quad {
                bounds: thumb,
                background: thumb_color.to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::all((self.scrollbar_width - 2.0).max(1.0) / 2.0),
            });
        }
    }

    pub(super) fn vertical_scrollbar_geometry(&self, bounds: Bounds) -> Option<(Bounds, Bounds)> {
        let (show_x, show_y) = self.should_show_scrollbar();
        if !show_y {
            return None;
        }
        let (_, thumb_size) = self.state.scrollbar_y();
        let track_height =
            (bounds.height() - if show_x { self.scrollbar_width } else { 0.0 }).max(0.0);
        if track_height <= 0.0 {
            return None;
        }
        let track_x = bounds.max_x() - self.scrollbar_width;
        let track_y = bounds.y();
        let track = Bounds::from_xywh(track_x, track_y, self.scrollbar_width, track_height);
        let thumb_height = (thumb_size * track_height).max(20.0_f32.min(track_height));
        let travel = (track_height - thumb_height).max(0.0);
        let thumb_y = if travel > 0.0 {
            let ratio = (self.state.offset_y / self.state.max_scroll_y()).clamp(0.0, 1.0);
            track_y + ratio * travel
        } else {
            track_y
        };
        let thumb = Bounds::from_xywh(
            track_x + 1.0,
            thumb_y,
            (self.scrollbar_width - 2.0).max(1.0),
            thumb_height,
        );
        Some((track, thumb))
    }

    pub(super) fn horizontal_scrollbar_geometry(&self, bounds: Bounds) -> Option<(Bounds, Bounds)> {
        let (show_x, show_y) = self.should_show_scrollbar();
        if !show_x {
            return None;
        }
        let (_, thumb_size) = self.state.scrollbar_x();
        let track_width =
            (bounds.width() - if show_y { self.scrollbar_width } else { 0.0 }).max(0.0);
        if track_width <= 0.0 {
            return None;
        }
        let track_x = bounds.x();
        let track_y = bounds.max_y() - self.scrollbar_width;
        let track = Bounds::from_xywh(track_x, track_y, track_width, self.scrollbar_width);
        let thumb_width = (thumb_size * track_width).max(20.0_f32.min(track_width));
        let travel = (track_width - thumb_width).max(0.0);
        let thumb_x = if travel > 0.0 {
            let ratio = (self.state.offset_x / self.state.max_scroll_x()).clamp(0.0, 1.0);
            track_x + ratio * travel
        } else {
            track_x
        };
        let thumb = Bounds::from_xywh(
            thumb_x,
            track_y + 1.0,
            thumb_width,
            (self.scrollbar_width - 2.0).max(1.0),
        );
        Some((track, thumb))
    }

    pub(super) fn handle_scrollbar_pointer(
        &mut self,
        cx: &mut EventContext,
        event: &PointerEvent,
        bounds: Bounds,
    ) -> bool {
        if !self.can_scroll() {
            return false;
        }
        let primary = matches!(
            event.button,
            None | Some(crate::core::event::MouseButton::Left)
        );
        // Always-visible bars and very short tracks can have no thumb travel.
        // Paint them, but don't start a drag or divide by zero.
        let v_bar = self
            .vertical_scrollbar_geometry(bounds)
            .filter(|(track, thumb)| track.height() > thumb.height());
        let h_bar = self
            .horizontal_scrollbar_geometry(bounds)
            .filter(|(track, thumb)| track.width() > thumb.width());

        match event.kind {
            PointerEventKind::Move => {
                if self.state.scrollbar_dragging && primary {
                    cx.set_cursor(crate::core::event::Cursor::Grabbing);
                    let before = (self.state.offset_x, self.state.offset_y);
                    match self.state.drag_axis {
                        Some(state::ScrollbarDragAxis::Vertical) => {
                            if let Some((track, thumb)) = v_bar {
                                let travel = track.height() - thumb.height();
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
                                let travel = track.width() - thumb.width();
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
                        let travel = track.height() - thumb.height();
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
                        let travel = track.width() - thumb.width();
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
}
