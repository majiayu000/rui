//! What a kept texture shows, and the device pixels a frame draws again into it.
//!
//! A window's drawables rotate and do not keep their contents, so a backend
//! draws into a texture it keeps instead: only the primitives that touch the
//! scene's damage are drawn again, scissored to it, over what the texture
//! already shows, and the texture is then copied to the drawable.

use crate::core::geometry::{Bounds, Size};
use crate::renderer::{Reach, Scene};

/// A rectangle of device pixels: a clip, or the damage of a retained frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ScissorRect {
    pub x: u64,
    pub y: u64,
    pub width: u64,
    pub height: u64,
}

/// Which scene a kept texture shows. One per kept texture.
#[derive(Debug, Default)]
pub(crate) struct RetainedFrame {
    /// [`Scene::frame`] of the scene the texture shows; 0 when it shows none.
    frame: u64,
    /// Logical size used for the kept pixels, even if the device size is unchanged.
    viewport_size: Size,
    /// Font set used for the kept texture's pixels.
    font_generation: usize,
}

impl RetainedFrame {
    /// The part of the kept texture `scene` has to draw again: `None` for all
    /// of it. `kept` says whether the texture is the one drawn last time. Until
    /// [`Self::drew`], the texture shows nothing reliable.
    pub(crate) fn damage(
        &mut self,
        kept: bool,
        scene: &Scene,
        viewport_size: Size,
        font_generation: usize,
    ) -> Option<Bounds> {
        let shows_previous =
            self.shows_previous(scene, font_generation) && self.viewport_size == viewport_size;
        self.frame = 0;
        if !(kept && shows_previous) {
            return None;
        }
        let viewport = Bounds::from_xywh(0.0, 0.0, viewport_size.width, viewport_size.height);
        match scene.damage(viewport) {
            Reach::Nothing => Some(Bounds::from_xywh(0.0, 0.0, 0.0, 0.0)),
            Reach::Within(bounds) => Some(
                bounds
                    .intersection(&viewport)
                    .unwrap_or(Bounds::from_xywh(0.0, 0.0, 0.0, 0.0)),
            ),
            Reach::Unbounded => None,
        }
    }

    /// Advance a texture that already shows this exact paint. The window
    /// driver has checked that the logical viewport did not change.
    #[cfg(all(target_os = "macos", feature = "metal"))]
    pub(crate) fn keep_same_paint(&mut self, scene: &Scene) -> bool {
        let font_generation = crate::renderer::system_fonts::system_font_generation();
        if self.shows_previous(scene, font_generation) && scene.has_same_paint() {
            self.frame = scene.frame();
            true
        } else {
            false
        }
    }

    fn shows_previous(&self, scene: &Scene, font_generation: usize) -> bool {
        self.frame != 0
            && self.frame == scene.previous_frame()
            && self.font_generation == font_generation
    }

    /// Record that the texture now shows `scene`.
    pub(crate) fn drew(&mut self, scene: &Scene, viewport_size: Size, font_generation: usize) {
        self.frame = scene.frame();
        self.viewport_size = viewport_size;
        self.font_generation = font_generation;
    }
}

/// The device pixels covering `damage`, rounded outwards so every pixel it
/// touches is redrawn, within a `drawable_size` target.
pub(crate) fn damage_scissor(
    damage: Bounds,
    scale_factor: f32,
    drawable_size: Size,
) -> ScissorRect {
    let clamp = |value: f32, max: f32| value.clamp(0.0, max) as u64;
    let x0 = clamp((damage.x() * scale_factor).floor(), drawable_size.width);
    let y0 = clamp((damage.y() * scale_factor).floor(), drawable_size.height);
    let x1 = clamp(
        ((damage.x() + damage.width()) * scale_factor).ceil(),
        drawable_size.width,
    );
    let y1 = clamp(
        ((damage.y() + damage.height()) * scale_factor).ceil(),
        drawable_size.height,
    );
    ScissorRect {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0),
        height: y1.saturating_sub(y0),
    }
}

/// `a` and `b` overlap in.
pub(crate) fn intersect_scissors(a: ScissorRect, b: ScissorRect) -> ScissorRect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    ScissorRect {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0),
        height: y1.saturating_sub(y0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{color::Rgba, geometry::Edges, style::Corners};
    use crate::renderer::Primitive;

    #[test]
    fn retained_damage_requires_the_viewport_and_font_generation_used_to_draw() {
        let mut retained = RetainedFrame::default();
        let mut scene = Scene::new();
        let viewport = Size::new(200.0, 100.0);
        let paint = |scene: &mut Scene, x| {
            scene.insert(Primitive::Quad {
                bounds: Bounds::from_xywh(x, 20.0, 10.0, 10.0),
                background: Rgba::WHITE,
                border_color: Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::ZERO,
            });
        };
        paint(&mut scene, 20.0);
        retained.drew(&scene, viewport, 1);

        scene.clear();
        paint(&mut scene, 21.0);
        assert_eq!(
            retained.damage(true, &scene, viewport, 1),
            Some(Bounds::from_xywh(19.0, 19.0, 13.0, 12.0))
        );
        retained.drew(&scene, viewport, 1);

        scene.clear();
        paint(&mut scene, 22.0);
        assert_eq!(retained.damage(true, &scene, viewport, 2), None);
        retained.drew(&scene, viewport, 2);

        scene.clear();
        paint(&mut scene, 23.0);
        assert_eq!(
            retained.damage(true, &scene, viewport, 2),
            Some(Bounds::from_xywh(21.0, 19.0, 13.0, 12.0))
        );
        retained.drew(&scene, viewport, 2);

        let narrower_viewport = Size::new(100.0, 50.0);
        scene.clear();
        paint(&mut scene, 24.0);
        assert_eq!(retained.damage(true, &scene, narrower_viewport, 2), None);
        retained.drew(&scene, narrower_viewport, 2);

        scene.clear();
        paint(&mut scene, 25.0);
        assert_eq!(
            retained.damage(true, &scene, narrower_viewport, 2),
            Some(Bounds::from_xywh(23.0, 19.0, 13.0, 12.0))
        );
    }
}
