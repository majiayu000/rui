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
        if self.primitives.len() != self.previous_primitives.len() {
            return false;
        }
        let same_range = |start, end| {
            self.primitives[start..end]
                .iter()
                .zip(&self.previous_primitives[start..end])
                .all(|(current, previous)| same_paint_command(current, previous))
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
            if index < end && self.repainted_same(index, before) {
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
        (
            Primitive::PushClip {
                bounds,
                corner_radii,
            },
            Primitive::PushClip {
                bounds: b_bounds,
                corner_radii: b_corner_radii,
            },
        ) => bounds == b_bounds && corner_radii == b_corner_radii,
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
        (Primitive::PopClip, Primitive::PopClip) => true,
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
