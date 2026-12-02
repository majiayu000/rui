#!/usr/bin/env python3
"""Apply the same measured in-flight limit to the pinned comparison programs."""
from pathlib import Path
import sys

repo = Path(sys.argv[1])


def edit(file, changes):
    path = repo / file
    source = path.read_text()
    for old, new in changes:
        assert source.count(old) == 1, (file, old)
        source = source.replace(old, new, 1)
    path.write_text(source)


edit('src/renderer/wgpu/mod.rs', [
    ('''        check_format(target)?;
        let view = target.create_view(&Default::default());''', '''        self.render_submission(scene, target, viewport_size).map(|_| ())
    }

    pub fn render_submission(
        &mut self,
        scene: &Scene,
        target: &wgpu::Texture,
        viewport_size: Size,
    ) -> Result<wgpu::SubmissionIndex, RendererError> {
        check_format(target)?;
        let view = target.create_view(&Default::default());'''),
    ('''        retained: Option<encode::Retained<'_>>,
    ) -> Result<(), RendererError> {''', '''        retained: Option<encode::Retained<'_>>,
    ) -> Result<wgpu::SubmissionIndex, RendererError> {'''),
])
edit('src/renderer/wgpu/encode.rs', [
    ('''        retained: Option<&Retained<'_>>,
    ) -> Result<(), RendererError> {''', '''        retained: Option<&Retained<'_>>,
    ) -> Result<wgpu::SubmissionIndex, RendererError> {'''),
    ('''        self.queue.submit([encoder.finish()]);''', '''        let submission = self.queue.submit([encoder.finish()]);'''),
    ('''        self.frame_stats = stats;
        Ok(())''', '''        self.frame_stats = stats;
        Ok(submission)'''),
])
edit('benches/compare_renderer/mod.rs', [
    ('''/// Frames submitted and not yet finished before the next one waits, as
/// `MetalRenderer::render_offscreen` allows.
#[cfg(feature = "wgpu")]
const MAX_FRAMES_IN_FLIGHT: usize = 3;''', '''#[cfg(feature = "wgpu")]
fn queue_depth() -> usize {
    std::env::var("COMPARE_QUEUE_DEPTH").unwrap_or_else(|_| "3".into()).parse().unwrap()
}'''),
    ('''        /// A submission right after each frame still in flight, oldest first.
        /// Submissions finish in order, so each one finishing means its frame did.
        in_flight: VecDeque<wgpu::SubmissionIndex>,''', '''        in_flight: VecDeque<wgpu::SubmissionIndex>,
        depth: usize,'''),
    ('''            in_flight: VecDeque::new(),''', '''            in_flight: VecDeque::new(),
            depth: queue_depth(),'''),
    ('''    pub fn render_offscreen(''', '''    pub fn wait_before_frame(&mut self) -> Result<(), RendererError> {
        #[cfg(feature = "wgpu")]
        if let Self::Wgpu { renderer, in_flight, depth, .. } = self {
            if in_flight.len() == *depth {
                renderer.device().poll(wgpu::PollType::Wait {
                    submission_index: in_flight.pop_front(), timeout: None,
                }).map_err(|err| RendererError::render_failed(err.to_string()))?;
            }
        }
        Ok(())
    }

    pub fn drain(&mut self) -> Result<(), RendererError> {
        #[cfg(feature = "wgpu")]
        if let Self::Wgpu { renderer, in_flight, .. } = self {
            if let Some(last) = in_flight.pop_back() {
                renderer.device().poll(wgpu::PollType::Wait {
                    submission_index: Some(last), timeout: None,
                }).map_err(|err| RendererError::render_failed(err.to_string()))?;
            }
            in_flight.clear();
        }
        Ok(())
    }

    pub fn render_offscreen('''),
    ('''                in_flight,
            } => {''', '''                in_flight,
                ..
            } => {'''),
    ('''                // Wait for the oldest frame only, as Metal does, so the other two
                // keep running while this one is prepared.
                while in_flight.len() >= MAX_FRAMES_IN_FLIGHT {
                    let oldest = in_flight.pop_front();
                    renderer
                        .device()
                        .poll(wgpu::PollType::Wait {
                            submission_index: oldest,
                            timeout: None,
                        })
                        .map_err(|err| RendererError::render_failed(err.to_string()))?;
                }
''', ''),
    ('''                renderer.render(scene, &target, viewport)?;
                // `render` keeps its submission index; an empty submission after
                // it finishes right after the frame does.
                in_flight.push_back(renderer.queue().submit([]));''', '''                in_flight.push_back(renderer.render_submission(scene, &target, viewport)?);'''),
])

print_samples = '''    if std::env::var_os("COMPARE_RAW").is_some() {
        for (i, (&elapsed, &work)) in ms.iter().zip(&work_ms).enumerate() {
            println!("sample {} wall_ms={elapsed:.6} work_ms={work:.6} instructions_m={:.6} allocations={} gpu_ms={:.6}",
                     i, instructions[i], allocations[i], raw_gpu[i]);
        }
    }
    let work_p95 = percentile(&mut work_ms, 0.95);
'''
edit('benches/compare_frame.rs', [
    ('''        gpu_time::set_frame(turn);
        let (i0, t0)''', '''        gpu_time::set_frame(turn);
        harness.renderer.wait_before_frame()?;
        let (i0, t0)'''),
    ('''    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());''', '''    harness.renderer.drain()?;
    std::thread::sleep(GPU_SETTLE);
    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());
    let mut work_ms = Vec::new();'''),
    ('''        let t0 = Instant::now();
        frame(harness, turn)?;
        ms.push(t0.elapsed().as_secs_f64() * 1e3);''', '''        let t0 = Instant::now();
        harness.renderer.wait_before_frame()?;
        let work = Instant::now();
        frame(harness, turn)?;
        work_ms.push(work.elapsed().as_secs_f64() * 1e3);
        ms.push(t0.elapsed().as_secs_f64() * 1e3);'''),
    ('''    gpu_time::set_frame(gpu_time::OUTSIDE_SAMPLE);
    let footprint''', '''    gpu_time::set_frame(gpu_time::OUTSIDE_SAMPLE);
    harness.renderer.drain()?;
    let footprint'''),
    ('''    let gpu_frames = gpu_ms.len();''', '''    let gpu_frames = gpu_ms.len();
    let raw_gpu = gpu_ms.clone();'''),
    ('''    println!(
        "rui {case} cold_instructions_m=''','''''' + print_samples + '''    println!(
        "rui {case} work_ms_p95={work_p95:.3} cold_instructions_m='''),
])
edit('benchmarks/iced_compare/src/main.rs', [
    ('''    cache: Option<UiCache>,''', '''    cache: Option<UiCache>,
    in_flight: std::collections::VecDeque<wgpu::SubmissionIndex>,
    depth: usize,'''),
    ('''            cache: Some(UiCache::new()),''', '''            cache: Some(UiCache::new()),
            in_flight: std::collections::VecDeque::new(),
            depth: std::env::var("COMPARE_QUEUE_DEPTH").unwrap_or_else(|_| "3".into()).parse().unwrap(),'''),
    ('''    fn frame(&mut self, view: Element<'_>) {''', '''    fn wait_before_frame(&mut self) {
        if self.in_flight.len() == self.depth {
            self.device.poll(wgpu::PollType::Wait {
                submission_index: self.in_flight.pop_front(), timeout: None,
            }).unwrap();
        }
    }

    fn drain(&mut self) {
        if let Some(last) = self.in_flight.pop_back() {
            self.device.poll(wgpu::PollType::Wait {
                submission_index: Some(last), timeout: None,
            }).unwrap();
        }
        self.in_flight.clear();
    }

    fn frame(&mut self, view: Element<'_>) {'''),
    ('''        self.renderer
            .present(Some(Color::BLACK), FORMAT, &self.target, &self.viewport);''', '''        let clear = Color::from_rgb(0.1, 0.1, 0.1);
        let submission = self.renderer.present(Some(clear), FORMAT, &self.target, &self.viewport);
        self.in_flight.push_back(submission);'''),
    ('''    for turn in 0..WARMUP {
        frame(harness, turn);
    }
    std::thread''', '''    for turn in 0..WARMUP {
        harness.wait_before_frame();
        frame(harness, turn);
    }
    harness.drain();
    std::thread'''),
    ('''    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());''', '''    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());
    let mut work_ms = Vec::new();'''),
    ('''        let t0 = Instant::now();
        frame(harness, turn);
        ms.push(t0.elapsed().as_secs_f64() * 1e3);''', '''        let t0 = Instant::now();
        harness.wait_before_frame();
        let work = Instant::now();
        frame(harness, turn);
        work_ms.push(work.elapsed().as_secs_f64() * 1e3);
        ms.push(t0.elapsed().as_secs_f64() * 1e3);'''),
    ('''    let footprint = footprint_mb();''', '''    harness.drain();
    let footprint = footprint_mb();'''),
    ('''    let (gpu_p50, gpu_p95, gpu_mean) = match''', '''    let mut raw_gpu = vec![f64::NAN; SAMPLES];
    let (gpu_p50, gpu_p95, gpu_mean) = match'''),
    ('''        Some(mut gpu_ms) => {
            let mean''', '''        Some(mut gpu_ms) => {
            raw_gpu.clone_from(&gpu_ms);
            let mean'''),
    ('''    println!(
        "iced {case} instructions_m=''','''''' + print_samples + '''    println!(
        "iced {case} work_ms_p95={work_p95:.3} instructions_m='''),
])

edit('benches/compare_frame.rs', [
    ('''        percentile(&mut gpu_ms, 0.95),
    );
    Ok(())
}''', '''        percentile(&mut gpu_ms, 0.95),
    );
    harness.save_png_if_asked(case, harness.viewport)?;
    Ok(())
}'''),
])
