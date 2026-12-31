//! Encoding a planned frame into render passes.

use super::*;
use objc2::Message;

/// A window-sized first sprite can supply the attachment's initial color.
fn opaque_base(frame: &FrameData<Retained<Texture>>, viewport: Size) -> Option<MTLClearColor> {
    let &Draw::Sprites { start: 0, .. } = frame.plan.draws.first()? else {
        return None;
    };
    let first = frame.plan.refs.first()?;
    if first.clip != 0 || first.index >> 29 != 0 {
        return None;
    }
    let mut index = first.index as usize;
    let quad = frame.quad_parts().find_map(|part| {
        if index < part.len() {
            return part.get(index);
        }
        index -= part.len();
        None
    })?;
    let [x, y, width, height] = quad.bounds;
    let [red, green, blue, alpha] = quad.background;
    if !quad.is_plain()
        || quad.gradient_params[2] < 0.5
        || alpha != 1.0
        || !(x <= 0.0 && y <= 0.0 && x + width >= viewport.width && y + height >= viewport.height)
    {
        return None;
    }
    let linear = |channel: f32| {
        let c = channel.clamp(0.0, 1.0) as f64;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    Some(MTLClearColor {
        red: linear(red),
        green: linear(green),
        blue: linear(blue),
        alpha: 1.0,
    })
}

impl MetalRenderer {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_frame(
        &mut self,
        frame: &mut FrameData<Retained<Texture>>,
        texture: &Texture,
        drawable_size: Size,
        viewport_size: Size,
        present_drawable: Option<&Drawable>,
        wait_until_completed: bool,
        retained: Option<&RetainedCopy<'_>>,
    ) -> Result<(), RendererError> {
        // Glyphs placed while building are copied into their pages before any
        // draw samples them.

        let command_buffer = self.command_queue.commandBuffer().ok_or_else(|| {
            RendererError::render_failed("Metal could not create a command buffer")
        })?;
        let command_buffer = &*command_buffer;
        let epoch = self.planner.text_cache.epoch();
        let (cleared, uploads) = (
            self.planner.text_cache.take_cleared_pages(),
            self.planner.text_cache.take_uploads(),
        );
        let staging = self.glyph_pages.sync(
            &self.device,
            epoch,
            self.planner.text_cache.atlas(),
            cleared,
            uploads,
            command_buffer,
            &mut self.instances,
        );
        let (cleared, uploads) = (
            self.planner.text_cache.take_cleared_color_pages(),
            self.planner.text_cache.take_color_uploads(),
        );
        let color_staging = self.color_pages.sync(
            &self.device,
            epoch,
            self.planner.text_cache.color_atlas(),
            cleared,
            uploads,
            command_buffer,
            &mut self.instances,
        );

        let render_pass_desc = MTLRenderPassDescriptor::new();
        // Only the drawn extent: a kept offscreen texture may be larger, and
        // every tile of the pass is cleared and stored.
        render_pass_desc.setRenderTargetWidth(drawable_size.width as usize);
        render_pass_desc.setRenderTargetHeight(drawable_size.height as usize);
        // SAFETY: attachment 0 is within the attachments Metal supports.
        let color_attachment = unsafe {
            render_pass_desc
                .colorAttachments()
                .objectAtIndexedSubscript(0)
        };
        color_attachment.setTexture(Some(texture));
        color_attachment.setStoreAction(MTLStoreAction::Store);
        // The clear color is linear; this is 0.1 in sRGB, as before.
        let clear = clear_linear();
        // A retained frame keeps what the target shows outside the damage.
        let damage = frame.damage;
        let base = if damage.is_none() {
            opaque_base(frame, viewport_size)
        } else {
            None
        };
        if damage.is_some() {
            color_attachment.setLoadAction(MTLLoadAction::Load);
        } else {
            color_attachment.setLoadAction(MTLLoadAction::Clear);
            color_attachment.setClearColor(base.unwrap_or(MTLClearColor {
                red: clear,
                green: clear,
                blue: clear,
                alpha: 1.0,
            }));
        }

        let encoder = command_buffer
            .renderCommandEncoderWithDescriptor(&render_pass_desc)
            .ok_or_else(|| RendererError::render_failed("Metal could not begin a render pass"))?;
        let encoder = &*encoder;
        // Clip space maps onto the drawn extent, which a kept texture may exceed.
        encoder.setViewport(MTLViewport {
            originX: 0.0,
            originY: 0.0,
            width: f64::from(drawable_size.width),
            height: f64::from(drawable_size.height),
            znear: 0.0,
            zfar: 1.0,
        });

        let uniforms = Uniforms {
            viewport_size: [viewport_size.width, viewport_size.height],
            drawable_size: [drawable_size.width, drawable_size.height],
        };
        let full = MTLScissorRect::from(frame.scissors[0]);
        encoder.setScissorRect(full);
        self.frame_stats.redrawn_pixels = (full.width * full.height) as u64;
        if damage.is_some() && full.width > 0 && full.height > 0 {
            // The damage starts as a cleared target would.
            encoder.setRenderPipelineState(&self.retained_pipelines.clear);
            let color = [clear as f32, clear as f32, clear as f32, 1.0f32];
            // SAFETY: Metal copies the color's bytes; the clear shader reads a
            // float4 at buffer 0 and draws one triangle.
            unsafe {
                encoder.setFragmentBytes_length_atIndex(
                    std::ptr::NonNull::from(&color).cast(),
                    std::mem::size_of_val(&color),
                    0,
                );
                encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
            }
            self.count_draw(1);
        }
        // All instance data of the frame goes in one buffer from the pool.
        let mut layout = BufferLayout::default();
        // The kept tiles stay put even when a label or a quad is added.
        let paths_at = layout.reserve(&frame.path_tiles);
        assert_eq!(paths_at, 0);
        let refs_at = layout.reserve(&frame.plan.refs);
        let sprite_data = [
            (
                2,
                layout.reserve_count::<crate::renderer::primitives::GpuQuad>(frame.quad_count()),
            ),
            (3, layout.reserve(&frame.shadows)),
            (4, layout.reserve(&frame.glyphs)),
            (5, layout.reserve(&frame.clip_edges)),
        ];
        let first_edge = layout.reserve(&frame.path_edges);
        let mut entry = self.instances.acquire(&self.device, layout.bytes());
        let edges_at = entry.write_paths(frame, first_edge);
        let instances = &entry.buffer;
        write_slice(instances, refs_at, &frame.plan.refs);
        let mut at = sprite_data[0].1;
        for quads in frame.quad_parts() {
            write_slice(instances, at, quads);
            at += std::mem::size_of_val(quads);
        }
        write_slice(instances, sprite_data[1].1, &frame.shadows);
        write_slice(instances, sprite_data[2].1, &frame.glyphs);
        write_slice(instances, sprite_data[3].1, &frame.clip_edges);
        // SAFETY: the packed layout and write_paths place each bound
        // slice inside this buffer, at a Metal-aligned offset.
        let bind = |stage_vertex: bool, index: usize, offset: usize| unsafe {
            if stage_vertex {
                encoder.setVertexBuffer_offset_atIndex(Some(instances), offset, index);
            } else {
                encoder.setFragmentBuffer_offset_atIndex(Some(instances), offset, index);
            }
        };
        // Fragments read quads, shadows and clips by the index their vertices pass.
        for (index, offset) in sprite_data {
            bind(true, index, offset);
            bind(false, index, offset);
        }
        bind(true, 6, paths_at);
        bind(false, 0, edges_at);
        bind(false, 1, paths_at);

        // Images and sprites share these bindings for the whole pass. The
        // opaque base, if any, was already drawn by the attachment clear.
        if !frame.images.is_empty() || frame.plan.refs.len() > usize::from(base.is_some()) {
            bind_vertex_value(encoder, 1, &uniforms);
            // SAFETY: both pipelines sample with sampler 0.
            unsafe { encoder.setFragmentSamplerState_atIndex(Some(&self.sampler), 0) };
        }

        #[derive(PartialEq)]
        enum Pipeline {
            Unset,
            Sprites { simple: bool, paths: bool },
            Image,
        }
        let mut pipeline = Pipeline::Unset;
        let mut scissor = 0;
        for &draw in &frame.plan.draws {
            match draw {
                Draw::Sprites {
                    pages,
                    start,
                    count,
                    simple,
                } => {
                    let skip = u32::from(base.is_some() && start == 0);
                    let start = start + skip;
                    let count = count - skip;
                    if count == 0 {
                        continue;
                    }
                    // Buffer 0 switches between sprite references and image instances.
                    if !matches!(pipeline, Pipeline::Sprites { .. }) {
                        bind(true, 0, refs_at);
                    }
                    let paths = !simple && frame.plan.only_paths(start, count);
                    let needed = Pipeline::Sprites { simple, paths };
                    if pipeline != needed {
                        encoder.setRenderPipelineState(if simple {
                            &self.simple_pipeline
                        } else if paths {
                            &self.path_pipeline
                        } else {
                            &self.sprite_pipeline
                        });
                        pipeline = needed;
                    }
                    if scissor != 0 {
                        encoder.setScissorRect(full);
                        scissor = 0;
                    }
                    let page_texture = match pages.coverage {
                        Some(page) => self.glyph_pages.page(page as usize).ok_or_else(|| {
                            RendererResourceError::missing(RendererResourceKind::Glyph, page)
                        })?,
                        None => &self.empty_page,
                    };
                    let color_texture = match pages.color {
                        Some(page) => self.color_pages.page(page as usize).ok_or_else(|| {
                            RendererResourceError::missing(RendererResourceKind::Glyph, page)
                        })?,
                        None => &self.empty_color_page,
                    };
                    // SAFETY: the sprite shaders sample these two textures, and
                    // the instances drawn lie within the buffers bound above.
                    unsafe {
                        encoder.setFragmentTexture_atIndex(Some(page_texture), 0);
                        encoder.setFragmentTexture_atIndex(Some(color_texture), 1);
                        encoder.drawPrimitives_vertexStart_vertexCount_instanceCount_baseInstance(
                            MTLPrimitiveType::TriangleStrip,
                            0,
                            4,
                            count as usize,
                            start as usize,
                        );
                    }
                    self.count_draw(count as usize);
                }
                Draw::Image(index) => {
                    let image = &frame.images[index as usize];
                    if scissor != image.clip {
                        encoder.setScissorRect(frame.scissors[image.clip as usize].into());
                        scissor = image.clip;
                    }
                    if pipeline != Pipeline::Image {
                        encoder.setRenderPipelineState(&self.image_pipeline);
                        pipeline = Pipeline::Image;
                    }
                    bind_vertex_value(encoder, 0, &image.instance);
                    // SAFETY: the image shader samples texture 0 with sampler 0
                    // and draws one quad from the instance bound at 0.
                    unsafe {
                        encoder.setFragmentTexture_atIndex(Some(&image.texture), 0);
                        encoder.drawPrimitives_vertexStart_vertexCount_instanceCount(
                            MTLPrimitiveType::Triangle,
                            0,
                            6,
                            1,
                        );
                    }
                    self.count_draw(1);
                }
            }
        }

        encoder.endEncoding();
        if let Some(retained) = retained {
            // A render pass, not a blit: see `retained`.
            let copy_pass = MTLRenderPassDescriptor::new();
            // SAFETY: attachment 0 is within the attachments Metal supports.
            let attachment = unsafe { copy_pass.colorAttachments().objectAtIndexedSubscript(0) };
            attachment.setTexture(Some(retained.copy_to));
            attachment.setLoadAction(MTLLoadAction::DontCare);
            attachment.setStoreAction(MTLStoreAction::Store);
            let copy = command_buffer
                .renderCommandEncoderWithDescriptor(&copy_pass)
                .ok_or_else(|| {
                    RendererError::render_failed("Metal could not begin the copy pass")
                })?;
            // Only the frame's extent: `copy_to` may be a larger kept texture.
            copy.setViewport(MTLViewport {
                originX: 0.0,
                originY: 0.0,
                width: f64::from(drawable_size.width),
                height: f64::from(drawable_size.height),
                znear: 0.0,
                zfar: 1.0,
            });
            // The whole frame, not clip 0, which a retained frame cuts to its damage.
            copy.setScissorRect(MTLScissorRect {
                x: 0,
                y: 0,
                width: drawable_size.width as usize,
                height: drawable_size.height as usize,
            });
            copy.setRenderPipelineState(&self.retained_pipelines.copy);
            // SAFETY: the copy shader reads texture 0 and draws one triangle.
            unsafe {
                copy.setFragmentTexture_atIndex(Some(texture), 0);
                copy.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
            }
            copy.endEncoding();
        }
        command_buffer.commit();
        // A layer that presents with its transaction needs the drawable presented
        // after its commands are scheduled; any other layer accepts the same.
        if let Some(drawable) = present_drawable {
            let waited_at = self.profiling.then(std::time::Instant::now);
            command_buffer.waitUntilScheduled();
            self.scheduled_wait = waited_at.map(|waited_at| waited_at.elapsed());
            drawable.present();
        }
        self.instances.retire(command_buffer, entry);
        for staging in [staging, color_staging].into_iter().flatten() {
            self.instances.retire(command_buffer, staging);
        }
        self.frames_in_flight
            .push((self.planner.text_cache.frame(), command_buffer.retain()));
        if wait_until_completed {
            command_buffer.waitUntilCompleted();
            if command_buffer.status() == MTLCommandBufferStatus::Error {
                return Err(RendererError::render_failed(
                    "metal command buffer failed during offscreen capture",
                ));
            }
            self.gpu_time = Some(gpu_time(command_buffer));
        }
        Ok(())
    }

    pub(super) fn count_draw(&mut self, instances: usize) {
        self.frame_stats.draw_calls += 1;
        self.frame_stats.instances += instances as u32;
    }
}
