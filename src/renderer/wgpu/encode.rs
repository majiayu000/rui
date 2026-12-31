//! Encoding a planned frame into one render pass, and the retained copy.

use super::{FRAME_UPLOAD_CHUNK_BYTES, ImageTexture};
use super::{WgpuFrameStats, WgpuRenderer};
use crate::core::geometry::{Bounds, Size};
use crate::renderer::plan::{ArenaMark, Draw, FrameData, GpuPathTile, ScissorRect, clear_linear};
use crate::renderer::primitives::GpuQuad;
use crate::renderer::{RendererError, RendererResourceError, RendererResourceKind};
use bytemuck::{Pod, Zeroable};
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// Offsets of the arrays within the frame buffer; the largest value wgpu
/// allows for `min_storage_buffer_offset_alignment`, so every device accepts it.
const OFFSET_ALIGNMENT: usize = 256;

/// Smallest frame buffer allocated, so small frames reuse one buffer.
const MIN_FRAME_BUFFER_BYTES: usize = 64 * 1024;

/// A path buffer over this size is given back once frames stop needing it.
const MAX_IDLE_PATH_BUFFER_BYTES: u64 = 1024 * 1024;

/// Frames in a row that must fit a quarter of the path buffer before it is
/// replaced by a smaller one, so a scene that comes and goes keeps its buffer.
const PATH_BUFFER_IDLE_FRAMES: u32 = 60;

/// Uniform data passed to shaders
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    viewport_size: [f32; 2],
    drawable_size: [f32; 2],
}

/// Path tiles, then path edges, kept from one frame to the next. The tiles
/// and edges of kept paths stay at the start of each, as the planner keeps
/// them in its arena, so a frame writes only what follows them.
pub(super) struct PathBuffer {
    buffer: wgpu::Buffer,
    tiles: usize,
    edges_at: u64,
    edges: usize,
    /// The device is known to have made the buffer.
    made: bool,
    /// The arena this buffer holds.
    kept: ArenaMark,
    /// Frames in a row that needed at most a quarter of the buffer.
    idle_frames: u32,
}

impl PathBuffer {
    const TILE: usize = std::mem::size_of::<GpuPathTile>();
    const EDGE: usize = std::mem::size_of::<[f32; 4]>();

    /// Capacities for at least `tiles` and `edges`, where the edges start, and
    /// the buffer's size in bytes.
    fn layout(tiles: usize, edges: usize) -> (usize, usize, u64, u64) {
        let (tiles, edges) = (tiles.next_power_of_two(), edges.next_power_of_two());
        let edges_at = (tiles * Self::TILE).next_multiple_of(OFFSET_ALIGNMENT);
        let size = edges_at + edges * Self::EDGE;
        (tiles, edges, edges_at as u64, size as u64)
    }

    /// Whether the buffer holds a frame of `tiles` and `edges` and is not to be
    /// given back for a smaller one.
    fn keep_for(&mut self, tiles: usize, edges: usize) -> bool {
        if self.tiles < tiles || self.edges < edges {
            return false;
        }
        let (_, _, _, needed) = Self::layout(tiles, edges);
        let size = self.buffer.size();
        if size <= MAX_IDLE_PATH_BUFFER_BYTES || needed > size / 4 {
            self.idle_frames = 0;
        } else {
            self.idle_frames += 1;
        }
        self.idle_frames < PATH_BUFFER_IDLE_FRAMES
    }

    #[cfg(all(test, target_os = "macos", feature = "metal"))]
    pub(super) fn size(&self) -> u64 {
        self.buffer.size()
    }
}

/// A frame drawn into a kept texture and copied to `copy_to`.
pub(super) struct Retained<'a> {
    /// What to draw again, in logical pixels; `None` draws everything.
    pub damage: Option<Bounds>,
    pub copy_to: &'a wgpu::TextureView,
}

/// Bytes to copy into the path buffer.
struct PathWrites<'a> {
    /// Tiles and edges, at their offsets.
    parts: [(u64, &'a [u8]); 2],
    /// They must not depend on this frame's commands: some stay for later
    /// frames, which will not write them again, or the device may not have made
    /// the buffer and is to report it as the queue does.
    queued: bool,
}

impl<'a> PathWrites<'a> {
    /// Splits off the end of what is to be staged, for the queue. If the device
    /// refuses the frame, writes left in the queue are submitted without it, and
    /// tell when earlier frames are done. That decides how later ones upload.
    fn split_last(&mut self) -> [(u64, &'a [u8]); 2] {
        const LAST: usize = PathBuffer::EDGE;
        let mut split = [(0, &[][..]); 2];
        if let Some((offset, bytes)) = (self.parts.iter_mut())
            .rev()
            .find(|(_, bytes)| !bytes.is_empty())
        {
            let (staged, last) = bytes.split_at(bytes.len() - LAST);
            split[0] = (*offset + staged.len() as u64, last);
            *bytes = staged;
        }
        split
    }
}

/// Lay out a binding and keep its source slice for a single copy to staging.
/// A binding may not be empty, even if no instance will read it.
fn reserve<'a, T: Pod>(end: &mut usize, values: &'a [T]) -> ((u64, u64), &'a [u8]) {
    let offset = end.next_multiple_of(OFFSET_ALIGNMENT);
    let data = bytemuck::cast_slice(values);
    let size = data.len().max(std::mem::size_of::<T>());
    *end = offset + size;
    ((offset as u64, size as u64), data)
}

fn binding(buffer: &wgpu::Buffer, (offset, size): (u64, u64)) -> wgpu::BindingResource<'_> {
    wgpu::BindingResource::Buffer(wgpu::BufferBinding {
        buffer,
        offset,
        size: wgpu::BufferSize::new(size),
    })
}

fn scissor(pass: &mut wgpu::RenderPass<'_>, rect: ScissorRect) {
    pass.set_scissor_rect(
        rect.x as u32,
        rect.y as u32,
        rect.width as u32,
        rect.height as u32,
    );
}

impl WgpuRenderer {
    pub(super) fn encode_frame(
        &mut self,
        frame: &FrameData<ImageTexture>,
        view: &wgpu::TextureView,
        extent: (u64, u64),
        viewport_size: Size,
        retained: Option<&Retained<'_>>,
    ) -> Result<(), RendererError> {
        // Glyphs placed while building are written into their pages before
        // this frame's commands run.
        let epoch = self.planner.text_cache.epoch();
        let text = &mut self.planner.text_cache;
        let (cleared, uploads) = (text.take_cleared_pages(), text.coverage_uploads());
        self.glyph_pages.sync(
            &self.device,
            &self.queue,
            epoch,
            text.atlas(),
            cleared,
            uploads,
        );
        let (cleared, uploads) = (text.take_cleared_color_pages(), text.take_color_uploads());
        self.color_pages.sync(
            &self.device,
            &self.queue,
            epoch,
            text.color_atlas(),
            cleared,
            uploads,
        );
        let generations = (self.glyph_pages.generation(), self.color_pages.generation());
        if generations != self.page_generations {
            self.page_groups.clear();
            self.page_generations = generations;
        }

        let clear = clear_linear();
        let drawable_size = Size::new(extent.0 as f32, extent.1 as f32);
        let uniforms = Uniforms {
            viewport_size: [viewport_size.width, viewport_size.height],
            drawable_size: [drawable_size.width, drawable_size.height],
        };
        let clear_color = [clear as f32, clear as f32, clear as f32, 1.0f32];

        let instances: Vec<_> = frame.images.iter().map(|image| image.instance).collect();
        let mut end = 0;
        let parts = [
            reserve(&mut end, std::slice::from_ref(&uniforms)),
            reserve(&mut end, std::slice::from_ref(&clear_color)),
            reserve(&mut end, &frame.plan.refs),
            reserve(&mut end, &frame.shadows),
            reserve(&mut end, &frame.glyphs),
            reserve(&mut end, &frame.clip_edges),
            reserve(&mut end, &instances),
            reserve(&mut end, &frame.quads),
        ];
        let [
            uniforms_at,
            clear_at,
            refs_at,
            shadows,
            glyphs,
            clips,
            images_at,
            (quads_at, _),
        ] = parts.map(|(at, _)| at);

        // Keep picture quads at the end so the frame can upload just the prefix
        // when those immutable slices are still in the same buffer positions.
        let quads_at = quads_at as usize;
        let kept_at = quads_at + std::mem::size_of_val(frame.quads.as_slice());
        let quad_bytes = frame.quad_count().max(1) * std::mem::size_of::<GpuQuad>();
        let binding_end = quads_at + quad_bytes;
        let buffer = self.frame_buffer(binding_end);
        let same_quads = self.kept_quad_offset == kept_at
            && self.uploaded_quads.len() == frame.kept_quads.len()
            && self
                .uploaded_quads
                .iter()
                .zip(&frame.kept_quads)
                .all(|(previous, current)| Arc::ptr_eq(previous, current));
        let upload_size = if same_quads && frame.quad_count() != 0 {
            kept_at
        } else {
            binding_end
        };

        let quads = (quads_at as u64, quad_bytes as u64);
        // A fixed-size belt can reuse up to three mapped chunks. Let the queue
        // handle unusually large writes or a caller submitting faster than
        // those chunks can come back, so the renderer does not retain more.
        let pending = self.submitted_frame - self.completed_frame.load(Ordering::Acquire);
        let staged = pending < 3 && upload_size <= FRAME_UPLOAD_CHUNK_BYTES;
        let (paths, path_data, mut path_writes) = self.path_buffer(frame);
        // Paths share the frame's chunk or go elsewhere, so they never make the
        // belt keep another.
        let path_bytes: usize = path_writes.parts.iter().map(|(_, bytes)| bytes.len()).sum();
        // The queue writes what stays even if the device refuses this frame's
        // commands, a copy from either belt among them.
        let stage_paths = staged
            && !path_writes.queued
            && upload_size + path_bytes + 2 * wgpu::MAP_ALIGNMENT as usize
                <= FRAME_UPLOAD_CHUNK_BYTES;
        let large = path_bytes > FRAME_UPLOAD_CHUNK_BYTES;
        let own_belt = self.path_staging.prepare(&self.device, path_bytes, large)
            && staged
            && !path_writes.queued;
        let queued = if stage_paths || own_belt {
            path_writes.split_last()
        } else {
            std::mem::take(&mut path_writes.parts)
        };
        for (offset, bytes) in queued {
            if !bytes.is_empty() {
                self.queue.write_buffer(&paths, offset, bytes);
            }
        }

        let sprites = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rui sprites"),
            layout: &self.layouts.sprites,
            entries: &[uniforms_at, refs_at, quads]
                .into_iter()
                .chain([shadows, glyphs, clips])
                .map(|at| (&buffer, at))
                .chain(path_data.map(|at| (&paths, at)))
                .enumerate()
                .map(|(index, (buffer, at))| wgpu::BindGroupEntry {
                    binding: index as u32,
                    resource: binding(buffer, at),
                })
                .collect::<Vec<_>>(),
        });
        let images = (!frame.images.is_empty()).then(|| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rui images"),
                layout: &self.layouts.images,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: binding(&buffer, uniforms_at),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: binding(&buffer, images_at),
                    },
                ],
            })
        });
        for draw in &frame.plan.draws {
            if let Draw::Sprites { pages, .. } = *draw {
                self.page_group(pages.coverage, pages.color)?;
            }
        }

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("rui") });
        // Write directly to the mapped range. Zero alignment gaps and empty
        // bindings, including the dummy quad when the frame has no quads.
        let write = |mut dst: wgpu::WriteOnly<'_, [u8]>| {
            let mut end = 0;
            for ((offset, _), data) in parts {
                let offset = offset as usize;
                dst.slice(end..offset).fill(0);
                end = offset + data.len();
                dst.slice(offset..end).copy_from_slice(data);
            }
            if !same_quads {
                for part in &frame.kept_quads {
                    let data = bytemuck::cast_slice(part.as_ref());
                    dst.slice(end..end + data.len()).copy_from_slice(data);
                    end += data.len();
                }
            }
            dst.slice(end..).fill(0);
        };
        let size = wgpu::BufferSize::new(upload_size as u64).expect("frame contains uniforms");
        if staged {
            let mut upload = self
                .frame_staging
                .write_buffer(&mut encoder, &buffer, 0, size);
            write(upload.slice(..));
            drop(upload);
            // A lost device has no memory to map, so this one was there when
            // the path buffer was made.
            let most = self.device.limits().max_buffer_size;
            if let Some(paths) = &mut self.paths {
                paths.made = paths.buffer.size() <= most;
            }
        } else {
            let mut upload = self
                .queue
                .write_buffer_with(&buffer, 0, size)
                .ok_or_else(|| RendererError::render_failed("failed to stage the wgpu frame"))?;
            write(upload.slice(..));
        }
        // After the frame's own data, as only that shows the device is there.
        let belt = if stage_paths {
            Some(&mut self.frame_staging)
        } else if own_belt {
            self.path_staging.belt()
        } else {
            None
        };
        if let Some(belt) = belt {
            for (offset, bytes) in path_writes.parts {
                if let Some(size) = wgpu::BufferSize::new(bytes.len() as u64) {
                    belt.write_buffer(&mut encoder, &paths, offset, size)
                        .copy_from_slice(bytes);
                }
            }
        }
        let mut stats = WgpuFrameStats::default();
        {
            // A retained frame keeps what the target shows outside the damage.
            let load = if frame.damage.is_some() {
                wgpu::LoadOp::Load
            } else {
                wgpu::LoadOp::Clear(wgpu::Color {
                    r: clear,
                    g: clear,
                    b: clear,
                    a: 1.0,
                })
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rui frame"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            // Clip space maps onto the drawn extent, which the target may exceed.
            pass.set_viewport(
                0.0,
                0.0,
                drawable_size.width,
                drawable_size.height,
                0.0,
                1.0,
            );
            let full = frame.scissors[0];
            scissor(&mut pass, full);
            stats.redrawn_pixels = full.width * full.height;
            if frame.damage.is_some() && full.width > 0 && full.height > 0 {
                // The damage starts as a cleared target would.
                let clear_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("rui clear"),
                    layout: &self.layouts.clear,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 1,
                        resource: binding(&buffer, clear_at),
                    }],
                });
                pass.set_pipeline(&self.clear_pipeline);
                pass.set_bind_group(0, &clear_group, &[]);
                pass.draw(0..3, 0..1);
                count(&mut stats, 1);
            }
            let mut clip = 0;
            let mut sprites_bound = None;
            // Keep the solid shader limited to uniform scaling even when
            // the planner finds aligned edges on both axes.
            let uniform_scale = drawable_size.width / viewport_size.width.max(1.0)
                == drawable_size.height / viewport_size.height
                && viewport_size.width >= 1.0;
            for &draw in &frame.plan.draws {
                match draw {
                    Draw::Sprites {
                        pages,
                        start,
                        count: instances,
                        simple,
                    } => {
                        // In a simple draw, only glyphs have an atlas page.
                        let solid = simple && pages == Default::default() && uniform_scale;
                        let (pipeline, vertices) = if solid {
                            (&self.solid_quad_pipeline, 4)
                        } else if !simple && frame.plan.only_paths(start, instances) {
                            (&self.path_pipeline, 4)
                        } else {
                            (&self.sprite_pipeline, 6)
                        };
                        if sprites_bound != Some(pipeline) {
                            pass.set_pipeline(pipeline);
                            if sprites_bound.is_none() {
                                pass.set_bind_group(0, &sprites, &[]);
                            }
                            sprites_bound = Some(pipeline);
                        }
                        if clip != 0 {
                            scissor(&mut pass, full);
                            clip = 0;
                        }
                        pass.set_bind_group(
                            1,
                            &self.page_groups[&(pages.coverage, pages.color)],
                            &[],
                        );
                        pass.draw(0..vertices, start..start + instances);
                        count(&mut stats, instances);
                    }
                    Draw::Image(index) => {
                        let image = &frame.images[index as usize];
                        if clip != image.clip {
                            scissor(&mut pass, frame.scissors[image.clip as usize]);
                            clip = image.clip;
                        }
                        pass.set_pipeline(&self.image_pipeline);
                        if let Some(images) = &images {
                            pass.set_bind_group(0, images, &[]);
                        }
                        pass.set_bind_group(1, &image.texture.bind_group, &[]);
                        pass.draw(0..6, index..index + 1);
                        count(&mut stats, 1);
                        sprites_bound = None;
                    }
                }
            }
        }
        if let Some(retained) = retained {
            let source = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("rui copy"),
                layout: &self.layouts.copy,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                }],
            });
            let mut copy = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("rui copy"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: retained.copy_to,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            // Only the frame's extent: `copy_to` may be larger.
            copy.set_viewport(
                0.0,
                0.0,
                drawable_size.width,
                drawable_size.height,
                0.0,
                1.0,
            );
            copy.set_scissor_rect(0, 0, extent.0 as u32, extent.1 as u32);
            copy.set_pipeline(&self.copy_pipeline);
            copy.set_bind_group(0, &source, &[]);
            copy.draw(0..3, 0..1);
        }
        self.frame_staging.finish();
        self.path_staging.finish();
        self.queue.submit([encoder.finish()]);
        self.frame_staging.recall();
        self.path_staging.recall();
        if !same_quads {
            self.kept_quad_offset = kept_at;
            self.uploaded_quads.clone_from(&frame.kept_quads);
        }
        let submitted = self.planner.text_cache.frame();
        self.submitted_frame = submitted;
        let completed = self.completed_frame.clone();
        self.queue.on_submitted_work_done(move || {
            completed.fetch_max(submitted, Ordering::AcqRel);
        });
        self.frame_stats = stats;
        Ok(())
    }

    /// The bind group of one coverage page and one color page, made once per
    /// pair until a page is replaced.
    fn page_group(
        &mut self,
        coverage: Option<u32>,
        color: Option<u32>,
    ) -> Result<(), RendererError> {
        if self.page_groups.contains_key(&(coverage, color)) {
            return Ok(());
        }
        let coverage_view = page_view(&self.glyph_pages, coverage, &self.empty_page)?;
        let color_view = page_view(&self.color_pages, color, &self.empty_color_page)?;
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rui pages"),
            layout: &self.layouts.pages,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(coverage_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(color_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.page_groups.insert((coverage, color), group);
        Ok(())
    }

    /// The path buffer, sized for the frame's path tiles and edges, with their
    /// bindings and what to write: all but the arena it already holds.
    fn path_buffer<'a>(
        &mut self,
        frame: &'a FrameData<ImageTexture>,
    ) -> (wgpu::Buffer, [(u64, u64); 2], PathWrites<'a>) {
        const TILE: usize = PathBuffer::TILE;
        const EDGE: usize = PathBuffer::EDGE;
        // A binding may not be empty.
        let (tiles, edges) = (frame.path_tiles.len().max(1), frame.path_edges.len().max(1));
        let kept = self
            .paths
            .take()
            .and_then(|mut paths| paths.keep_for(tiles, edges).then_some(paths));
        let paths = kept.unwrap_or_else(|| {
            let (tiles, edges, edges_at, size) = PathBuffer::layout(tiles, edges);
            PathBuffer {
                buffer: self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("rui paths"),
                    size,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                tiles,
                edges_at,
                edges,
                made: false,
                kept: ArenaMark::default(),
                idle_frames: 0,
            }
        });
        let mark = frame.kept_paths();
        let kept = paths.kept;
        let (from_tiles, from_edges) =
            if kept.id == mark.id && kept.tiles <= mark.tiles && kept.edges <= mark.edges {
                (kept.tiles, kept.edges)
            } else {
                (0, 0)
            };
        // These writes are ordered after earlier submissions, which may still
        // read what follows the arena.
        let parts = [
            (
                (from_tiles * TILE) as u64,
                bytemuck::cast_slice(&frame.path_tiles[from_tiles..]),
            ),
            (
                paths.edges_at + (from_edges * EDGE) as u64,
                bytemuck::cast_slice(&frame.path_edges[from_edges..]),
            ),
        ];
        let writes = PathWrites {
            parts,
            queued: (from_tiles, from_edges) != (mark.tiles, mark.edges) || !paths.made,
        };
        let bindings = [
            (0, (tiles * TILE) as u64),
            (paths.edges_at, (edges * EDGE) as u64),
        ];
        let buffer = paths.buffer.clone();
        self.paths = Some(PathBuffer {
            kept: mark,
            ..paths
        });
        (buffer, bindings, writes)
    }

    /// The frame buffer, grown to hold at least `bytes`. Each frame's copy is
    /// ordered after earlier submissions, so one buffer serves every frame.
    fn frame_buffer(&mut self, bytes: usize) -> wgpu::Buffer {
        match &self.frame_buffer {
            Some(buffer) if buffer.size() as usize >= bytes => buffer.clone(),
            _ => {
                let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("rui frame"),
                    size: bytes.max(MIN_FRAME_BUFFER_BYTES).next_power_of_two() as u64,
                    usage: wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::UNIFORM
                        | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.uploaded_quads.clear();
                self.frame_buffer = Some(buffer.clone());
                buffer
            }
        }
    }
}

/// Page `page` of `pages`, or `empty` without one.
fn page_view<'a>(
    pages: &'a super::GlyphPages,
    page: Option<u32>,
    empty: &'a wgpu::TextureView,
) -> Result<&'a wgpu::TextureView, RendererError> {
    match page {
        Some(page) => pages.page(page as usize).ok_or_else(|| {
            RendererResourceError::missing(RendererResourceKind::Glyph, page).into()
        }),
        None => Ok(empty),
    }
}

fn count(stats: &mut WgpuFrameStats, instances: u32) {
    stats.draw_calls += 1;
    stats.instances += instances;
}
