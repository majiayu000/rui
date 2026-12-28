//! Primitives recorded once and drawn again unchanged.

use super::primitives::{EDGE, add_up, reach_from_edges};
use super::{Primitive, Reach};
use crate::core::geometry::{Bounds, Point};
use std::sync::Arc;

/// Primitives recorded once to be drawn again as they are, what a
/// [`Canvas`](crate::elements::Canvas) with a cache key and an
/// [`svg`](crate::elements::svg) icon paint. Cloning one shares its primitives.
///
/// Drawn with [`Primitive::Picture`]. The renderer keeps what it planned for a
/// picture, and while the picture is drawn again at the same offset, scale and
/// clip it copies that instead of planning the primitives again.
#[derive(Clone, Debug)]
pub struct Picture(Arc<PictureData>);

#[derive(Debug)]
pub(crate) struct PictureData {
    primitives: Box<[Primitive]>,
    reach: Reach,
    recompute_on_move: bool,
}

impl Picture {
    /// A picture of `primitives`, drawn in order.
    ///
    /// # Panics
    ///
    /// When its clips are not balanced, every `PushClip` popped by a later
    /// `PopClip`, or when one of `primitives` is a picture itself.
    pub fn new(primitives: impl Into<Vec<Primitive>>) -> Self {
        let primitives: Box<[Primitive]> = primitives.into().into_boxed_slice();
        let mut depth = 0usize;
        let mut reach = Reach::Nothing;
        let mut largest = 0_f32;
        let mut include = |p: Point| {
            largest = largest.max(p.x.abs()).max(p.y.abs());
            p
        };
        let mut lost_image = false;
        for primitive in &primitives {
            match primitive {
                Primitive::PushClip { .. } => depth += 1,
                Primitive::PopClip => {
                    depth = depth
                        .checked_sub(1)
                        .expect("a picture pops a clip it did not push");
                }
                Primitive::Picture { .. } => panic!("a picture cannot hold another picture"),
                // A clip only cuts what the picture draws.
                primitive => {
                    let current = primitive.reach_with(&mut include);
                    if let Primitive::Image { bounds, .. } = primitive {
                        // Fitting at the recorded origin can erase an image
                        // that is visible once translated.
                        if let Reach::Within(b) = current {
                            include(b.origin);
                            include(Point::new(b.max_x(), b.max_y()));
                        } else if !bounds.is_empty() {
                            lost_image = true;
                        }
                    }
                    reach = union(reach, current);
                }
            }
        }
        // If the distance between representable positions exceeds the edge
        // padding, moving a primitive can skip that padding altogether.
        let recompute_on_move = lost_image || largest.next_up() - largest > EDGE;
        assert_eq!(depth, 0, "a picture leaves a clip pushed");
        Self(Arc::new(PictureData {
            primitives,
            reach,
            recompute_on_move,
        }))
    }

    pub fn primitives(&self) -> &[Primitive] {
        &self.0.primitives
    }

    /// What the primitives can draw on, at offset zero.
    pub fn reach(&self) -> Reach {
        self.0.reach
    }

    pub(super) fn reach_at(&self, offset: Point) -> Reach {
        if !self.0.recompute_on_move || offset == Point::ZERO {
            return moved(self.reach(), offset.x, offset.y);
        }
        // Painting adds the offset to each primitive before computing its
        // geometry. At coarse origins, moving the recorded reach can differ.
        self.primitives()
            .iter()
            .fold(Reach::Nothing, |reach, p| match p {
                Primitive::PushClip { .. } | Primitive::PopClip => reach,
                _ => union(reach, p.reach_with(|origin| origin + offset)),
            })
    }

    /// Whether `other` shares this picture's primitives.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub(crate) fn shared(&self) -> &Arc<PictureData> {
        &self.0
    }
}

fn union(a: Reach, b: Reach) -> Reach {
    match (a, b) {
        (Reach::Unbounded, _) | (_, Reach::Unbounded) => Reach::Unbounded,
        (Reach::Nothing, other) | (other, Reach::Nothing) => other,
        (Reach::Within(a), Reach::Within(b)) if a.is_empty() || b.is_empty() => {
            Reach::Within(a.union(&b))
        }
        (Reach::Within(a), Reach::Within(b)) => reach_from_edges([
            a.x().min(b.x()),
            a.y().min(b.y()),
            add_up(a.x(), a.width()).max(add_up(b.x(), b.width())),
            add_up(a.y(), a.height()).max(add_up(b.y(), b.height())),
        ]),
    }
}

/// `reach` moved by `(dx, dy)`.
fn moved(reach: Reach, dx: f32, dy: f32) -> Reach {
    match reach {
        Reach::Within(_) if dx == 0. && dy == 0. => reach,
        // Move the origin before adding its extent. Even the entire width
        // can disappear at the old origin, then become visible after a move.
        Reach::Within(b) if !b.is_empty() => reach_from_edges([
            -add_up(-b.x(), -dx),
            -add_up(-b.y(), -dy),
            add_up(add_up(b.x(), dx), b.width()),
            add_up(add_up(b.y(), dy), b.height()),
        ]),
        Reach::Within(bounds) => Reach::Within(Bounds::from_xywh(
            bounds.x() + dx,
            bounds.y() + dy,
            bounds.width(),
            bounds.height(),
        )),
        other => other,
    }
}

#[test]
fn picture_reach_keeps_the_far_edge_after_merging_and_moving() {
    use crate::core::color::Rgba;
    use crate::renderer::PathVertex;

    let path = |left, right| Primitive::Path {
        vertices: vec![
            PathVertex::new(left, 4.),
            PathVertex::new(right, 4.),
            PathVertex::new(right, 20.),
        ]
        .into(),
        offset: Point::ZERO,
        color: Rgba::WHITE,
        stroke_width: None,
    };
    let mut small = path(8., 22.);
    small.translate(1e30, 0.);
    assert!(matches!(moved(small.reach(), -1e30, 0.), Reach::Within(b)
        if b.x() <= 7. && b.max_x() >= 23.));

    let far = Reach::Within(Bounds::from_xywh(1e30, 4., 6., 16.));
    for reach in [far, union(far, far)] {
        assert!(matches!(moved(reach, -1e30, 0.), Reach::Within(b) if b.max_x() >= 6.));
    }

    let big = path(-134_217_728., 31.);
    let merged = Picture::new(vec![big.clone(), path(34., 38.)]);
    for (reach, end) in [
        (merged.reach(), 39.),
        (moved(big.reach(), 4., 0.), 36.),
        (moved(big.reach(), -9., 0.), 23.),
    ] {
        assert!(matches!(reach, Reach::Within(b) if b.max_x() >= end));
    }
}

#[test]
fn a_picture_adds_offsets_before_measuring_a_path() {
    use crate::core::color::Rgba;
    use crate::renderer::PathVertex;

    let x = 134_217_728.;
    let path = Primitive::Path {
        vertices: [
            PathVertex::new(x, 4.),
            PathVertex::new(x + 16., 4.),
            PathVertex::new(x + 16., 20.),
            PathVertex::new(x, 20.),
        ]
        .into(),
        offset: Point::new(-x, 0.),
        color: Rgba::WHITE,
        stroke_width: None,
    };
    let placed = Primitive::Picture {
        picture: Picture::new([path]),
        offset: Point::new(5., 0.),
    };
    // -x + 5 rounds to -x + 8. The path paints columns 8 through 23.
    assert!(matches!(placed.reach(), Reach::Within(b) if b.x() <= 8. && b.max_x() >= 24.));
}

#[test]
fn a_picture_fits_an_image_at_its_drawn_origin() {
    use crate::core::style::Corners;
    use crate::{ImageFit, ImageSource};

    let image = |bounds| Primitive::Image {
        bounds,
        source: ImageSource::Data {
            width: 1,
            height: 1,
            data: vec![255; 4],
        },
        fit: ImageFit::Fill,
        corner_radii: Corners::ZERO,
        opacity: 1.,
    };
    let a = 134_217_728.;
    // The intersection can lose the whole height, or just round the far
    // edge inward while the near edge is still close to the origin.
    for (bounds, offset, end) in [
        (Bounds::from_xywh(12., a, 8., 6.), Point::new(0., -a), 6.),
        (
            Bounds::from_xywh(12., 5., 8., a),
            Point::new(0., -a + 24.),
            32.,
        ),
    ] {
        let placed = Primitive::Picture {
            picture: Picture::new([image(bounds)]),
            offset,
        };
        assert!(matches!(placed.reach(), Reach::Within(b) if b.y() <= 0. && b.max_y() >= end));
    }
}
