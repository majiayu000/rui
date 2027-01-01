//! Planning a frame: the scene becomes instance data and a plan of draws.

use super::frame::{ItemKind, Pages};
use super::order::{Rect, outset, overlaps, union};
use super::path_cache::{Ahead, PathPrimitive};
use super::retained::{damage_scissor, intersect_scissors};
use super::*;
use crate::core::geometry::Bounds;
use crate::elements::fit_bounds;
use crate::renderer::Scene;
use crate::renderer::primitives::{Primitive, Reach};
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
        self.clip_stack.clear();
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
        self.clip_bounds.push(simple::clip_bounds(
            edges,
            frame,
            [scale_factor, self.vertical_scale],
        ));
        self.clip_edges.push(edges);
        (self.scissors.len() - 1) as u32
    }

    // Called for every primitive drawn: left to the inliner, whether it is
    // inlined into `push_quad` changed with unrelated code elsewhere in the crate.
    #[inline]
    pub(super) fn push_item(&mut self, kind: ItemKind, clip: u32, rect: Rect, scale_factor: f32) {
        if let Some(rect) = visible_rect(
            &self.clip_edges,
            rect,
            clip,
            [scale_factor, self.vertical_scale],
        ) {
            self.plan.push(kind, clip, Some(rect));
        }
    }

    pub(super) fn push_quad(&mut self, mut quad: GpuQuad, clip: u32, scale_factor: f32) {
        let scale = [scale_factor, self.vertical_scale];
        let rect = bounds_rect(quad.bounds);
        let start = self.quads.len() as u32;
        // Without branches: most quads are plain and aligned, or most are not.
        let aligned = quad.is_plain() & simple::on_device_pixels(rect, scale);
        quad.gradient_params[2] = f32::from(u8::from(aligned));
        self.quads.push(quad);
        let Some(visible) = visible_rect(&self.clip_edges, rect, clip, scale) else {
            return;
        };
        // The wgpu shader checks the origin and size. Near a pixel edge
        // they can round differently from the rectangle's two ends.
        let aligned_for_both_backends = aligned && simple::on_device_pixels(quad.bounds, scale);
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
    [sx, sy]: [f32; 2],
) -> Option<Rect> {
    let edges = clip_edges[clip as usize];
    let visible = [
        rect[0].max(edges[0] / sx),
        rect[1].max(edges[1] / sy),
        rect[2].min(edges[2] / sx),
        rect[3].min(edges[3] / sy),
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

/// The device pixels `clip` keeps, or the whole drawable without one.
fn scissor_rect(clip: Option<Bounds>, [sx, sy]: [f32; 2], drawable_size: Size) -> ScissorRect {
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
    let device = |value: f32, scale: f32| (value * scale).round().max(0.0) as u64;
    let (left, visible_width) = cut(bounds.x(), bounds.width());
    let (top, visible_height) = cut(bounds.y(), bounds.height());
    let (x, y) = (device(left, sx), device(top, sy));
    let remaining_width = (drawable_size.width as u64).saturating_sub(x);
    let remaining_height = (drawable_size.height as u64).saturating_sub(y);

    ScissorRect {
        x,
        y,
        width: device(visible_width, sx).min(remaining_width),
        height: device(visible_height, sy).min(remaining_height),
    }
}

/// A full redraw can clear the attachment and reuse planned pictures.
/// Include both rounded projections when choosing the rows to clear.
fn partial_damage(
    damage: Bounds,
    viewport: Bounds,
    scale_factor: f32,
    drawable_size: Size,
) -> Option<ScissorRect> {
    let mut rect = damage_scissor(damage, scale_factor, drawable_size);
    if !damage.is_empty() && rect.height < drawable_size.height as u64 && viewport.height() > 0. {
        let vertical = drawable_size.height / viewport.height();
        if vertical != scale_factor {
            let vertices = damage_scissor(damage, vertical, drawable_size);
            let bottom = (rect.y + rect.height).max(vertices.y + vertices.height);
            rect.y = rect.y.min(vertices.y);
            rect.height = bottom - rect.y;
        }
    }
    let full_pixels = rect.x == 0
        && rect.y == 0
        && Size::new(rect.width as f32, rect.height as f32) == drawable_size;
    let full =
        !damage.is_empty() && !drawable_size.is_empty() && (damage == viewport || full_pixels);
    (!full).then_some(rect)
}

/// Where a walk through a scene's primitives is: what is seen, and the clips.
pub(super) struct Walk {
    pub viewport: Bounds,
    /// What the current clip and damage leave visible to the planner.
    pub visible: Option<Bounds>,
    /// Pictures and images can introduce a separately rounded clip.
    nested: Option<Bounds>,
    pub scale_factor: f32,
    pub drawable_size: Size,
    clip_vertical_scale: f32,
    pub clip_stack: Vec<Bounds>,
    /// The frame's clip in effect.
    pub clip: u32,
}

impl Walk {
    fn set_clip<T>(&mut self, frame: &mut FrameData<T>) {
        let bounds = self.clip_stack.last().copied();
        let sx = self.scale_factor;
        let sy = frame.vertical_scale;
        let clip = scissor_rect(bounds, [sx, self.clip_vertical_scale], self.drawable_size);
        self.clip = frame.push_clip(clip, sx);
        // A child clip recomputes its size from the intersected endpoints.
        // That can round up to a pixel even when the parent's size did not.
        let bounds = bounds.unwrap_or(self.viewport);
        if bounds.intersection(&self.viewport).is_none() {
            self.visible = None;
            self.nested = None;
            return;
        }
        let visible_at = |sy: f32| match frame.damage {
            None => Some(bounds),
            Some(d) if d.width == 0 || d.height == 0 => None,
            Some(d) => {
                // Rounding a clip's origin and size separately can extend
                // its right or bottom by one pixel, even past its parent.
                // Keep the logical test a full redraw would apply.
                let overlap = |extra: f32| {
                    bounds.intersection(&Bounds::from_xywh(
                        (d.x as f32 - extra) / sx,
                        (d.y as f32 - extra) / sy,
                        (d.width as f32 + extra) / sx,
                        (d.height as f32 + extra) / sy,
                    ))
                };
                overlap(0.).or_else(|| overlap(1.))
            }
        };
        let visible = visible_at(sy);
        // A fitted image can extend past its container, even inside a picture.
        // Test both the vertex and clip projections before rejecting it.
        self.nested = if frame.damage.is_none() || self.clip_vertical_scale == sy {
            visible
        } else {
            match (visible, visible_at(self.clip_vertical_scale)) {
                (Some(a), Some(b)) => Some(a.union(&b)),
                (a, b) => a.or(b),
            }
        };
        let scissor = frame.scissors[self.clip as usize];
        self.visible = visible.filter(|_| scissor.width != 0 && scissor.height != 0);
    }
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
        let viewport = Bounds::from_xywh(0.0, 0.0, viewport_size.width, viewport_size.height);
        frame.damage =
            damage.and_then(|d| partial_damage(d, viewport, scale_factor, drawable_size));
        let vertical = drawable_size.height / viewport_size.height;
        frame.vertical_scale = vertical;
        // Keep the same half-pixel rounding on both axes when that scale
        // produces both extents. Otherwise a full-height clip can miss rows.
        let clip_vertical_scale =
            if (viewport_size.height * scale_factor).round() == drawable_size.height {
                scale_factor
            } else {
                vertical
            };
        let mut walk = Walk {
            viewport,
            visible: None,
            nested: None,
            scale_factor,
            drawable_size,
            clip_vertical_scale,
            clip_stack: std::mem::take(&mut frame.clip_stack),
            clip: 0,
        };
        walk.set_clip(frame);
        let mut rest = scene.primitives().iter();
        while let Some(primitive) = rest.next() {
            if self.build_primitive(frame, primitive, &mut walk, upload)? {
                let ahead = self.build_ahead(frame, rest.as_slice(), &mut walk, upload)?;
                rest = ahead.iter();
            }
        }
        frame.clip_stack = walk.clip_stack;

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
                visible_rect(clip_edges, rect, clip, [scale_factor, vertical])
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
            .map(|_| ())
    }

    /// Plans one primitive of the walk through a scene. Returns whether it had a
    /// path not kept from earlier; known to be false for other kinds, so that the
    /// loop asks nothing more after each quad.
    // Inlined into the loop over the scene, which every quad goes through.
    #[inline(always)]
    fn build_primitive(
        &mut self,
        frame: &mut FrameData<T>,
        primitive: &Primitive,
        walk: &mut Walk,
        upload: &impl TextureUpload<Texture = T>,
    ) -> Result<bool, RendererError> {
        let visible = match primitive {
            Primitive::Picture { .. }
            | Primitive::Image {
                fit: ImageFit::Cover | ImageFit::None,
                ..
            } => walk.nested,
            // Other fits stay inside their container. Its independent
            // rounding still matters if the outer scissor missed the edge.
            Primitive::Image { .. } => walk.visible.or(walk.nested),
            _ => walk.visible,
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
            if !matches!(primitive, Primitive::Picture { .. })
                || visible.is_none()
                || walk.clip_stack.is_empty()
            {
                return Ok(false);
            }
            // Paths test device pixels. A clip inside the picture can
            // round its origin and size up separately, extending the
            // parent's right or bottom edge by one pixel.
            let Reach::Within(b) = primitive.reach() else {
                return Ok(false);
            };
            let sx = walk.scale_factor;
            let sy = frame.vertical_scale;
            let reach = [b.x() * sx, b.y() * sy, b.max_x() * sx, b.max_y() * sy];
            let [x, y, right, bottom] = frame.clip_edges[walk.clip as usize];
            if !overlaps(reach, [x, y, right + 1., bottom + 1.]) {
                return Ok(false);
            }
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
                    return Ok(false);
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
                    [walk.scale_factor, walk.clip_vertical_scale],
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
                let scale = [walk.scale_factor, frame.vertical_scale];
                self.build_path_primitive(frame, path, Ahead::Nothing, visible, walk.clip, scale)?;
                return Ok(self.path_ahead.missed);
            }
            Primitive::Picture { picture, offset } => {
                self.build_picture(frame, picture, *offset, walk, upload)?;
                return Ok(self.path_ahead.missed);
            }
            Primitive::PushClip { bounds, .. } => {
                let new_clip = if let Some(prev) = walk.clip_stack.last() {
                    prev.intersection(bounds)
                        .unwrap_or(Bounds::from_xywh(0.0, 0.0, 0.0, 0.0))
                } else {
                    *bounds
                };
                walk.clip_stack.push(new_clip);
                walk.set_clip(frame);
            }
            Primitive::PopClip => {
                walk.clip_stack.pop();
                walk.set_clip(frame);
            }
        }
        Ok(false)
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
        clip_scale: [f32; 2],
        drawable_size: Size,
        upload: &impl TextureUpload<Texture = T>,
    ) -> Result<(), RendererError> {
        let scale_factor = clip_scale[0];
        let empty = |s: ScissorRect| s.width == 0 || s.height == 0;
        let outer_empty = empty(frame.scissors[clip as usize]);
        if let ImageSource::Texture(id) = source {
            if outer_empty {
                return Ok(());
            }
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

        let container = current_clip.map_or(*bounds, |outer| {
            outer.intersection(bounds).unwrap_or_default()
        });
        let image_clip = frame.push_clip(
            scissor_rect(Some(container), clip_scale, drawable_size),
            scale_factor,
        );
        // A broken image uses the outer clip. Skip loading only if neither can draw.
        if outer_empty && empty(frame.scissors[image_clip as usize]) {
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
        // Stop recording this picture so the next frame retries the image.
        frame.recording = false;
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
mod tests;
