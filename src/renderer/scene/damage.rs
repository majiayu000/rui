//! Where a frame can differ from the one before it.

use super::{Scene, damage_reach, union};
use crate::core::geometry::Bounds;
use crate::renderer::primitives::{Primitive, Reach};

/// A range replayed in order without changing its clip commands.
#[derive(Debug, Clone, Copy)]
pub(super) struct InPlaceSource {
    pub(super) start: usize,
    pub(super) previous_start: usize,
    pub(super) previous_end: usize,
}

impl Scene {
    /// Whether the new scene paints the same commands in the same order.
    ///
    /// A replay can consume the previous command. Count only replays at the
    /// same indices as identical so a moved clip or translucent layer still
    /// goes through the renderer.
    #[cfg(all(target_os = "macos", feature = "metal"))]
    pub(crate) fn has_same_paint(&self) -> bool {
        self.moved == Reach::Nothing
            && self.primitives.len() == self.previous_primitives.len()
            && self.same_replay_order_and_gaps(same_paint_command)
    }

    /// Compare the common prefix, accounting for consumed slots left as pops.
    /// An added or removed tail is damaged separately and cannot change the
    /// clip scope of commands before it.
    fn same_replay_order_and_gaps(&self, same: impl Fn(&Primitive, &Primitive) -> bool) -> bool {
        let end = self.primitives.len().min(self.previous_primitives.len());
        let same_range = |start, end| {
            self.primitives[start..end]
                .iter()
                .zip(&self.previous_primitives[start..end])
                .all(|(current, previous)| same(current, previous))
        };
        let (mut cursor, mut replayed) = (0, 0);
        for source in &self.in_place_sources {
            if source.start != source.previous_start
                || source.previous_end > end
                || !same_range(cursor, source.start)
            {
                return false;
            }
            replayed += source.previous_end - source.previous_start;
            cursor = source.previous_end;
        }
        replayed == self.replayed && same_range(cursor, end)
    }

    /// [`Self::damage`] counting only the previous frame's primitives before
    /// `end`, to leave out content drawn over the frame after its paint.
    pub(crate) fn damage_before_previous(&self, visible: Bounds, end: usize) -> Reach {
        let seen = |reach: Reach| match reach {
            Reach::Within(bounds) => bounds
                .intersection(&visible)
                .map_or(Reach::Nothing, Reach::Within),
            other => other,
        };
        let end = end.min(self.previous_primitives.len());
        let mut damage = seen(self.moved);
        let mut unchanged = self.unchanged.iter().peekable();
        // Previous primitives painted again, the same, at the same index.
        let mut repainted = Vec::new();
        let mut before = 0;
        let mut index = 0;
        let clips_changed = (self.has_clips || self.previous_has_clips)
            && !self.same_replay_order_and_gaps(same_clip_scope);
        if clips_changed {
            self.visit_changed_clips(end, |p| damage = union(damage, seen(damage_reach(p))));
        }
        while index < self.primitives.len() {
            if let Some(range) = unchanged.peek()
                && range.start == index
            {
                index = range.end;
                unchanged.next();
                continue;
            }
            while self
                .in_place_sources
                .get(before)
                .is_some_and(|source| source.start < index)
            {
                before += 1;
            }
            let same = index < end
                && (self.repainted_same(index, before)
                    || (end == self.previous_primitives.len()
                        && matches!(self.primitives[index], Primitive::PushClip { .. })
                        && !clips_changed
                        && self.moved == Reach::Nothing));
            if same {
                repainted.push(index);
            } else {
                damage = union(damage, seen(damage_reach(&self.primitives[index])));
                if damage == Reach::Unbounded {
                    return damage;
                }
            }
            index += 1;
        }
        // Replayed primitives were moved out, leaving clip pops that draw nothing.
        let mut repainted = repainted.into_iter().peekable();
        for (index, primitive) in self.previous_primitives[..end].iter().enumerate() {
            if repainted.next_if_eq(&index).is_some() || matches!(primitive, Primitive::PopClip) {
                continue;
            }
            damage = union(damage, seen(damage_reach(primitive)));
            if damage == Reach::Unbounded {
                return damage;
            }
        }
        damage
    }

    /// A changed clip may expose a draw past its bounds. Include draws
    /// clipped in either frame, even at a separately rounded device edge.
    fn visit_changed_clips(&self, end: usize, mut visit: impl FnMut(&Primitive)) {
        let previous = &self.previous_primitives[..end];
        let all = self.primitives.iter().chain(previous);
        // A moved or reordered range may have taken a push or pop with it.
        // Its old scope cannot be recovered from the remaining commands.
        let tracked: usize = self
            .in_place_sources
            .iter()
            .map(|s| s.previous_end - s.previous_start)
            .sum();
        if tracked != self.replayed {
            all.for_each(visit);
            return;
        }

        // Restore consumed slots from the in-order replays as we walk the
        // previous stack. Slots left behind by a replay are all clip pops.
        let mut sources = self.in_place_sources.iter().peekable();
        let old = previous.iter().enumerate().map(|(index, primitive)| {
            while sources.peek().is_some_and(|s| s.previous_end <= index) {
                sources.next();
            }
            if let Some(source) = sources.peek()
                && source.previous_start <= index
            {
                &self.primitives[source.start + (index - source.previous_start)]
            } else {
                primitive
            }
        });
        let mut depth = 0usize;
        for (index, primitive) in old.enumerate().chain(self.primitives.iter().enumerate()) {
            if index == 0 {
                depth = 0;
            }
            match primitive {
                Primitive::PushClip { .. } => depth += 1,
                Primitive::PopClip => depth = depth.saturating_sub(1),
                _ if depth == 0 => continue,
                _ => {}
            }
            visit(primitive);
        }
    }

    /// Whether primitive `index`, painted rather than replayed, is the one the
    /// previous frame drew at `index` and drawn in the same order against
    /// everything replayed in place, so where only it draws nothing changes.
    /// `before` ordered replays landed before `index`.
    ///
    /// An ancestor whose subtree changed paints its background again (#343);
    /// without this that background's whole box is damage.
    fn repainted_same(&self, index: usize, before: usize) -> bool {
        let sources = &self.in_place_sources;
        // The replays before it in this frame were before it in the last, and
        // the ones after it after it.
        let in_order = before
            .checked_sub(1)
            .is_none_or(|last| sources[last].previous_end <= index)
            && sources
                .get(before)
                .is_none_or(|next| next.previous_start > index);
        in_order && draws_the_same(&self.primitives[index], &self.previous_primitives[index])
    }
}

/// Compare clip commands at corresponding positions in the two frames.
fn same_clip_scope(a: &Primitive, b: &Primitive) -> bool {
    match (a, b) {
        (
            Primitive::PushClip {
                bounds,
                corner_radii,
            },
            Primitive::PushClip {
                bounds: previous_bounds,
                corner_radii: previous_radii,
            },
        ) => bounds == previous_bounds && corner_radii == previous_radii,
        (Primitive::PopClip, Primitive::PopClip) => true,
        (Primitive::PushClip { .. } | Primitive::PopClip, _)
        | (_, Primitive::PushClip { .. } | Primitive::PopClip) => false,
        _ => true,
    }
}

/// Whether `a` and `b` draw exactly the same. Only boxes and shadows are
/// compared: a clip changes what other primitives draw, and text, images and
/// paths cost more to compare than they save. Anything else counts as
/// different.
fn draws_the_same(a: &Primitive, b: &Primitive) -> bool {
    match (a, b) {
        (
            Primitive::Quad {
                bounds,
                background,
                border_color,
                border_widths,
                corner_radii,
            },
            Primitive::Quad {
                bounds: b_bounds,
                background: b_background,
                border_color: b_border_color,
                border_widths: b_border_widths,
                corner_radii: b_corner_radii,
            },
        ) => {
            bounds == b_bounds
                && background == b_background
                && border_color == b_border_color
                && border_widths == b_border_widths
                && corner_radii == b_corner_radii
        }
        (
            Primitive::Shadow {
                bounds,
                corner_radii,
                blur_radius,
                color,
            },
            Primitive::Shadow {
                bounds: b_bounds,
                corner_radii: b_corner_radii,
                blur_radius: b_blur_radius,
                color: b_color,
            },
        ) => {
            bounds == b_bounds
                && corner_radii == b_corner_radii
                && blur_radius == b_blur_radius
                && color == b_color
        }
        _ => false,
    }
}

// The caller has already checked the renderer resources for the previous
// frame. Repainted commands with external resources keep the normal path.
#[cfg(all(target_os = "macos", feature = "metal"))]
fn same_paint_command(current: &Primitive, previous: &Primitive) -> bool {
    match (current, previous) {
        (Primitive::PushClip { .. } | Primitive::PopClip, _) => same_clip_scope(current, previous),
        (
            Primitive::Text {
                bounds,
                content,
                color,
                font_size,
                font_weight,
                font_family,
                font_features,
                line_height,
                align,
                direction,
            },
            Primitive::Text {
                bounds: b_bounds,
                content: b_content,
                color: b_color,
                font_size: b_font_size,
                font_weight: b_font_weight,
                font_family: b_font_family,
                font_features: b_font_features,
                line_height: b_line_height,
                align: b_align,
                direction: b_direction,
            },
        ) => {
            bounds == b_bounds
                && content == b_content
                && color == b_color
                && font_size == b_font_size
                && font_weight == b_font_weight
                && font_family == b_font_family
                && font_features == b_font_features
                && line_height == b_line_height
                && align == b_align
                && direction == b_direction
        }
        _ => draws_the_same(current, previous),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::color::Rgba;
    use crate::core::geometry::Edges;
    use crate::core::style::Corners;

    fn quad(x: f32, width: f32) -> Primitive {
        Primitive::Quad {
            bounds: Bounds::from_xywh(x, 0.0, width, 10.0),
            background: Rgba::new(1.0, 1.0, 1.0, 1.0),
            border_color: Rgba::new(0.0, 0.0, 0.0, 0.0),
            border_widths: Edges::ZERO,
            corner_radii: Corners::ZERO,
        }
    }

    fn window() -> Bounds {
        Bounds::from_xywh(0.0, 0.0, 1_000.0, 100.0)
    }

    #[cfg(all(target_os = "macos", feature = "metal"))]
    #[test]
    fn identical_clipped_text_and_an_in_place_replay_have_the_same_paint() {
        let mut scene = Scene::new();
        let clipped_text = |scene: &mut Scene, width, content: &str| {
            scene.insert(Primitive::PushClip {
                bounds: Bounds::from_xywh(0.0, 0.0, width, 50.0),
                corner_radii: Corners::ZERO,
            });
            scene.insert(Primitive::Text {
                bounds: Bounds::from_xywh(4.0, 4.0, 120.0, 20.0),
                content: content.into(),
                color: Rgba::WHITE,
                font_size: 14.0,
                font_weight: 400,
                font_family: None,
                font_features: Default::default(),
                line_height: 1.2,
                align: crate::elements::text::TextAlign::Left,
                direction: crate::renderer::text::BaseDirection::Auto,
            });
            scene.insert(Primitive::PopClip);
        };

        scene.insert(quad(0.0, 160.0));
        clipped_text(&mut scene, 100.0, "same label");
        scene.clear();
        assert_eq!(scene.replay(0..1, 0.0, 0.0), Some(0..1));
        clipped_text(&mut scene, 100.0, "same label");
        assert!(scene.has_same_paint());

        scene.clear();
        scene.insert(quad(0.0, 160.0));
        clipped_text(&mut scene, 100.0, "changed label");
        assert!(!scene.has_same_paint());

        scene.clear();
        scene.insert(quad(0.0, 160.0));
        clipped_text(&mut scene, 90.0, "changed label");
        assert!(!scene.has_same_paint());
    }

    #[cfg(all(target_os = "macos", feature = "metal"))]
    #[test]
    fn a_replay_at_a_different_index_is_not_the_same_paint() {
        let mut scene = Scene::new();
        scene.insert(quad(0.0, 100.0));
        scene.insert(quad(10.0, 30.0));
        scene.clear();
        assert_eq!(scene.replay(1..2, 0.0, 0.0), Some(0..1));
        scene.insert(quad(0.0, 100.0));
        assert!(!scene.has_same_paint());
    }

    #[test]
    fn stable_nested_clips_only_damage_the_repainted_quad() {
        let mut scene = Scene::new();
        let outer = Bounds::from_xywh(0.0, 0.0, 200.0, 50.0);
        let inner = Bounds::from_xywh(15.0, 0.0, 60.0, 30.0);
        scene.push_layer(outer);
        scene.push_layer(inner);
        scene.insert(quad(20.0, 10.0));
        scene.insert(quad(40.0, 10.0));
        scene.pop_layer();
        scene.pop_layer();
        scene.clear();
        scene.push_layer(outer);
        scene.push_layer(inner);
        assert_eq!(scene.replay(2..3, 0.0, 0.0), Some(2..3));
        scene.insert(quad(41.0, 10.0));
        scene.pop_layer();
        scene.pop_layer();
        assert_eq!(
            scene.damage(window()),
            Reach::Within(Bounds::from_xywh(39.0, 0.0, 13.0, 11.0))
        );
        assert_eq!(
            scene.damage_before_previous(window(), 5),
            Reach::Within(outer)
        );
    }

    #[test]
    fn popping_a_nested_clip_across_an_unmoved_replay_is_damage() {
        let mut scene = Scene::new();
        let outer = Bounds::from_xywh(0.0, 0.0, 200.0, 50.0);
        let inner = Bounds::from_xywh(15.0, 0.0, 60.0, 30.0);
        scene.push_layer(outer);
        scene.push_layer(inner);
        scene.pop_layer();
        scene.insert(quad(100.0, 10.0));
        scene.pop_layer();
        scene.clear();
        scene.push_layer(outer);
        scene.push_layer(inner);
        assert_eq!(scene.replay(3..4, 0.0, 0.0), Some(2..3));
        scene.pop_layer();
        scene.pop_layer();
        assert_eq!(scene.damage(window()), Reach::Within(outer));
    }

    #[test]
    fn a_shifted_pop_changes_the_clip_scope_even_with_same_index_replay() {
        let mut scene = Scene::new();
        let outer = Bounds::from_xywh(0.0, 0.0, 200.0, 50.0);
        let inner = Bounds::from_xywh(15.0, 0.0, 60.0, 30.0);
        scene.push_layer(outer);
        scene.push_layer(inner);
        scene.pop_layer();
        scene.insert(quad(100.0, 10.0));
        scene.insert(quad(20.0, 10.0));
        scene.pop_layer();
        scene.clear();
        scene.push_layer(outer);
        scene.push_layer(inner);
        scene.insert(quad(20.0, 10.0));
        assert_eq!(scene.replay(3..4, 0.0, 0.0), Some(3..4));
        scene.pop_layer();
        scene.pop_layer();
        assert!(scene.same_replay_order_and_gaps(|_, _| true));
        assert!(!scene.same_replay_order_and_gaps(same_clip_scope));
        assert_eq!(scene.damage(window()), Reach::Within(outer));
    }

    #[test]
    fn mismatched_radius_or_moved_replay_keeps_conservative_clip_damage() {
        let mut scene = Scene::new();
        let bounds = Bounds::from_xywh(0.0, 0.0, 200.0, 50.0);
        scene.push_layer(bounds);
        scene.insert(quad(20.0, 10.0));
        scene.pop_layer();
        scene.clear();
        scene.insert(Primitive::PushClip {
            bounds,
            corner_radii: Corners::all(4.0),
        });
        assert_eq!(scene.replay(1..2, 0.0, 0.0), Some(1..2));
        scene.insert(Primitive::PopClip);
        assert_eq!(scene.damage(window()), Reach::Within(bounds));
        scene.clear();
        scene.insert(Primitive::PushClip {
            bounds,
            corner_radii: Corners::all(4.0),
        });
        assert_eq!(scene.replay(1..2, 1.0, 0.0), Some(1..2));
        scene.insert(Primitive::PopClip);
        assert_eq!(scene.damage(window()), Reach::Within(bounds));
    }

    #[test]
    fn a_background_painted_again_the_same_is_not_damage() {
        let mut scene = Scene::new();
        scene.insert(quad(0.0, 1_000.0));
        scene.insert(quad(10.0, 10.0));
        scene.insert(quad(30.0, 10.0));
        scene.clear();
        // The background again, the first box replayed, the second changed.
        scene.insert(quad(0.0, 1_000.0));
        assert_eq!(scene.replay(1..2, 0.0, 0.0), Some(1..2));
        scene.insert(quad(31.0, 10.0));
        // Both places of the changed box, with a pixel for antialiasing.
        assert_eq!(
            scene.damage(window()),
            Reach::Within(Bounds::from_xywh(29.0, 0.0, 13.0, 11.0))
        );
    }

    #[test]
    fn a_background_a_replay_moved_across_is_damage() {
        let mut scene = Scene::new();
        scene.insert(quad(10.0, 10.0));
        scene.insert(quad(0.0, 1_000.0));
        scene.clear();
        // A new box first: the same background is at the same index, but the
        // box replayed in place is now drawn over it rather than under it.
        scene.insert(quad(500.0, 10.0));
        scene.insert(quad(0.0, 1_000.0));
        assert_eq!(scene.replay(0..1, 0.0, 0.0), Some(2..3));
        assert_eq!(
            scene.damage(window()),
            Reach::Within(Bounds::from_xywh(0.0, 0.0, 1_000.0, 11.0))
        );
    }

    #[test]
    fn a_later_replay_can_cross_more_than_one_earlier_range() {
        let mut scene = Scene::new();
        scene.insert(quad(10.0, 10.0));
        scene.insert(quad(80.0, 20.0));
        let mut top = quad(80.0, 20.0);
        if let Primitive::Quad { background, .. } = &mut top {
            *background = Rgba::RED;
        }
        scene.insert(top);
        scene.clear();
        // C, A, B: both A and B cross C, but only B overlaps it.
        for index in [2, 0, 1] {
            scene.replay(index..index + 1, 0.0, 0.0).unwrap();
        }
        let overlap = Bounds::from_xywh(80.0, 0.0, 20.0, 10.0);
        assert_eq!(scene.damage(overlap), Reach::Within(overlap));

        scene.clear();
        // An empty range draws nothing and cannot reorder the next replay.
        assert_eq!(scene.replay(3..3, 0.0, 0.0), Some(0..0));
        for index in 0..3 {
            scene.replay(index..index + 1, 0.0, 0.0).unwrap();
        }
        assert_eq!(scene.damage(window()), Reach::Nothing);
    }

    #[test]
    fn adding_or_removing_a_clip_repaints_the_exposed_part_of_a_replay() {
        let mut scene = Scene::new();
        let clip = Bounds::from_xywh(0.0, 0.0, 20.0, 10.0);
        let outside = Bounds::from_xywh(20.0, 0.0, 80.0, 10.0);
        scene.push_layer(clip);
        scene.insert(quad(0.0, 100.0));
        scene.pop_layer();
        scene.clear();
        scene.replay(1..2, 0.0, 0.0).unwrap();
        assert_eq!(scene.damage(outside), Reach::Within(outside));

        scene.clear();
        scene.push_layer(clip);
        scene.replay(0..1, 0.0, 0.0).unwrap();
        scene.pop_layer();
        assert_eq!(scene.damage(outside), Reach::Within(outside));
    }

    #[test]
    fn a_shifted_pop_repaints_a_reused_draw_but_not_its_unclipped_background() {
        let mut scene = Scene::new();
        let clip = Bounds::from_xywh(0.0, 0.0, 20.0, 10.0);
        scene.insert(quad(0.0, 1_000.0));
        scene.push_layer(clip);
        scene.insert(quad(2.0, 4.0));
        scene.insert(quad(0.0, 100.0));
        scene.pop_layer();
        scene.clear();
        scene.insert(quad(0.0, 1_000.0));
        scene.replay(1..2, 0.0, 0.0).unwrap();
        scene.insert(Primitive::PopClip);
        scene.insert(quad(0.0, 100.0));
        assert_eq!(
            scene.damage(window()),
            Reach::Within(Bounds::from_xywh(0.0, 0.0, 101.0, 11.0))
        );
    }

    #[test]
    fn a_translation_after_an_unchanged_clip_only_damages_the_moving_quad() {
        let mut scene = Scene::new();
        let viewport = Bounds::from_xywh(0.0, 0.0, 1_000.0, 1_000.0);
        let mut background = quad(0.0, 1_000.0);
        if let Primitive::Quad { bounds, .. } = &mut background {
            *bounds = viewport;
        }
        scene.insert(background);
        scene.push_layer(Bounds::from_xywh(0.0, 0.0, 20.0, 20.0));
        scene.insert(quad(5.0, 10.0));
        scene.pop_layer();
        let mut moving = quad(800.0, 10.0);
        moving.translate(0.0, 800.0);
        scene.insert(moving);
        scene.clear();
        scene.replay(0..4, 0.0, 0.0).unwrap();
        scene.replay(4..5, 1.0, 0.0).unwrap();
        #[cfg(all(target_os = "macos", feature = "metal"))]
        assert!(!scene.has_same_paint());
        assert_eq!(
            scene.damage(viewport),
            Reach::Within(Bounds::from_xywh(799.0, 799.0, 13.0, 12.0))
        );
    }

    #[test]
    fn a_far_away_replay_cannot_round_a_visible_edge_inward() {
        let mut scene = Scene::new();
        for x in [5.0, -1_073_741_824.0, 70.0] {
            scene.insert(quad(x, 10.0));
        }
        scene.clear();
        scene.replay(2..3, 0.0, 0.0).unwrap();
        scene.replay(0..1, 32.0, 0.0).unwrap();
        scene.replay(1..2, 0.0, 0.0).unwrap();
        let original = Bounds::from_xywh(5.0, 0.0, 10.0, 10.0);
        assert_eq!(scene.damage(original), Reach::Within(original));
    }

    #[test]
    fn fractional_clip_resize_includes_the_last_device_column() {
        let mut scene = Scene::new();
        scene.push_layer(Bounds::from_xywh(0.5, 0.0, 9.5, 10.0));
        scene.insert(quad(0.0, 20.0));
        scene.pop_layer();
        scene.clear();
        scene.push_layer(Bounds::from_xywh(0.5, 0.0, 10.5, 10.0));
        scene.replay(1..2, 0.0, 0.0).unwrap();
        scene.pop_layer();
        // The renderer rounds the device origin and width separately.
        let column = Bounds::from_xywh(11.0, 0.0, 1.0, 10.0);
        assert_eq!(scene.damage(column), Reach::Within(column));
    }

    #[test]
    fn growing_or_shrinking_a_frame_does_not_damage_earlier_replayed_clips() {
        let mut scene = Scene::new();
        scene.push_layer(Bounds::from_xywh(0.0, 0.0, 20.0, 10.0));
        scene.insert(quad(0.0, 100.0));
        scene.pop_layer();
        for append in [true, false] {
            scene.clear();
            scene.replay(0..3, 0.0, 0.0).unwrap();
            if append {
                scene.insert(quad(800.0, 10.0));
            }
            #[cfg(all(target_os = "macos", feature = "metal"))]
            assert!(!scene.has_same_paint());
            assert_eq!(
                scene.damage(window()),
                Reach::Within(Bounds::from_xywh(799.0, 0.0, 12.0, 11.0))
            );
        }
    }

    #[test]
    fn removing_a_broken_image_repaints_the_entire_placeholder() {
        use crate::{ImageFit, ImageSource};
        let bounds = Bounds::from_xywh(8., 8., 48., 16.);
        let paint = |scene: &mut Scene| {
            scene.push_layer(window());
            scene.insert(quad(0., 64.));
            scene.pop_layer();
        };
        for (width, height, len) in [(1, 1, 0), (1, 1, 5), (0, 1, 0), (1 << 31, 1 << 31, 0)] {
            let mut scene = Scene::new();
            paint(&mut scene);
            scene.insert(Primitive::Image {
                bounds,
                source: ImageSource::Data {
                    data: vec![0; len],
                    width,
                    height,
                },
                fit: ImageFit::Contain,
                corner_radii: Corners::ZERO,
                opacity: 1.,
            });
            scene.clear();
            paint(&mut scene);
            assert_eq!(
                scene.damage(window()),
                Reach::Within(Bounds::from_xywh(7., 7., 50., 18.))
            );
        }
    }
}
