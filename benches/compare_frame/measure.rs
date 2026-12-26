//! Per-frame sampling and platform-specific timing output for compare_frame.

use super::{ALLOCATIONS, Harness, gpu_time, process_counters};
use process_counters::instructions_m;
#[cfg(target_os = "linux")]
use process_counters::thread_instructions_m;
use std::sync::atomic::Ordering;
use std::time::Instant;

#[cfg(all(target_os = "macos", any(feature = "metal", feature = "wgpu")))]
const GPU_SETTLE: std::time::Duration = std::time::Duration::from_millis(100);

fn percentile(values: &mut [f64], fraction: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    values[((values.len() - 1) as f64 * fraction).round() as usize]
}

/// Runs `frame(harness, turn)` after warm-up and prints the per-frame costs.
/// In serial wgpu mode, completion time is measured separately from submission.
pub(super) fn measure(
    case: &str,
    harness: &mut Harness,
    mut frame: impl FnMut(&mut Harness, usize) -> Result<(), Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let samples = gpu_time::sample_count();
    let warmup = gpu_time::WARMUP_FRAMES;
    // `COMPARE_GPU_REDRAWS` redraws each frame outside its timing (see `gpu_time`).
    let redraws = gpu_time::redraws();
    let serial = harness.renderer.is_serial_wgpu();
    if serial && redraws > 0 {
        return Err("COMPARE_WGPU_SERIAL and COMPARE_GPU_REDRAWS cannot be combined".into());
    }
    #[cfg(all(target_os = "macos", any(feature = "metal", feature = "wgpu")))]
    {
        gpu_time::install();
        gpu_time::take();
    }
    let mut cold = (0.0, 0.0);
    for turn in 0..warmup {
        gpu_time::set_frame(turn);
        let (i0, t0) = (instructions_m(), Instant::now());
        frame(harness, turn)?;
        if turn == 0 {
            // The first frame: shaping and rasterizing from empty caches (the font
            // set loads in `Harness::new`, unless the case names a family outside it).
            cold = (instructions_m() - i0, t0.elapsed().as_secs_f64() * 1e3);
        }
        harness.renderer.wait_for_serial_frame()?;
        if redraws > 0 {
            harness.redraw(turn, redraws)?;
        }
    }
    #[cfg(all(target_os = "macos", any(feature = "metal", feature = "wgpu")))]
    if serial {
        gpu_time::take();
    }
    let (mut ms, mut instructions, mut allocations) = (Vec::new(), Vec::new(), Vec::new());
    #[cfg(target_os = "linux")]
    let mut thread_instructions = Vec::with_capacity(samples);
    let (mut draw_calls, mut instances) = (Vec::new(), Vec::new());
    let mut completion_ms = Vec::new();
    let mut redrawn = Vec::new();
    // One process-wide CPU/wall interval around steady sampling, not a timer
    // per frame. Serial mode includes its fence waits in this wall time.
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let (wall_start, cpu_start) = (Instant::now(), process_counters::process_cpu_time());
    for turn in warmup..warmup + samples {
        gpu_time::set_frame(turn);
        let (i0, a0) = (instructions_m(), ALLOCATIONS.load(Ordering::Relaxed));
        #[cfg(target_os = "linux")]
        let thread_i0 = thread_instructions_m();
        let t0 = Instant::now();
        frame(harness, turn)?;
        ms.push(t0.elapsed().as_secs_f64() * 1e3);
        instructions.push(instructions_m() - i0);
        #[cfg(target_os = "linux")]
        thread_instructions.push(thread_instructions_m() - thread_i0);
        allocations.push(ALLOCATIONS.load(Ordering::Relaxed).saturating_sub(a0) as f64);
        if serial {
            harness.renderer.wait_for_serial_frame()?;
            completion_ms.push(t0.elapsed().as_secs_f64() * 1e3);
        }
        let (calls, drawn) = harness.renderer.last_frame_stats();
        redrawn.extend(harness.renderer.redrawn_percent());
        draw_calls.push(f64::from(calls));
        instances.push(f64::from(drawn));
        if redraws > 0 {
            harness.redraw(turn, redraws)?;
        }
    }
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    let cpu = {
        let cpu_end = process_counters::process_cpu_time();
        let wall = wall_start.elapsed();
        let percent = cpu_start
            .zip(cpu_end)
            .and_then(|(start, end)| end.checked_sub(start))
            .filter(|_| !wall.is_zero())
            .map_or(f64::NAN, |used| {
                100.0 * used.as_secs_f64() / wall.as_secs_f64()
            });
        format!(" process_cpu_percent={percent:.2}")
    };
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let cpu = "";
    gpu_time::set_frame(gpu_time::OUTSIDE_SAMPLE);
    let memory = process_counters::memory_mb();
    let memory_label = process_counters::MEMORY_LABEL;
    #[cfg(all(target_os = "macos", any(feature = "metal", feature = "wgpu")))]
    let gpu = if redrawn.is_empty() {
        std::thread::sleep(GPU_SETTLE);
        let tagged = gpu_time::take_tagged();
        let mut gpu_ms = if harness.renderer.one_buffer_per_frame() {
            gpu_time::steady_samples(&tagged, warmup, samples)
                .map_err(|err| format!("{case}: {err}"))?
        } else {
            // wgpu commits several command buffers a frame, as egui's side does: a
            // frame's GPU time is what its buffers add together.
            summed_per_tag(&tagged, warmup..warmup + samples)
                .ok_or_else(|| format!("{case}: a sampled frame completed no command buffer"))?
        };
        let gpu_frames = gpu_ms.len();
        let saturated = if redraws > 0 {
            let mut saturated = if harness.renderer.one_buffer_per_frame() {
                gpu_time::steady_redraws(&tagged, warmup, samples, redraws)
                    .map_err(|err| format!("{case}: {err}"))?
            } else {
                // Each redraw commits several buffers too: a redraw's time is the mean
                // of what all of a frame's redraw buffers add.
                let tags = (warmup..warmup + samples).map(gpu_time::redraw_tag);
                summed_per_tag(&tagged, tags)
                    .ok_or_else(|| format!("{case}: a sampled frame completed no redraw"))?
                    .into_iter()
                    .map(|total| total / redraws as f64)
                    .collect()
            };
            format!(
                " gpu_saturated_ms_p50={:.3}",
                percentile(&mut saturated, 0.5)
            )
        } else {
            String::new()
        };
        format!(
            " gpu_ms_p50={:.3} gpu_ms_p95={:.3} gpu_windows=1 gpu_frames={gpu_frames}{saturated}",
            percentile(&mut gpu_ms, 0.5),
            percentile(&mut gpu_ms, 0.95),
        )
    } else {
        String::new()
    };
    #[cfg(not(all(target_os = "macos", any(feature = "metal", feature = "wgpu"))))]
    let gpu = String::new();
    let redrawn = if redrawn.is_empty() {
        String::new()
    } else {
        format!(" redrawn_pct={:.2}", percentile(&mut redrawn, 0.5))
    };
    let queue = if serial {
        format!(
            " gpu_queue=single completion_ms_p50={:.3} completion_ms_p95={:.3}",
            percentile(&mut completion_ms, 0.5),
            percentile(&mut completion_ms, 0.95),
        )
    } else {
        String::new()
    };
    #[cfg(target_os = "linux")]
    let thread = if thread_instructions.iter().all(|i| i.is_nan()) {
        String::new()
    } else {
        format!(
            " thread_instructions_m={:.2}",
            percentile(&mut thread_instructions, 0.5)
        )
    };
    #[cfg(not(target_os = "linux"))]
    let thread = "";
    println!(
        "rui {case} cold_instructions_m={:.2} cold_ms={:.3} instructions_m={:.2} ms_p50={:.3} ms_p95={:.3} allocations={:.0} {memory_label}={memory:.1} draw_calls={:.0} instances={:.0}{redrawn}{thread}{gpu}{queue}{cpu}",
        cold.0,
        cold.1,
        percentile(&mut instructions, 0.5),
        percentile(&mut ms, 0.5),
        percentile(&mut ms, 0.95),
        percentile(&mut allocations, 0.5),
        percentile(&mut draw_calls, 0.5),
        percentile(&mut instances, 0.5),
    );
    Ok(())
}

/// GPU busy time for each tag in `tags`, summed over the command buffers tagged
/// with it; `None` when a tag has none.
#[cfg(all(target_os = "macos", any(feature = "metal", feature = "wgpu")))]
fn summed_per_tag(
    tagged: &[(usize, f64)],
    tags: impl IntoIterator<Item = usize>,
) -> Option<Vec<f64>> {
    tags.into_iter()
        .map(|tag| {
            let mut buffers = tagged.iter().filter(|&&(t, _)| t == tag).peekable();
            buffers.peek()?;
            Some(buffers.map(|&(_, busy)| busy).sum())
        })
        .collect()
}
