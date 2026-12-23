//! Planning a frame: the scene becomes instance data and a plan of draws.

use super::frame::{ItemKind, Pages};
use super::order::Rect;
use super::path_cache::PathPrimitive;
use super::retained::{damage_scissor, intersect_scissors};
use super::*;
use crate::core::geometry::Bounds;
use crate::elements::fit_bounds;
use crate::renderer::Scene;
use crate::renderer::primitives::Primitive;
use crate::renderer::quad_reach;
use crate::renderer::text::TextRequest;
use crate::{ImageFit, ImageSource};

impl<T> FrameData<T> {
    pub(super) fn clear(&mut self) {
        self.plan.clear();
        self.quads.clear();
        self.kept_quads.clear();
        self.kept_quad_count = 0;
        self.shadows.clear();
        self.glyphs.clear();
        self.images.clear();
        self.path_tiles.truncate(self.arena.tiles);
        self.path_edges.truncate(self.arena.edges);
        self.scissors.clear();
        self.clip_edges.clear();
        self.clip_bounds.clear();
    }

    /// Adds a clip rectangle and returns its index.
    pub(super) fn push_clip(&mut self, scissor: ScissorRect, scale_factor: f32) -> u32 {
        let scissor = match self.damage {
            Some(damage) => intersect_scissors(scissor, damage),
            None => scissor,
        };
        self.scissors.push(scissor);
        let edges = [
            scissor.x as f32,
            scissor.y as f32,
            (scissor.x + scissor.width) as f32,
            (scissor.y + scissor.height) as f32,
        ];
        let frame = self.clip_edges.first().copied().unwrap_or(edges);
        self.clip_bounds
            .push(simple::clip_bounds(edges, frame, scale_factor));
        self.clip_edges.push(edges);
        (self.scissors.len() - 1) as u32
    }

    // Called for every primitive drawn: left to the inliner, whether it is
    // inlined into `push_quad` changed with unrelated code elsewhere in the crate.
    #[inline]
    pub(super) fn push_item(&mut self, kind: ItemKind, clip: u32, rect: Rect, scale_factor: f32) {
        if let Some(rect) = visible_rect(&self.clip_edges, rect, clip, scale_factor) {
            self.plan.push(kind, clip, Some(rect));
        }
    }

    pub(super) fn push_quad(&mut self, mut quad: GpuQuad, clip: u32, scale_factor: f32) {
        let rect = bounds_rect(quad.bounds);
        let start = self.quads.len() as u32;
        // Without branches: most quads are plain and aligned, or most are not.
        let aligned = quad.is_plain() & simple::on_device_pixels(rect, scale_factor);
        quad.gradient_params[2] = f32::from(u8::from(aligned));
        self.quads.push(quad);
        let Some(visible) = visible_rect(&self.clip_edges, rect, clip, scale_factor) else {
            return;
        };
        // The wgpu shader checks the origin and size. Near a pixel edge
        // they can round differently from the rectangle's two ends.
        let aligned_for_both_backends =
            aligned && simple::on_device_pixels(quad.bounds, scale_factor);
        // Most clips cut nothing the scissor does not; in the others a quad
        // the clip leaves whole needs no clip test.
        let inside = self.clip_bounds[clip as usize].is_none() || visible == rect;
        let kind = ItemKind::Sprites {
            kind: KIND_QUAD,
            start,
            count: 1,
            pages: Pages::default(),
            simple: aligned_for_both_backends & inside,
        };
        self.plan.push(kind, clip, Some(visible));
    }
}

/// `rect` cut to clip `clip`, in logical pixels; `None` when nothing is left.
pub(super) fn visible_rect(
    clip_edges: &[[f32; 4]],
    rect: Rect,
    clip: u32,
    scale_factor: f32,
) -> Option<Rect> {
    let edges = clip_edges[clip as usize];
    let visible = [
        rect[0].max(edges[0] / scale_factor),
        rect[1].max(edges[1] / scale_factor),
        rect[2].min(edges[2] / scale_factor),
        rect[3].min(edges[3] / scale_factor),
    ];
    (visible[0] < visible[2] && visible[1] < visible[3]).then_some(visible)
}

/// `[x, y, width, height]` as the rectangle it covers.
pub(super) fn bounds_rect(bounds: [f32; 4]) -> Rect {
    let [x, y, width, height] = bounds;
    [
        x.min(x + width),
        y.min(y + height),
        x.max(x + width),
        y.max(y + height),
    ]
}

pub(super) fn outset(rect: Rect, by: f32) -> Rect {
    [rect[0] - by, rect[1] - by, rect[2] + by, rect[3] + by]
}

pub(super) fn union(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

/// The device pixels `clip` keeps, or the whole drawable without one.
fn scissor_rect(clip: Option<Bounds>, scale_factor: f32, drawable_size: Size) -> ScissorRect {
    let Some(bounds) = clip else {
        return ScissorRect {
            x: 0,
            y: 0,
            width: drawable_size.width as u64,
            height: drawable_size.height as u64,
        };
    };
    if bounds.is_empty() {
        return ScissorRect {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
    }

    // What lies left of or above the drawable is cut off, not moved into it.
    let cut = |start: f32, length: f32| (start.max(0.0), length + start.min(0.0));
    let device = |value: f32| (value * scale_factor).round().max(0.0) as u64;
    let (left, visible_width) = cut(bounds.x(), bounds.width());
    let (top, visible_height) = cut(bounds.y(), bounds.height());
    let (x, y) = (device(left), device(top));
    let (mut width, mut height) = (device(visible_width), device(visible_height));

    let max_w = drawable_size.width as u64;
    let max_h = drawable_size.height as u64;

    if x + width > max_w {
        width = max_w.saturating_sub(x);
    }
    if y + height > max_h {
        height = max_h.saturating_sub(y);
    }

    ScissorRect {
        x,
        y,
        width,
        height,
    }
}

/// Where a walk through a scene's primitives is: what is seen, and the clips.
pub(super) struct Walk {
    pub viewport: Bounds,
    /// In a retained frame, the damage, which is all that is drawn.
    pub redrawn: Option<Bounds>,
    pub scale_factor: f32,
    pub drawable_size: Size,
    pub clip_stack: Vec<Bounds>,
    /// The frame's clip in effect.
    pub clip: u32,
}

impl<T: Clone> FramePlanner<T> {
    /// Turns the scene into instance data and a plan of draws. With `damage`,
    /// only what can touch it, cut to it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_frame(
        &mut self,
        frame: &mut FrameData<T>,
        scene: &Scene,
        viewport_size: Size,
        scale_factor: f32,
        drawable_size: Size,
        damage: Option<Bounds>,
        upload: &impl TextureUpload<Texture = T>,
    ) -> Result<(), RendererError> {
        frame.clear();
        self.path_cache.sync_arena(frame);
        frame.damage = damage.map(|damage| damage_scissor(damage, scale_factor, drawable_size));
        // The damage as the device pixels it covers, which is what gets drawn.
        let redrawn = frame.damage.map(|scissor| {
            Bounds::from_xywh(
                scissor.x as f32 / scale_factor,
                scissor.y as f32 / scale_factor,
                scissor.width as f32 / scale_factor,
                scissor.height as f32 / scale_factor,
            )
        });
        let mut walk = Walk {
            viewport: Bounds::from_xywh(0.0, 0.0, viewport_size.width, viewport_size.height),
            redrawn,
            scale_factor,
            drawable_size,
            clip_stack: Vec::new(),
            clip: 0,
        };
        walk.clip = frame.push_clip(
            scissor_rect(None, scale_factor, drawable_size),
            scale_factor,
        );
        for primitive in scene.primitives() {
            self.build_primitive(frame, primitive, &mut walk, upload)?;
        }

        if !frame.kept_quads.is_empty() {
            frame.plan.place_kept_quads(frame.quads.len() as u32);
        }
        // Text runs are pushed without their extent, which only ordering needs.
        let FrameData {
            plan,
            glyphs,
            clip_edges,
            ..
        } = frame;
        plan.plan(
            viewport_size.width.max(1.0),
            viewport_size.height.max(1.0),
            |kind, clip| {
                let ItemKind::Sprites { start, count, .. } = kind else {
                    return None;
                };
                let rect = glyphs[start as usize..(start + count) as usize]
                    .iter()
                    .map(|glyph| bounds_rect(glyph.bounds))
                    .reduce(union)?;
                visible_rect(clip_edges, rect, clip, scale_factor)
            },
        );
        Ok(())
    }

    /// [`Self::build_primitive`] out of line, for the primitives of a picture.
    #[inline(never)]
    pub(super) fn build_inner_primitive(
        &mut self,
        frame: &mut FrameData<T>,
        primitive: &Primitive,
        walk: &mut Walk,
        upload: &impl TextureUpload<Texture = T>,
    ) -> Result<(), RendererError> {
        self.build_primitive(frame, primitive, walk, upload)
    }

    /// Plans one primitive of the walk through a scene.
    // Inlined into the loop over the scene, which every quad goes through.
    #[inline(always)]
    fn build_primitive(
        &mut self,
        frame: &mut FrameData<T>,
        primitive: &Primitive,
        walk: &mut Walk,
        upload: &impl TextureUpload<Texture = T>,
    ) -> Result<(), RendererError> {
        // Nothing a primitive outside the current clip draws can be seen,
        // nor, in a retained frame, anything outside the damage.
        let visible = walk.clip_stack.last().copied().unwrap_or(walk.viewport);
        let visible = match walk.redrawn {
            Some(redrawn) => visible.intersection(&redrawn),
            None => Some(visible),
        };
        // A path is found among the kept ones before its reach is measured, and
        // a quad, the most common primitive, is tested where it is built.
        let culled = !matches!(
            primitive,
            Primitive::PushClip { .. }
                | Primitive::PopClip
                | Primitive::Path { .. }
                | Primitive::Quad { .. }
        );
        if culled && !visible.is_some_and(|visible| primitive.may_touch(&visible)) {
            return Ok(());
        }
        match primitive {
            Primitive::Shadow {
                bounds,
                corner_radii,
                blur_radius,
                color,
            } => {
                let shadow =
                    GpuShadow::from_primitive(*bounds, *corner_radii, *blur_radius, *color);
                // As far as the shader's blur margin reaches, and half a
                // pixel more for rounding.
                let margin = 3.0 * (blur_radius.max(0.0) * 0.5) + 1.5;
                let kind = ItemKind::Sprites {
                    kind: KIND_SHADOW,
                    start: frame.shadows.len() as u32,
                    count: 1,
                    pages: Pages::default(),
                    simple: false,
                };
                frame.shadows.push(shadow);
                let rect = outset(bounds_rect(shadow.bounds), margin);
                frame.push_item(kind, walk.clip, rect, walk.scale_factor);
            }
            Primitive::Quad {
                bounds,
                background,
                border_color,
                border_widths,
                corner_radii,
            } => {
                if !visible.is_some_and(|visible| quad_reach(*bounds).intersects(&visible)) {
                    return Ok(());
                }
                let quad = GpuQuad::solid(
                    *bounds,
                    *background,
                    *border_color,
                    *border_widths,
                    *corner_radii,
                );
                frame.push_quad(quad, walk.clip, walk.scale_factor);
            }
            Primitive::LinearGradient {
                bounds,
                start,
                end,
                angle,
                border_color,
                border_widths,
                corner_radii,
            } => {
                let quad = GpuQuad::linear_gradient(
                    *bounds,
                    *start,
                    *end,
                    angle.to_radians(),
                    *border_color,
                    *border_widths,
                    *corner_radii,
                );
                frame.push_quad(quad, walk.clip, walk.scale_factor);
            }
            Primitive::RadialGradient {
                bounds,
                inner,
                outer,
                border_color,
                border_widths,
                corner_radii,
            } => {
                let quad = GpuQuad::radial_gradient(
                    *bounds,
                    *inner,
                    *outer,
                    *border_color,
                    *border_widths,
                    *corner_radii,
                );
                frame.push_quad(quad, walk.clip, walk.scale_factor);
            }
            Primitive::Image {
                bounds,
                source,
                fit,
                corner_radii,
                opacity,
            } => {
                self.build_image(
                    frame,
                    bounds,
                    source,
                    *fit,
                    *corner_radii,
                    *opacity,
                    walk.clip,
                    walk.clip_stack.last().copied(),
                    walk.scale_factor,
                    walk.drawable_size,
                    upload,
                )?;
            }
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
            } => {
                self.build_text(
                    frame,
                    bounds,
                    *color,
                    TextRequest::new(
                        content,
                        *font_size,
                        *font_weight,
                        font_family.as_deref(),
                        *line_height,
                    )
                    .with_direction(*direction)
                    .with_font_features(font_features.as_slice()),
                    *align,
                    walk.clip,
                    walk.scale_factor,
                )?;
            }
            Primitive::Glyph {
                glyph,
                origin,
                font_size,
                color,
            } => {
                self.build_glyph(
                    frame,
                    glyph,
                    *origin,
                    *font_size,
                    *color,
                    walk.clip,
                    walk.scale_factor,
                )?;
            }
            Primitive::Path {
                vertices,
                offset,
                color,
                stroke_width,
            } => {
                let path = PathPrimitive {
                    vertices,
                    offset: *offset,
                    color: *color,
                    stroke_width: *stroke_width,
                };
                self.build_path_primitive(frame, path, visible, walk.clip, walk.scale_factor)?;
            }
            Primitive::Picture { picture, offset } => {
                self.build_picture(frame, picture, *offset, walk, upload)?;
            }
            Primitive::PushClip { bounds, .. } => {
                let new_clip = if let Some(prev) = walk.clip_stack.last() {
                    prev.intersection(bounds)
                        .unwrap_or(Bounds::from_xywh(0.0, 0.0, 0.0, 0.0))
                } else {
                    *bounds
                };
                walk.clip_stack.push(new_clip);
                walk.clip = frame.push_clip(
                    scissor_rect(
                        walk.clip_stack.last().copied(),
                        walk.scale_factor,
                        walk.drawable_size,
                    ),
                    walk.scale_factor,
                );
            }
            Primitive::PopClip => {
                walk.clip_stack.pop();
                walk.clip = frame.push_clip(
                    scissor_rect(
                        walk.clip_stack.last().copied(),
                        walk.scale_factor,
                        walk.drawable_size,
                    ),
                    walk.scale_factor,
                );
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn build_image(
        &mut self,
        frame: &mut FrameData<T>,
        bounds: &Bounds,
        source: &ImageSource,
        fit: ImageFit,
        corner_radii: crate::core::style::Corners,
        opacity: f32,
        clip: u32,
        current_clip: Option<Bounds>,
        scale_factor: f32,
        drawable_size: Size,
        upload: &impl TextureUpload<Texture = T>,
    ) -> Result<(), RendererError> {
        if let ImageSource::Texture(id) = source {
            let Some(texture) = self.textures.get(*id).cloned() else {
                log::warn!("missing external texture {id}; rendering broken-image fallback");
                self.push_broken_image_fallback(
                    frame,
                    *bounds,
                    corner_radii,
                    opacity,
                    clip,
                    scale_factor,
                );
                return Ok(());
            };
            let instance = GpuImage::new(*bounds, corner_radii, [1.0, 1.0, 1.0, 1.0], opacity);
            let rect = bounds_rect(instance.bounds);
            frame.images.push(ImageDraw {
                texture,
                instance,
                clip,
            });
            let kind = ItemKind::Image((frame.images.len() - 1) as u32);
            frame.push_item(kind, clip, rect, scale_factor);
            return Ok(());
        }

        let entry = match self.image_cache.resolve(source) {
            Ok(entry) => entry,
            Err(err) if err.is_pressure() => return Err(err.into()),
            Err(err) => {
                log::warn!("failed to resolve image source ({err}); rendering broken-image fallback");
                self.push_broken_image_fallback(
                    frame,
                    *bounds,
                    corner_radii,
                    opacity,
                    clip,
                    scale_factor,
                );
                return Ok(());
            }
        };

        let texture =
            self.textures
                .ensure(entry.handle.id.as_u32(), entry.size, &entry.pixels, upload)?;

        let dest_bounds = fit_bounds(*bounds, entry.size, fit);

        // Clip to container for cover/contain
        let container_clip = if let Some(prev) = current_clip {
            prev.intersection(bounds)
                .unwrap_or(Bounds::from_xywh(0.0, 0.0, 0.0, 0.0))
        } else {
            *bounds
        };
        let image_clip = frame.push_clip(
            scissor_rect(Some(container_clip), scale_factor, drawable_size),
            scale_factor,
        );

        let instance = GpuImage::new(dest_bounds, corner_radii, [1.0, 1.0, 1.0, 1.0], opacity);
        let rect = bounds_rect(instance.bounds);
        frame.images.push(ImageDraw {
            texture,
            instance,
            clip: image_clip,
        });
        let kind = ItemKind::Image((frame.images.len() - 1) as u32);
        frame.push_item(kind, image_clip, rect, scale_factor);
        Ok(())
    }

    fn push_broken_image_fallback(
        &self,
        frame: &mut FrameData<T>,
        bounds: Bounds,
        corner_radii: crate::core::style::Corners,
        opacity: f32,
        clip: u32,
        scale_factor: f32,
    ) {
        let alpha = opacity.clamp(0.0, 1.0);
        let quad = GpuQuad::solid(
            bounds,
            crate::core::color::Rgba::new(0.996, 0.886, 0.886, alpha),
            crate::core::color::Rgba::new(0.725, 0.110, 0.110, alpha),
            crate::core::geometry::Edges::all(1.0),
            corner_radii,
        );
        frame.push_quad(quad, clip, scale_factor);
    }

    #[allow(clippy::too_many_arguments)]
    // Inlined into each walk, as before pictures planned their primitives too.
    #[inline(always)]
    pub(super) fn build_text(
        &mut self,
        frame: &mut FrameData<T>,
        bounds: &Bounds,
        color: crate::core::color::Rgba,
        request: TextRequest<'_>,
        align: crate::elements::text::TextAlign,
        clip: u32,
        scale_factor: f32,
    ) -> Result<(), RendererError> {
        let text_error =
            |err| RendererError::render_failed(format!("text rendering failed: {:?}", err));
        let font_size = request.font_size;
        let shaped = match self.text_cache.shape(request) {
            Ok(Some(shaped)) => shaped,
            Ok(None) => return Ok(()),
            Err(err) => return Err(text_error(err)),
        };

        let ink = shaped.metrics.ink_bounds;
        let mut x = bounds.x();
        match align {
            crate::elements::text::TextAlign::Left => {}
            crate::elements::text::TextAlign::Center => {
                x += (bounds.width() - ink.width()) * 0.5;
            }
            crate::elements::text::TextAlign::Right => {
                x += bounds.width() - ink.width();
            }
        }
        // Center the primary font's ascent and descent rather than the ink, so
        // every line of a wrapped paragraph lands on the same baseline.
        let font_height = shaped.ascent - shaped.descent;
        let line_top = bounds.y() + (bounds.height() - font_height) * 0.5;

        // Glyph x positions are relative to the ink box; baselines to the line top.
        let origin_x = x - ink.x();
        let origin_y = line_top;
        let device_font_size = font_size * scale_factor;
        let color = color.to_array();

        // Glyphs of one kind on one atlas page form one item; a color glyph, or
        // a glyph on another page, starts the next, ordered after it where they
        // overlap.
        // A run is simple when its glyphs are coverage glyphs inside the clip.
        let mut run: Option<(bool, u32, u32)> = None;
        // The flipped extent of the open run's glyphs.
        let unbounded = [f32::INFINITY; 4];
        let mut extent = unbounded;
        let bounds = frame.clip_bounds[clip as usize];
        let flush = |frame: &mut FrameData<T>, run: Option<(bool, u32, u32)>, extent: Rect| {
            if let Some((color, page, start)) = run {
                let (kind, pages) = if color {
                    (KIND_COLOR_GLYPH, Pages::color(page))
                } else {
                    (KIND_GLYPH, Pages::coverage(page))
                };
                let kind = ItemKind::Sprites {
                    kind,
                    start,
                    count: frame.glyphs.len() as u32 - start,
                    pages,
                    simple: !color && bounds.is_none_or(|bounds| simple::inside(&bounds, extent)),
                };
                frame.plan.push(kind, clip, None);
            }
        };

        let sprites = self
            .text_cache
            .sprites(&shaped, origin_x, device_font_size, scale_factor)
            .map_err(text_error)?;
        for sprite in sprites {
            let pen_y = ((origin_y + sprite.baseline_y) * scale_factor).round();
            let gpu = GpuGlyph {
                bounds: [
                    sprite.x,
                    (pen_y + sprite.top as f32) / scale_factor,
                    sprite.width,
                    sprite.height,
                ],
                uv: sprite.uv,
                color,
            };
            let key = (sprite.color, sprite.page);
            if run.is_none_or(|(color, open, _)| (color, open) != key) {
                flush(frame, run, extent);
                run = Some((key.0, key.1, frame.glyphs.len() as u32));
                extent = unbounded;
            }
            if bounds.is_some() {
                extent = simple::extend(extent, simple::flipped(bounds_rect(gpu.bounds)));
            }
            frame.glyphs.push(gpu);
        }
        flush(frame, run, extent);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edges(clip: Bounds) -> [u64; 4] {
        let rect = scissor_rect(Some(clip), 2.0, Size::new(200.0, 100.0));
        [rect.x, rect.y, rect.x + rect.width, rect.y + rect.height]
    }

    #[test]
    fn a_clip_past_the_left_or_top_ends_where_its_bounds_do() {
        let clip = Bounds::from_xywh;
        assert_eq!(edges(clip(-10.0, -5.0, 30.0, 25.0)), [0, 0, 40, 40]);
        assert_eq!(edges(clip(-30.0, 5.0, 20.0, 10.0))[2], 0, "all of it past");
        assert_eq!(edges(clip(10.0, 5.0, 30.0, 25.0)), [20, 10, 80, 60]);
        assert_eq!(edges(clip(90.0, 40.0, 30.0, 25.0)), [180, 80, 200, 100]);
    }
}
