//! Tiling paths never drawn before ahead of the walk, on several threads.
//!
//! When the walk through a scene builds a path it has not seen, and many more
//! follow, the paths after it are divided into chunks that a few scoped threads
//! project, hash and tile while the walk goes on. The walk takes each path's
//! tiles at the path's own turn, in scene order, and copies them where it would
//! have tiled the path itself, so the frame comes out the same, bit for bit.
//!
//! The threads only write buffers of their own. What a path is drawn from is
//! still decided by the walk: a path that any cache knows is built as if nothing
//! had been worked out, and so is one that failed, which then fails at its turn.

use super::build::Walk;
use super::path::{GpuPathTile, PathGeometry, TileScratch};
use super::path_cache::{Ahead, PathPrimitive, PlannedPath};
use super::path_tiles::PathTiles;
use super::*;
use crate::renderer::primitives::Primitive;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// Vertices of paths that can be seen, from which threads are worth starting.
const LEAST_VERTICES: usize = 8192;

/// Most vertices worked out at once.
const MOST_VERTICES: usize = 1 << 18;

/// Vertices in a chunk, unless its last path has more.
const CHUNK_VERTICES: usize = 1024;

/// Edges listed by all chunks together after which no more are started.
const MOST_LISTED: usize = 1 << 20;

/// Chunks started and not yet placed, at most, which bounds the memory they take.
const MOST_AHEAD: usize = 8;

/// Threads tiling, with the one that walks the scene.
const MOST_THREADS: usize = 4;

/// Frames without tiling ahead once most of it went unused.
const PAUSE_FRAMES: u32 = 60;

/// Frames after which buffers no chunk used are given back.
const UNUSED_FRAMES: u32 = 2;

/// What tiling ahead keeps from frame to frame.
#[derive(Default)]
pub(super) struct PathAhead {
    /// A path not drawn before was built since the walk last looked ahead.
    pub(super) missed: bool,
    /// Frames left before looking ahead again.
    paused: u32,
    /// Frames since the buffers were used.
    unused: u32,
    outputs: Vec<Output>,
    workers: Vec<Worker>,
    /// Paths placed as tiled ahead, for tests.
    #[cfg(test)]
    pub(super) placed: usize,
    /// A chunk that is to be lost to a panic, for tests.
    #[cfg(test)]
    lose: Option<usize>,
}

impl PathAhead {
    pub(super) fn begin_frame(&mut self) {
        self.missed = false;
        self.paused = self.paused.saturating_sub(1);
        self.unused += 1;
        if self.unused > UNUSED_FRAMES {
            self.outputs = Vec::new();
            self.workers = Vec::new();
        }
    }
}

/// What a thread reuses from path to path.
#[derive(Default)]
struct Worker {
    geometry: PathGeometry,
    scratch: TileScratch,
}

/// What a chunk of paths came to.
#[derive(Default)]
struct Output {
    tiles: Vec<GpuPathTile>,
    /// The edges the tiles list, from 0 for each path.
    edges: Vec<[f32; 4]>,
    paths: Vec<Tiled>,
}

impl Output {
    fn clear(&mut self) {
        self.tiles.clear();
        self.edges.clear();
        self.paths.clear();
    }
}

/// One path of a chunk.
struct Tiled {
    /// Its hash in `PathSprites`, unless it is too large for the atlas.
    sprite: Option<u64>,
    /// Its hash in `PathTiles`.
    hash: u64,
    /// Its tiles and edges in the output, and the rectangle they cover; `None`
    /// when it has no edges or could not be built.
    drawn: Option<Drawn>,
}

struct Drawn {
    tiles: Range<usize>,
    edges: Range<usize>,
    covered: Option<[f32; 4]>,
}

/// A path the walk will reach, where it is among the primitives.
struct Job<'a> {
    at: usize,
    path: PathPrimitive<'a>,
}

/// The chunks' progress.
#[derive(Default)]
struct Progress {
    /// Chunks started, from the first.
    started: usize,
    /// Chunks the walk is done with, from the first.
    placed: usize,
    /// Per chunk, what it came to; `Some(None)` when it was lost to a panic.
    done: Vec<Option<Option<Output>>>,
    listed: usize,
    /// No chunk is started any more.
    closed: bool,
    /// Outputs taken and emptied.
    spare: Vec<Output>,
}

/// Paths being tiled ahead.
struct Batch<'a> {
    jobs: &'a [Job<'a>],
    /// Each chunk's jobs.
    chunks: Vec<Range<usize>>,
    /// The device rectangle tiles are made for.
    visible: [f32; 4],
    scale_factor: [f32; 2],
    progress: Mutex<Progress>,
    /// A chunk was done or placed, or the batch closed.
    changed: Condvar,
    #[cfg(test)]
    lose: Option<usize>,
}

/// Closes a batch when the walk leaves it, by an error or a panic too.
struct Closing<'a, 'b>(&'a Batch<'b>);

impl Drop for Closing<'_, '_> {
    fn drop(&mut self) {
        self.0.progress().closed = true;
        self.0.changed.notify_all();
    }
}

impl<'a> Batch<'a> {
    fn new(
        jobs: &'a [Job<'a>],
        visible: [f32; 4],
        scale_factor: [f32; 2],
        spare: Vec<Output>,
    ) -> Self {
        let mut chunks = Vec::new();
        let (mut first, mut vertices) = (0, 0);
        for (at, job) in jobs.iter().enumerate() {
            vertices += job.path.vertices.len();
            if vertices >= CHUNK_VERTICES || at + 1 == jobs.len() {
                chunks.push(first..at + 1);
                (first, vertices) = (at + 1, 0);
            }
        }
        let progress = Progress {
            done: chunks.iter().map(|_| None).collect(),
            spare,
            ..Progress::default()
        };
        Self {
            jobs,
            chunks,
            visible,
            scale_factor,
            progress: Mutex::new(progress),
            changed: Condvar::new(),
            #[cfg(test)]
            lose: None,
        }
    }

    fn wait<'g>(&self, progress: MutexGuard<'g, Progress>) -> MutexGuard<'g, Progress> {
        let progress = self.changed.wait(progress);
        progress.unwrap_or_else(PoisonError::into_inner)
    }

    fn progress(&self) -> MutexGuard<'_, Progress> {
        // Nothing panics while it is held.
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Tiles the next chunk not started; false when there is none. `wait`s while
    /// enough chunks are ahead of the walk, or returns false then too.
    fn work(&self, worker: &mut Worker, wait: bool) -> bool {
        let (chunk, mut output) = {
            let mut progress = self.progress();
            loop {
                if progress.closed
                    || progress.listed >= MOST_LISTED
                    || progress.started == self.chunks.len()
                {
                    progress.closed = true;
                    return false;
                }
                if progress.started < progress.placed + MOST_AHEAD {
                    break;
                }
                if !wait {
                    return false;
                }
                progress = self.wait(progress);
            }
            progress.started += 1;
            let output = progress.spare.pop().unwrap_or_default();
            (progress.started - 1, output)
        };
        // A panic is met again, and let through, when the walk builds the path.
        let output = catch_unwind(AssertUnwindSafe(|| {
            output.clear();
            #[cfg(test)]
            assert_ne!(Some(chunk), self.lose, "lost for a test");
            for job in &self.jobs[self.chunks[chunk].clone()] {
                let tiled = self.tile(&job.path, worker, &mut output);
                output.paths.push(tiled);
            }
            output
        }))
        .inspect_err(|_| *worker = Worker::default())
        .ok();
        let mut progress = self.progress();
        progress.listed += output.as_ref().map_or(0, |output| output.edges.len());
        progress.done[chunk] = Some(output);
        drop(progress);
        self.changed.notify_all();
        true
    }

    fn tile(&self, path: &PathPrimitive<'_>, worker: &mut Worker, output: &mut Output) -> Tiled {
        let Worker { geometry, scratch } = worker;
        let offset = [path.offset.x, path.offset.y];
        let mut tiled = Tiled {
            sprite: None,
            hash: 0,
            drawn: None,
        };
        let set = geometry.set(path.vertices, offset, path.stroke_width, self.scale_factor);
        // Without edges there is nothing to draw or note: left to the walk too.
        if set.is_err() || geometry.edges.is_empty() {
            return tiled;
        }
        tiled.sprite = PathSprites::key(geometry);
        tiled.hash = PathTiles::key(geometry, self.visible, self.scale_factor);
        let (tiles, edges) = (output.tiles.len(), output.edges.len());
        let covered = geometry.push_tiles(
            path.color,
            self.scale_factor,
            self.visible,
            scratch,
            &mut output.tiles,
            &mut output.edges,
        );
        for tile in &mut output.tiles[tiles..] {
            // Listed from the path's own first edge; a tile without any keeps 0.
            if tile.edges[1] != 0 {
                tile.edges[0] -= edges as u32;
            }
        }
        tiled.drawn = Some(Drawn {
            tiles: tiles..output.tiles.len(),
            edges: edges..output.edges.len(),
            covered,
        });
        tiled
    }

    /// Chunk `chunk` once it is done, tiling others while it is not; `None` when
    /// it was lost, or never started.
    fn take(&self, chunk: usize, worker: &mut Worker) -> Option<Output> {
        let mut working = true;
        loop {
            let mut progress = self.progress();
            if progress.done[chunk].is_none() {
                if chunk >= progress.started && progress.closed {
                    return None;
                }
                if !working {
                    progress = self.wait(progress);
                }
            }
            if let Some(done) = progress.done[chunk].take() {
                return done;
            }
            drop(progress);
            working = self.work(worker, false);
        }
    }

    /// Takes the buffers of the chunk placed last, for one after it.
    fn placed(&self, output: Option<Output>) {
        let mut progress = self.progress();
        progress.placed += 1;
        progress.spare.extend(output);
        drop(progress);
        self.changed.notify_all();
    }
}

/// Threads tiling at once here; one means none are started.
fn threads() -> usize {
    if cfg!(target_family = "wasm") {
        return 1;
    }
    std::thread::available_parallelism().map_or(1, |count| count.get().min(MOST_THREADS))
}

impl<T: Clone> FramePlanner<T> {
    /// Builds the primitives at the start of `rest` that paths tiled ahead are
    /// among, and returns the others: all of them when there are too few.
    // Out of line, so the loop over every primitive stays small.
    #[inline(never)]
    pub(super) fn build_ahead<'a>(
        &mut self,
        frame: &mut FrameData<T>,
        rest: &'a [Primitive],
        walk: &mut Walk,
        upload: &impl TextureUpload<Texture = T>,
    ) -> Result<&'a [Primitive], RendererError> {
        self.path_ahead.missed = false;
        let visible = walk.visible;
        if self.path_ahead.paused != 0 || visible.is_none() {
            return Ok(rest);
        }
        let scale = [walk.scale_factor, frame.vertical_scale];
        let edges = frame.clip_edges[walk.clip as usize];
        let mut jobs = Vec::new();
        let mut vertices = 0;
        for (at, primitive) in rest.iter().enumerate() {
            let path = match primitive {
                Primitive::Quad { .. } => continue,
                Primitive::Path {
                    vertices,
                    offset,
                    color,
                    stroke_width,
                } => PathPrimitive {
                    vertices,
                    offset: *offset,
                    color: *color,
                    stroke_width: *stroke_width,
                },
                _ => break,
            };
            vertices += path.vertices.len();
            if vertices > MOST_VERTICES || self.path_cache.knows(&path, scale) {
                break;
            }
            jobs.push(Job { at, path });
        }
        let Some(last) = jobs.last() else {
            return Ok(rest);
        };
        let (run, rest) = rest.split_at(last.at + 1);
        jobs.retain(|job| job.path.is_seen(Some(edges), scale));
        let vertices: usize = jobs.iter().map(|job| job.path.vertices.len()).sum();

        let mut kept = std::mem::take(&mut self.path_ahead);
        #[cfg_attr(not(test), expect(unused_mut))]
        let mut batch = Batch::new(&jobs, edges, scale, std::mem::take(&mut kept.outputs));
        #[cfg(test)]
        {
            batch.lose = kept.lose;
        }
        let helpers = if vertices < LEAST_VERTICES {
            0
        } else {
            (threads() - 1).min(batch.chunks.len() - 1)
        };
        if helpers != 0 {
            kept.unused = 0;
            kept.workers.resize_with(helpers + 1, Worker::default);
        }
        let mut own = kept.workers.pop().unwrap_or_default();
        let (mut placed, mut unused) = (0, 0);
        let built = std::thread::scope(|scope| {
            let closing = Closing(&batch);
            let mut handles = Vec::new();
            for worker in kept.workers.iter_mut().take(helpers) {
                let batch = &batch;
                let thread = std::thread::Builder::new().name("rui-paths".into());
                // Without a thread there are fewer hands, no other difference.
                match thread.spawn_scoped(scope, move || while batch.work(worker, true) {}) {
                    Ok(handle) => handles.push(handle),
                    Err(_) => break,
                }
            }
            if handles.is_empty() {
                batch.progress().closed = true;
            }
            let mut chunks = batch.chunks.iter().enumerate();
            let mut chunk = 0..0;
            let mut output: Option<Output> = None;
            let mut next = 0;
            let mut built = Ok(());
            for (at, primitive) in run.iter().enumerate() {
                let Primitive::Path { .. } = primitive else {
                    built = self.build_inner_primitive(frame, primitive, walk, upload);
                    if built.is_err() {
                        break;
                    }
                    continue;
                };
                // Paths left out cannot be seen.
                let Some(job) = batch.jobs.get(next).filter(|job| job.at == at) else {
                    continue;
                };
                if next == chunk.end {
                    if next != 0 {
                        batch.placed(output.take());
                    }
                    let (index, jobs) = chunks.next().expect("a chunk per job");
                    chunk = jobs.clone();
                    output = batch.take(index, &mut own);
                }
                let planned = output.as_ref().and_then(|output| {
                    let tiled = &output.paths[next - chunk.start];
                    let drawn = tiled.drawn.as_ref()?;
                    Some(PlannedPath {
                        sprite: tiled.sprite,
                        hash: tiled.hash,
                        tiles: &output.tiles[drawn.tiles.clone()],
                        edges: &output.edges[drawn.edges.clone()],
                        covered: drawn.covered,
                    })
                });
                next += 1;
                let offered = planned.is_some();
                let ahead = Ahead::Seen(planned);
                let clip = walk.clip;
                match self.build_path_primitive(frame, job.path, ahead, visible, clip, scale) {
                    Ok(true) => placed += 1,
                    Ok(false) => unused += usize::from(offered),
                    Err(err) => {
                        built = Err(err);
                        break;
                    }
                }
            }
            batch.placed(output);
            drop(closing);
            for handle in handles {
                // Its panics were caught where they happened.
                let _ = handle.join();
            }
            built
        });
        let progress = batch
            .progress
            .into_inner()
            .unwrap_or_else(PoisonError::into_inner);
        kept.outputs = progress.spare;
        kept.outputs
            .extend(progress.done.into_iter().flatten().flatten());
        kept.workers.push(own);
        if unused > placed {
            // Paths drawn again with new storage: their tiles are kept already.
            kept.paused = PAUSE_FRAMES;
        }
        #[cfg(test)]
        {
            kept.placed += placed;
        }
        kept.missed = false;
        self.path_ahead = kept;
        built.map(|()| rest)
    }
}

#[cfg(test)]
#[path = "path_ahead_tests.rs"]
mod tests;
