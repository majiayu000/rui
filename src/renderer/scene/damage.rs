//! Where a frame can differ from the one before it.

use super::{Scene, damage_reach, union};
use crate::core::geometry::Bounds;
use crate::renderer::primitives::{Primitive, Reach};

/// A range of the previous frame replayed in place, and where it landed.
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
        self.same_replay_order_and_gaps(same_paint_command)
    }

    /// Compare repaint gaps after checking that replays leave no holes at a
    /// different index or after a move. The consumed slots now contain pops.
    fn same_replay_order_and_gaps(&self, same: impl Fn(&Primitive, &Primitive) -> bool) -> bool {
        if self.primitives.len() != self.previous_primitives.len() {
            return false;
        }
        let same_range = |start, end| {
            self.primitives[start..end]
                .iter()
                .zip(&self.previous_primitives[start..end])
                .all(|(current, previous)| same(current, previous))
        };
        let (mut cursor, mut replayed) = (0, 0);
        for source in &self.in_place_sources {
            if source.start != source.previous_start || !same_range(cursor, source.start) {
                return false;
            }
            replayed += source.previous_end - source.previous_start;
            cursor = source.previous_end;
        }
        replayed == self.replayed && same_range(cursor, self.primitives.len())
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
        let mut clips_unchanged = None;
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
                        && *clips_unchanged.get_or_insert_with(|| {
                            self.same_replay_order_and_gaps(same_clip_scope)
                        })));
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
            if repainted.next_if_eq(&index).is_some() {
                continue;
            }
            damage = union(damage, seen(damage_reach(primitive)));
            if damage == Reach::Unbounded {
                return damage;
            }
        }
        damage
    }

    /// Whether primitive `index`, painted rather than replayed, is the one the
    /// previous frame drew at `index` and drawn in the same order against
    /// everything replayed in place, so where only it draws nothing changes.
    /// `before` in-place replays landed before `index`.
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

/// Paint commands agree on every clip's scope when the pushes and pops
/// occur at the same positions in both complete command streams.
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
}
