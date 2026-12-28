//! Rendering primitives - the basic shapes the GPU can draw

use crate::core::SharedStr;
use crate::core::color::Rgba;
use crate::core::geometry::{Bounds, Edges, Point, Size};
use crate::core::style::Corners;
use crate::elements::fit_bounds;
use crate::elements::text::TextAlign;
use crate::renderer::Picture;
use crate::renderer::text::{BaseDirection, FontFeatures, FontGlyph};
use crate::{ImageFit, ImageSource};
use bytemuck::{Pod, Zeroable};
use std::sync::Arc;

/// GPU-renderable primitives
#[derive(Debug, Clone)]
pub enum Primitive {
    /// A filled/stroked rectangle with optional rounded corners
    Quad {
        bounds: Bounds,
        background: Rgba,
        border_color: Rgba,
        border_widths: Edges,
        corner_radii: Corners,
    },

    /// A shadow behind an element
    Shadow {
        bounds: Bounds,
        corner_radii: Corners,
        blur_radius: f32,
        color: Rgba,
    },

    /// Linear gradient fill
    LinearGradient {
        bounds: Bounds,
        start: Rgba,
        end: Rgba,
        angle: f32,
        border_color: Rgba,
        border_widths: Edges,
        corner_radii: Corners,
    },

    /// Radial gradient fill
    RadialGradient {
        bounds: Bounds,
        inner: Rgba,
        outer: Rgba,
        border_color: Rgba,
        border_widths: Edges,
        corner_radii: Corners,
    },

    /// Text rendering
    Text {
        bounds: Bounds,
        content: SharedStr,
        color: Rgba,
        /// The em, in logical pixels.
        font_size: f32,
        font_weight: u16,
        font_family: Option<Arc<str>>,
        /// OpenType feature settings, such as [`FontFeatures::no_ligatures`].
        font_features: FontFeatures,
        line_height: f32,
        align: TextAlign,
        /// The base direction of the paragraph the text is a line of.
        direction: BaseDirection,
    },

    /// One glyph a [`GlyphResolver`](crate::renderer::text::GlyphResolver)
    /// resolved, its pen at `origin` on the baseline, at an em of `font_size`.
    /// Nothing is shaped: a grid draws each cell's glyph where the cell puts it,
    /// and changing one cell redraws only that glyph.
    Glyph {
        glyph: FontGlyph,
        origin: Point,
        font_size: f32,
        color: Rgba,
    },

    /// Image rendering
    Image {
        bounds: Bounds,
        source: ImageSource,
        fit: ImageFit,
        corner_radii: Corners,
        opacity: f32,
    },

    /// Path (for custom vector graphics): a polygon filled by the nonzero
    /// rule, or with `stroke_width` a polyline stroked with butt ends and miter
    /// joins, beveled past a miter limit of 4. Curves are flattened by the caller.
    ///
    /// Each vertex is drawn at its position plus `offset`. The vertices are
    /// shared: keep the `Arc` and paint clones of it while the shape stays the
    /// same, and the renderer keeps what it worked out for the path (its edges,
    /// tiles or atlas sprite) instead of doing it again each frame. Moving the
    /// path changes only `offset`.
    Path {
        vertices: Arc<[PathVertex]>,
        offset: Point,
        color: Rgba,
        stroke_width: Option<f32>,
    },

    /// Primitives recorded once, drawn moved by `offset`; see [`Picture`].
    Picture { picture: Picture, offset: Point },

    /// Clipping mask push
    PushClip {
        bounds: Bounds,
        corner_radii: Corners,
    },

    /// Clipping mask pop
    PopClip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimitiveKind {
    Quad,
    Shadow,
    LinearGradient,
    RadialGradient,
    Text,
    Glyph,
    Image,
    Path,
    Picture,
    PushClip,
    PopClip,
}

impl PrimitiveKind {
    pub const ALL: [Self; 11] = [
        Self::Quad,
        Self::Shadow,
        Self::LinearGradient,
        Self::RadialGradient,
        Self::Text,
        Self::Glyph,
        Self::Image,
        Self::Path,
        Self::Picture,
        Self::PushClip,
        Self::PopClip,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Quad => "quad",
            Self::Shadow => "shadow",
            Self::LinearGradient => "linear_gradient",
            Self::RadialGradient => "radial_gradient",
            Self::Text => "text",
            Self::Glyph => "glyph",
            Self::Image => "image",
            Self::Path => "path",
            Self::Picture => "picture",
            Self::PushClip => "push_clip",
            Self::PopClip => "pop_clip",
        }
    }
}

impl Primitive {
    /// Whether [`Self::translate`] by `(dx, dy)` gives bit for bit the
    /// coordinates painting at the moved origin computes.
    ///
    /// Paint computes a coordinate as an integral origin plus an offset, so
    /// moving it by a whole number is exact unless the sum changes binade,
    /// where rounding to the coarser grid can land on a neighbouring float.
    pub fn translates_exactly(&self, dx: f32, dy: f32) -> bool {
        fn exact(value: f32, by: f32) -> bool {
            if by == 0.0 {
                return true;
            }
            let moved = value + by;
            by.fract() == 0.0
                && moved.is_finite()
                && ((value.fract() == 0.0 && moved.abs() < 16_777_216.0)
                    || (value.is_sign_negative() == moved.is_sign_negative()
                        && value.abs().to_bits() >> 23 == moved.abs().to_bits() >> 23))
        }
        let bounds = |bounds: &Bounds| exact(bounds.origin.x, dx) && exact(bounds.origin.y, dy);
        match self {
            Self::Quad { bounds: b, .. }
            | Self::Shadow { bounds: b, .. }
            | Self::LinearGradient { bounds: b, .. }
            | Self::RadialGradient { bounds: b, .. }
            | Self::Text { bounds: b, .. }
            | Self::Image { bounds: b, .. }
            | Self::PushClip { bounds: b, .. } => bounds(b),
            // Painting may move the offset or the vertices, so both must move
            // exactly.
            Self::Path {
                vertices, offset, ..
            } => {
                exact(offset.x, dx)
                    && exact(offset.y, dy)
                    && vertices.iter().all(|vertex| {
                        exact(vertex.position[0] + offset.x, dx)
                            && exact(vertex.position[1] + offset.y, dy)
                    })
            }
            // Its primitives are drawn at the offset either way.
            Self::Picture { offset, .. } | Self::Glyph { origin: offset, .. } => {
                exact(offset.x, dx) && exact(offset.y, dy)
            }
            Self::PopClip => true,
        }
    }

    /// Move the primitive by `(dx, dy)`.
    pub fn translate(&mut self, dx: f32, dy: f32) {
        let shift = |bounds: &mut Bounds| {
            bounds.origin.x += dx;
            bounds.origin.y += dy;
        };
        match self {
            Self::Quad { bounds, .. }
            | Self::Shadow { bounds, .. }
            | Self::LinearGradient { bounds, .. }
            | Self::RadialGradient { bounds, .. }
            | Self::Text { bounds, .. }
            | Self::Image { bounds, .. }
            | Self::PushClip { bounds, .. } => shift(bounds),
            Self::Path { offset, .. }
            | Self::Picture { offset, .. }
            | Self::Glyph { origin: offset, .. } => {
                offset.x += dx;
                offset.y += dy;
            }
            Self::PopClip => {}
        }
    }

    pub fn kind(&self) -> PrimitiveKind {
        match self {
            Self::Quad { .. } => PrimitiveKind::Quad,
            Self::Shadow { .. } => PrimitiveKind::Shadow,
            Self::LinearGradient { .. } => PrimitiveKind::LinearGradient,
            Self::RadialGradient { .. } => PrimitiveKind::RadialGradient,
            Self::Text { .. } => PrimitiveKind::Text,
            Self::Glyph { .. } => PrimitiveKind::Glyph,
            Self::Image { .. } => PrimitiveKind::Image,
            Self::Path { .. } => PrimitiveKind::Path,
            Self::Picture { .. } => PrimitiveKind::Picture,
            Self::PushClip { .. } => PrimitiveKind::PushClip,
            Self::PopClip => PrimitiveKind::PopClip,
        }
    }

    /// Whether this primitive can put any pixel inside `visible`.
    ///
    /// Conservative: `true` whenever that cannot be ruled out from the primitive
    /// alone. Text is centred on its ink, which can be wider than its bounds,
    /// so it is not ruled out horizontally.
    pub fn may_touch(&self, visible: &Bounds) -> bool {
        match self.reach() {
            Reach::Nothing => false,
            Reach::Within(reach) => reach.intersects(visible),
            Reach::Unbounded => true,
        }
    }

    /// Everything the primitive can draw on.
    pub fn reach(&self) -> Reach {
        self.reach_with(|p| p)
    }

    /// Follow the same order as translate, without cloning image data.
    #[inline]
    pub(super) fn reach_with(&self, mut place: impl FnMut(Point) -> Point) -> Reach {
        let mut shifted = |b: &Bounds| Bounds::new(place(b.origin), b.size);
        Reach::Within(match self {
            Self::Quad { bounds, .. }
            | Self::LinearGradient { bounds, .. }
            | Self::RadialGradient { bounds, .. } => quad_reach(shifted(bounds)),
            Self::Shadow {
                bounds,
                blur_radius,
                ..
            } => {
                let blur = blur_radius.max(0.0) * 3.0 + EDGE;
                outset(shifted(bounds), blur, blur)
            }
            Self::Text {
                bounds, font_size, ..
            } => text_reach(shifted(bounds), *font_size),
            Self::Glyph {
                glyph,
                origin,
                font_size,
                ..
            } => glyph_reach(glyph, place(*origin), *font_size),
            Self::Path {
                vertices,
                offset,
                stroke_width,
                ..
            } => return path_reach(vertices, place(*offset), *stroke_width),
            Self::Picture { picture, offset } => {
                return picture.reach_at(place(*offset));
            }
            // Letterboxing only narrows the reach of a valid image. The
            // broken-image placeholder fills the entire container.
            Self::Image {
                bounds,
                source,
                fit,
                ..
            } => {
                let bounds = &shifted(bounds);
                let fitted = |w: u32, h: u32| {
                    let size = Size::new(w as f32, h as f32);
                    fit_bounds(*bounds, size, *fit).intersection(bounds)
                };
                let drawn = match source {
                    ImageSource::Data {
                        width,
                        height,
                        data,
                    } if crate::DecodedImage::rgba_len(*width, *height) == Some(data.len()) => {
                        fitted(*width, *height)
                    }
                    ImageSource::Decoded(image) => fitted(image.width(), image.height()),
                    _ => Some(*bounds),
                };
                match drawn {
                    Some(drawn) if !drawn.is_empty() => outset(drawn, EDGE, EDGE),
                    _ => return Reach::Nothing,
                }
            }
            Self::PushClip { .. } | Self::PopClip => return Reach::Unbounded,
        })
    }
}

/// What a primitive can draw on; see [`Primitive::reach`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reach {
    /// Nothing, as an empty path.
    Nothing,
    /// Only pixels inside these bounds.
    Within(Bounds),
    /// Cannot be bounded from the primitive alone: a clip changes what other
    /// primitives show.
    Unbounded,
}

/// What a [`Primitive::Path`] can draw on.
// Kept out of `Primitive::reach`, which runs for every quad drawn.
#[inline(never)]
pub(crate) fn path_reach(
    vertices: &[PathVertex],
    offset: Point,
    stroke_width: Option<f32>,
) -> Reach {
    let Some(first) = vertices.first() else {
        return Reach::Nothing;
    };
    let (mut x0, mut y0) = (first.position[0], first.position[1]);
    let (mut x1, mut y1) = (x0, y0);
    for vertex in vertices {
        x0 = x0.min(vertex.position[0]);
        y0 = y0.min(vertex.position[1]);
        x1 = x1.max(vertex.position[0]);
        y1 = y1.max(vertex.position[1]);
    }
    // A miter reaches up to half the miter limit in widths past its vertex.
    let pad = stroke_width.unwrap_or(0.0).max(0.0) * MITER_REACH + EDGE;
    reach_from_edges([
        -add_up(add_up(-x0, -offset.x), pad),
        -add_up(add_up(-y0, -offset.y), pad),
        add_up(add_up(x1, offset.x), pad),
        add_up(add_up(y1, offset.y), pad),
    ])
}

/// Round a bound upwards only when the sum falls short. Subtracting
/// the larger operand recovers how much of the smaller one survived.
pub(super) fn add_up(a: f32, b: f32) -> f32 {
    let sum = a + b;
    if sum - a < b || sum - b < a {
        sum.next_up()
    } else {
        sum
    }
}

/// Keep both extrema when the width is added back to a distant origin.
pub(super) fn reach_from_edges([x, y, right, bottom]: [f32; 4]) -> Reach {
    // A negative infinite origin plus an infinite size has no usable end.
    if !x.is_finite() || !y.is_finite() {
        return Reach::Unbounded;
    }
    Reach::Within(Bounds::from_xywh(
        x,
        y,
        add_up(right, -x),
        add_up(bottom, -y),
    ))
}

/// What a [`Primitive::Quad`] or gradient at `bounds` can draw on.
pub(crate) fn quad_reach(bounds: Bounds) -> Bounds {
    outset(bounds, EDGE, EDGE)
}

/// What a [`Primitive::Text`] at `bounds` can draw on. Text is centred on its
/// ink, which can be wider than its bounds, so it is unbounded horizontally.
pub(crate) fn text_reach(bounds: Bounds, font_size: f32) -> Bounds {
    outset(bounds, f32::INFINITY, font_size.max(0.0) * 2.0 + EDGE)
}

/// What a [`Primitive::Glyph`] can draw on: its advance from two ems above
/// the baseline to one below, and half an em to either side for side bearings
/// and fallback faces drawn larger than the em.
fn glyph_reach(glyph: &FontGlyph, origin: Point, font_size: f32) -> Bounds {
    let em = font_size.max(0.0);
    let advance = glyph.advance(em).max(0.0);
    let pad = em * 0.5 + EDGE;
    outset(
        Bounds::from_xywh(origin.x, origin.y - em * 1.5, advance, em * 2.0),
        pad,
        pad,
    )
}

/// Antialiasing reaches about one pixel past an edge.
pub(super) const EDGE: f32 = 1.0;

/// How many stroke widths a stroke reaches past its vertices: half the miter
/// limit of 4, where a miter is cut to a bevel.
const MITER_REACH: f32 = 2.0;

fn outset(bounds: Bounds, dx: f32, dy: f32) -> Bounds {
    // If padding moves the origin but disappears from the extent, the far
    // edge can retreat. Keep at least one representable step of growth.
    let grow = |size: f32, pad: f32| {
        let expanded = size + pad * 2.;
        if expanded == size && size > 0. {
            size.next_up()
        } else {
            expanded
        }
    };
    let (x, width) = if dx.is_infinite() {
        (f32::MIN / 4.0, f32::MAX / 2.0)
    } else {
        (bounds.x() - dx, grow(bounds.width(), dx))
    };
    Bounds::from_xywh(x, bounds.y() - dy, width, grow(bounds.height(), dy))
}

/// Vertex for path rendering
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct PathVertex {
    pub position: [f32; 2],
}

impl PathVertex {
    pub fn new(x: f32, y: f32) -> Self {
        Self { position: [x, y] }
    }
}

/// GPU-ready quad data (matches shader layout)
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct GpuQuad {
    // Bounds (origin x, y, size width, height)
    pub bounds: [f32; 4],
    // Background color
    pub background: [f32; 4],
    // Border color
    pub border_color: [f32; 4],
    // Border widths (top, right, bottom, left)
    pub border_widths: [f32; 4],
    // Corner radii (top_left, top_right, bottom_right, bottom_left)
    pub corner_radii: [f32; 4],
    // Gradient start color (for gradients)
    pub gradient_start: [f32; 4],
    // Gradient end color (for gradients)
    pub gradient_end: [f32; 4],
    // Gradient params: x = fill_type (0 solid, 1 linear, 2 radial), y = angle (radians),
    // z = 1 for a plain quad whose edges lie on device pixels
    pub gradient_params: [f32; 4],
}

impl GpuQuad {
    /// A solid fill with square corners and no border.
    pub(crate) fn is_plain(&self) -> bool {
        // Zero or negative zero in every radius and width: no bit but the signs.
        const SIGNS: u128 = 0x8000_0000_8000_0000_8000_0000_8000_0000;
        let bits = bytemuck::cast::<_, u128>(self.corner_radii)
            | bytemuck::cast::<_, u128>(self.border_widths);
        (bits & !SIGNS == 0) & (self.gradient_params[0] < 0.5)
    }

    pub fn solid(
        bounds: Bounds,
        background: Rgba,
        border_color: Rgba,
        border_widths: Edges,
        corner_radii: Corners,
    ) -> Self {
        Self {
            bounds: [bounds.x(), bounds.y(), bounds.width(), bounds.height()],
            background: background.to_array(),
            border_color: border_color.to_array(),
            border_widths: [
                border_widths.top,
                border_widths.right,
                border_widths.bottom,
                border_widths.left,
            ],
            corner_radii: [
                corner_radii.top_left,
                corner_radii.top_right,
                corner_radii.bottom_right,
                corner_radii.bottom_left,
            ],
            gradient_start: [0.0; 4],
            gradient_end: [0.0; 4],
            gradient_params: [0.0, 0.0, 0.0, 0.0],
        }
    }

    pub fn linear_gradient(
        bounds: Bounds,
        start: Rgba,
        end: Rgba,
        angle_radians: f32,
        border_color: Rgba,
        border_widths: Edges,
        corner_radii: Corners,
    ) -> Self {
        Self {
            bounds: [bounds.x(), bounds.y(), bounds.width(), bounds.height()],
            background: [0.0; 4],
            border_color: border_color.to_array(),
            border_widths: [
                border_widths.top,
                border_widths.right,
                border_widths.bottom,
                border_widths.left,
            ],
            corner_radii: [
                corner_radii.top_left,
                corner_radii.top_right,
                corner_radii.bottom_right,
                corner_radii.bottom_left,
            ],
            gradient_start: start.to_array(),
            gradient_end: end.to_array(),
            gradient_params: [1.0, angle_radians, 0.0, 0.0],
        }
    }

    pub fn radial_gradient(
        bounds: Bounds,
        inner: Rgba,
        outer: Rgba,
        border_color: Rgba,
        border_widths: Edges,
        corner_radii: Corners,
    ) -> Self {
        Self {
            bounds: [bounds.x(), bounds.y(), bounds.width(), bounds.height()],
            background: [0.0; 4],
            border_color: border_color.to_array(),
            border_widths: [
                border_widths.top,
                border_widths.right,
                border_widths.bottom,
                border_widths.left,
            ],
            corner_radii: [
                corner_radii.top_left,
                corner_radii.top_right,
                corner_radii.bottom_right,
                corner_radii.bottom_left,
            ],
            gradient_start: inner.to_array(),
            gradient_end: outer.to_array(),
            gradient_params: [2.0, 0.0, 0.0, 0.0],
        }
    }
}

/// GPU-ready shadow data
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct GpuShadow {
    pub bounds: [f32; 4],
    pub corner_radii: [f32; 4],
    pub color: [f32; 4],
    pub blur_radius: f32,
    pub _padding: [f32; 3],
}

impl GpuShadow {
    pub fn from_primitive(
        bounds: Bounds,
        corner_radii: Corners,
        blur_radius: f32,
        color: Rgba,
    ) -> Self {
        Self {
            bounds: [bounds.x(), bounds.y(), bounds.width(), bounds.height()],
            corner_radii: [
                corner_radii.top_left,
                corner_radii.top_right,
                corner_radii.bottom_right,
                corner_radii.bottom_left,
            ],
            color: color.to_array(),
            blur_radius,
            _padding: [0.0; 3],
        }
    }
}

#[cfg(test)]
mod precision_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> Bounds {
        Bounds::from_xywh(0.0, 0.0, 100.0, 100.0)
    }

    fn quad(bounds: Bounds) -> Primitive {
        Primitive::Quad {
            bounds,
            background: Rgba::new(1.0, 1.0, 1.0, 1.0),
            border_color: Rgba::new(0.0, 0.0, 0.0, 0.0),
            border_widths: Edges::ZERO,
            corner_radii: Corners::all(0.0),
        }
    }

    fn text(bounds: Bounds) -> Primitive {
        Primitive::Text {
            bounds,
            content: "label".to_string().into(),
            color: Rgba::new(1.0, 1.0, 1.0, 1.0),
            font_size: 14.0,
            font_weight: 400,
            font_family: None,
            font_features: Default::default(),
            line_height: 1.2,
            align: TextAlign::Left,
            direction: BaseDirection::Auto,
        }
    }

    #[test]
    fn quads_outside_are_ruled_out_and_edge_antialiasing_is_kept() {
        assert!(!quad(Bounds::from_xywh(0.0, 200.0, 50.0, 20.0)).may_touch(&view()));
        assert!(quad(Bounds::from_xywh(0.0, 99.0, 50.0, 20.0)).may_touch(&view()));
        // Ends half a pixel above the view: its antialiased edge can still land inside.
        assert!(quad(Bounds::from_xywh(0.0, -20.5, 50.0, 20.0)).may_touch(&view()));
    }

    #[test]
    fn shadow_blur_reaching_into_view_is_kept() {
        let shadow = |y| Primitive::Shadow {
            bounds: Bounds::from_xywh(0.0, y, 50.0, 20.0),
            corner_radii: Corners::all(0.0),
            blur_radius: 10.0,
            color: Rgba::new(0.0, 0.0, 0.0, 0.5),
        };
        assert!(shadow(120.0).may_touch(&view()));
        assert!(!shadow(200.0).may_touch(&view()));
    }

    #[test]
    fn text_is_only_ruled_out_vertically() {
        // Narrow bounds far to the side: centred ink may still overflow into view.
        assert!(text(Bounds::from_xywh(400.0, 10.0, 1.0, 20.0)).may_touch(&view()));
        assert!(!text(Bounds::from_xywh(0.0, 400.0, 100.0, 20.0)).may_touch(&view()));
    }

    #[test]
    fn paths_use_their_vertex_extent_and_stroke() {
        let path = |stroke_width, offset| Primitive::Path {
            vertices: vec![PathVertex::new(110.0, 10.0), PathVertex::new(150.0, 10.0)].into(),
            offset,
            color: Rgba::new(1.0, 1.0, 1.0, 1.0),
            stroke_width,
        };
        assert!(!path(None, Point::ZERO).may_touch(&view()));
        assert!(path(Some(12.0), Point::ZERO).may_touch(&view()));
        assert!(path(None, Point::new(-100.0, 0.0)).may_touch(&view()));
        let empty = Primitive::Path {
            vertices: Arc::new([]),
            offset: Point::ZERO,
            color: Rgba::new(1.0, 1.0, 1.0, 1.0),
            stroke_width: None,
        };
        assert!(!empty.may_touch(&view()));
    }

    fn image(bounds: Bounds, source: ImageSource, fit: ImageFit) -> Primitive {
        Primitive::Image {
            bounds,
            source,
            fit,
            corner_radii: Corners::all(0.0),
            opacity: 1.0,
        }
    }

    fn data(width: u32, height: u32) -> ImageSource {
        ImageSource::Data {
            data: vec![0; (width * height * 4) as usize],
            width,
            height,
        }
    }

    #[test]
    fn images_reach_no_further_than_their_bounds() {
        let bounds = Bounds::from_xywh(10.0, 20.0, 40.0, 20.0);
        let edge = Reach::Within(Bounds::from_xywh(9.0, 19.0, 42.0, 22.0));
        for source in [
            data(400, 10),
            data(10, 400),
            ImageSource::File("photo.png".to_string()),
            ImageSource::Texture(3),
        ] {
            for fit in [ImageFit::Fill, ImageFit::Cover] {
                assert_eq!(image(bounds, source.clone(), fit).reach(), edge, "{fit:?}");
            }
        }
        assert_eq!(image(bounds, data(400, 400), ImageFit::None).reach(), edge);
        // Unknown size: contain may fill the bounds.
        let file = ImageSource::File("photo.png".to_string());
        assert_eq!(image(bounds, file, ImageFit::Contain).reach(), edge);
    }

    #[test]
    fn letterboxed_images_reach_only_what_they_draw() {
        let bounds = Bounds::from_xywh(0.0, 0.0, 40.0, 20.0);
        // A square in a 40 x 20 box: 20 x 20 in the middle.
        let square = Reach::Within(Bounds::from_xywh(9.0, -1.0, 22.0, 22.0));
        assert_eq!(image(bounds, data(8, 8), ImageFit::Contain).reach(), square);
        assert_eq!(
            image(bounds, data(80, 80), ImageFit::ScaleDown).reach(),
            square
        );
        // Small enough to draw at its own size.
        let small = Reach::Within(Bounds::from_xywh(14.0, 4.0, 12.0, 12.0));
        assert_eq!(
            image(bounds, data(10, 10), ImageFit::ScaleDown).reach(),
            small
        );
        assert_eq!(image(bounds, data(10, 10), ImageFit::None).reach(), small);
    }

    #[test]
    fn offscreen_and_empty_images_are_ruled_out() {
        let below = Bounds::from_xywh(0.0, 300.0, 50.0, 50.0);
        for fit in [ImageFit::Cover, ImageFit::None, ImageFit::Fill] {
            assert!(!image(below, data(1, 400), fit).may_touch(&view()));
            assert!(!image(below, ImageSource::Texture(1), fit).may_touch(&view()));
        }
        let edge = Bounds::from_xywh(0.0, 100.5, 50.0, 50.0);
        assert!(image(edge, data(4, 4), ImageFit::Fill).may_touch(&view()));
        let empty = Bounds::from_xywh(10.0, 10.0, 0.0, 40.0);
        assert_eq!(
            image(empty, data(4, 4), ImageFit::Cover).reach(),
            Reach::Nothing
        );
    }

    #[test]
    fn clips_are_never_ruled_out() {
        assert!(Primitive::PopClip.may_touch(&view()));
        assert!(
            Primitive::PushClip {
                bounds: Bounds::from_xywh(500.0, 500.0, 1.0, 1.0),
                corner_radii: Corners::all(0.0),
            }
            .may_touch(&view())
        );
    }
}
