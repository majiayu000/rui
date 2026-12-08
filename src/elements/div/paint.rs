//! What a [`Div`] paints, and whether any of it can be seen.

use super::{DIV_CHUNK_SHIFT, DIV_CHUNK_SIZE, DIV_LARGE_MIN_CHILDREN, Div, DivChunkMeta};
use crate::core::ElementId;
use crate::core::geometry::Bounds;
use crate::core::style::{Background, Display, Position};
use crate::elements::element::{PaintContext, add_reach, child_bounds_in, no_reach};
use crate::renderer::{Primitive, quad_reach};
use taffy::{Layout, TaffyTree};

#[inline]
fn layout_box(layout: &Layout) -> [f32; 4] {
    [
        layout.location.x,
        layout.location.y,
        layout.size.width,
        layout.size.height,
    ]
}

#[inline]
fn translate_reach(reach: Bounds, dx: f32, dy: f32) -> Bounds {
    if reach.is_empty() || (dx == 0.0 && dy == 0.0) {
        reach
    } else {
        Bounds::from_xywh(
            reach.origin.x + dx,
            reach.origin.y + dy,
            reach.size.width,
            reach.size.height,
        )
    }
}

impl Div {
    pub(super) fn paint_div(&mut self, cx: &mut PaintContext) {
        if self.style.display == Display::None {
            return;
        }
        let bounds = cx.bounds();
        let opacity = self.style.opacity.clamp(0.0, 1.0);
        let apply_opacity = |color: crate::core::color::Rgba| {
            crate::core::color::Rgba::new(color.r, color.g, color.b, color.a * opacity)
        };
        let has_border = self.style.border.width.top > 0.0
            || self.style.border.width.right > 0.0
            || self.style.border.width.bottom > 0.0
            || self.style.border.width.left > 0.0;

        if !cx.hit_collection && opacity > 0.0 {
            // Paint shadow first (behind the element)
            if let Some(ref shadow) = self.style.shadow {
                let shadow_bounds = Bounds::from_xywh(
                    bounds.x() + shadow.offset_x - shadow.spread_radius,
                    bounds.y() + shadow.offset_y - shadow.spread_radius,
                    bounds.width() + shadow.spread_radius * 2.0,
                    bounds.height() + shadow.spread_radius * 2.0,
                );
                cx.paint(Primitive::Shadow {
                    bounds: shadow_bounds,
                    corner_radii: self.style.border.radius,
                    blur_radius: shadow.blur_radius,
                    color: apply_opacity(shadow.color.to_rgba()),
                });
            }

            // Paint background (or border-only quad when border is non-zero)
            match &self.style.background {
                Background::None => {
                    if has_border {
                        cx.paint(Primitive::Quad {
                            bounds,
                            background: crate::core::color::Rgba::TRANSPARENT,
                            border_color: apply_opacity(self.style.border.color.to_rgba()),
                            border_widths: self.style.border.width,
                            corner_radii: self.style.border.radius,
                        });
                    }
                }
                Background::Solid(color) => {
                    cx.paint(Primitive::Quad {
                        bounds,
                        background: apply_opacity(color.to_rgba()),
                        border_color: apply_opacity(self.style.border.color.to_rgba()),
                        border_widths: self.style.border.width,
                        corner_radii: self.style.border.radius,
                    });
                }
                Background::LinearGradient { start, end, angle } => {
                    cx.paint(Primitive::LinearGradient {
                        bounds,
                        start: apply_opacity(start.to_rgba()),
                        end: apply_opacity(end.to_rgba()),
                        angle: *angle,
                        border_color: apply_opacity(self.style.border.color.to_rgba()),
                        border_widths: self.style.border.width,
                        corner_radii: self.style.border.radius,
                    });
                }
                Background::RadialGradient { inner, outer } => {
                    cx.paint(Primitive::RadialGradient {
                        bounds,
                        inner: apply_opacity(inner.to_rgba()),
                        outer: apply_opacity(outer.to_rgba()),
                        border_color: apply_opacity(self.style.border.color.to_rgba()),
                        border_widths: self.style.border.width,
                        corner_radii: self.style.border.radius,
                    });
                }
            }
        }

        // Paint children
        let len = self.children.len();
        if len >= DIV_LARGE_MIN_CHILDREN
            && len == self.child_nodes.len()
            && self.layout_epoch != 0
            && self.style.display == Display::Flex
            && cx.inspection.is_none()
            && cx.scene.selection.is_none()
            && let Some(div_unrounded) = cx.unrounded
            && let Some(visible) = cx.visible_window()
        {
            let num_chunks = len.div_ceil(DIV_CHUNK_SIZE);
            let cache = self.large_cache.get_or_insert_with(Box::default);
            if cache.chunks.len() != num_chunks {
                cache.chunks.clear();
                cache.chunks.resize(num_chunks, DivChunkMeta::default());
            }
            let epoch = self.layout_epoch;
            let prev_frame = cx.scene.previous_records_frame();
            let curr_frame = cx.scene.records_frame();
            let can_chunk_replay = cx.memo
                && !cx.hit_collection
                && cache.epoch == epoch
                && cx.scene.current_clip().is_none()
                && cx.scene.layers().len() == 1
                && cx.scene.overlays().is_empty()
                && cx.focused() == cx.scene.previous_focused();
            for (c_idx, chunk) in cache.chunks.iter_mut().enumerate() {
                let c_start = c_idx << DIV_CHUNK_SHIFT;
                let c_end = (c_start + DIV_CHUNK_SIZE).min(len);
                let first_node = self.child_nodes[c_start];
                let last_node = self.child_nodes[c_end - 1];

                if chunk.unseen_valid && chunk.unseen_epoch == epoch {
                    let dx = bounds.origin.x - chunk.div_origin.x;
                    let dy = bounds.origin.y - chunk.div_origin.y;
                    let first_box = layout_box(cx.taffy.unrounded_layout(first_node));
                    let last_box = layout_box(cx.taffy.unrounded_layout(last_node));
                    if div_unrounded.size == chunk.div_unrounded.size
                        && div_unrounded.origin.x - chunk.div_unrounded.origin.x == dx
                        && div_unrounded.origin.y - chunk.div_unrounded.origin.y == dy
                        && first_box == chunk.first_box
                        && last_box == chunk.last_box
                    {
                        let moved_reach = translate_reach(chunk.reach, dx, dy);
                        if !moved_reach.intersects(&visible) {
                            continue;
                        }
                    } else {
                        chunk.unseen_valid = false;
                    }
                }

                if can_chunk_replay
                    && chunk.all_state_paint_pure
                    && chunk.replay_epoch == epoch
                    && chunk.replay_frame == prev_frame
                    && prev_frame != 0
                {
                    let dx = bounds.origin.x - chunk.div_origin.x;
                    let dy = bounds.origin.y - chunk.div_origin.y;
                    let first_box = layout_box(cx.taffy.unrounded_layout(first_node));
                    let last_box = layout_box(cx.taffy.unrounded_layout(last_node));
                    if div_unrounded.size == chunk.div_unrounded.size
                        && div_unrounded.origin.x - chunk.div_unrounded.origin.x == dx
                        && div_unrounded.origin.y - chunk.div_unrounded.origin.y == dy
                        && first_box == chunk.first_box
                        && last_box == chunk.last_box
                        && let Some(prims) = cx.scene.replay(
                            chunk.replay_prims.0 as usize..chunk.replay_prims.1 as usize,
                            dx,
                            dy,
                        )
                        && let Some(hits) = cx.scene.replay_root_hit_regions(
                            chunk.replay_hits.0 as usize..chunk.replay_hits.1 as usize,
                            dx,
                            dy,
                        )
                    {
                        let a11y = cx.scene.replay_accessibility_regions(
                            chunk.replay_a11y.0 as usize..chunk.replay_a11y.1 as usize,
                            dx,
                            dy,
                        );
                        chunk.replay_frame = curr_frame;
                        chunk.replay_prims = (prims.start as u32, prims.end as u32);
                        chunk.replay_hits = (hits.start as u32, hits.end as u32);
                        chunk.replay_a11y = (a11y.start as u32, a11y.end as u32);
                        chunk.div_origin = bounds.origin;
                        chunk.div_unrounded = div_unrounded;
                        continue;
                    }
                    chunk.replay_frame = 0;
                }

                let prims_before = cx.scene.len();
                let hits_before = cx.scene.hit_region_count();
                let a11y_before = cx.scene.accessibility_region_count();
                let layers_before = cx.scene.layers().len();
                let overlays_before = cx.scene.overlays().len();

                for i in c_start..c_end {
                    cx.paint_child(self.child_nodes[i], &mut self.children[i]);
                }

                if cx.memo
                    && cx.scene.len() == prims_before
                    && cx.scene.hit_region_count() == hits_before
                    && cx.scene.accessibility_region_count() == a11y_before
                    && cx.scene.layers().len() == layers_before
                {
                    let frame = cx.scene.records_frame();
                    let mut union_reach = no_reach();
                    let mut all_unseen = true;
                    for i in c_start..c_end {
                        let child = &self.children[i];
                        if child.style().position != Position::Relative {
                            all_unseen = false;
                            break;
                        }
                        if let Some((rec_frame, rec_idx)) = child.paint_record_slot()
                            && rec_frame == frame
                            && let Some(rec) = cx.scene.paint_record(rec_frame, rec_idx)
                            && !rec.painted
                        {
                            union_reach = add_reach(union_reach, rec.reach);
                        } else {
                            all_unseen = false;
                            break;
                        }
                    }
                    if all_unseen && !union_reach.intersects(&visible) {
                        chunk.unseen_valid = true;
                        chunk.unseen_epoch = epoch;
                        chunk.replay_frame = 0;
                        chunk.div_origin = bounds.origin;
                        chunk.div_unrounded = div_unrounded;
                        chunk.first_box = layout_box(cx.taffy.unrounded_layout(first_node));
                        chunk.last_box = layout_box(cx.taffy.unrounded_layout(last_node));
                        chunk.reach = union_reach;
                    } else {
                        chunk.unseen_valid = false;
                    }
                } else if cx.memo {
                    chunk.unseen_valid = false;
                    if can_chunk_replay
                        && chunk.all_state_paint_pure
                        && chunk.layout_valid
                        && cx.scene.layers().len() == layers_before
                        && cx.scene.overlays().len() == overlays_before
                        && cx.scene.hit_region_count() > hits_before
                    {
                        chunk.replay_frame = curr_frame;
                        chunk.replay_epoch = epoch;
                        chunk.replay_prims = (prims_before as u32, cx.scene.len() as u32);
                        chunk.replay_hits =
                            (hits_before as u32, cx.scene.hit_region_count() as u32);
                        chunk.replay_a11y = (
                            a11y_before as u32,
                            cx.scene.accessibility_region_count() as u32,
                        );
                        chunk.div_origin = bounds.origin;
                        chunk.div_unrounded = div_unrounded;
                        chunk.first_box = layout_box(cx.taffy.unrounded_layout(first_node));
                        chunk.last_box = layout_box(cx.taffy.unrounded_layout(last_node));
                    } else {
                        chunk.replay_frame = 0;
                    }
                }
            }
            return;
        }

        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
        {
            cx.paint_child(node, child);
        }
    }

    pub(super) fn unseen_div_reach(
        &self,
        taffy: &TaffyTree<ElementId>,
        bounds: Bounds,
        visible: &Bounds,
    ) -> Option<Bounds> {
        // How far a shadow reaches is left to its paint.
        if self.style.shadow.is_some() {
            return None;
        }
        let has_border = self.style.border.width.top > 0.0
            || self.style.border.width.right > 0.0
            || self.style.border.width.bottom > 0.0
            || self.style.border.width.left > 0.0;
        let mut reach = no_reach();
        if !matches!(self.style.background, Background::None) || has_border {
            reach = quad_reach(bounds);
            if reach.intersects(visible) {
                return None;
            }
        }
        for (child, node) in self.children.iter().zip(self.child_nodes.iter().copied()) {
            let child_bounds = child_bounds_in(taffy, bounds, node).unwrap_or(bounds);
            reach = add_reach(reach, child.unseen_reach(taffy, child_bounds, visible)?);
        }
        Some(reach)
    }
}
