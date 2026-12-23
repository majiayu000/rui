//! Pixel check of the CPU prototype on the three fixtures it was evaluated with.

use super::compare_renderer::{BenchRenderer, cpu::CpuRenderer};
use super::{Harness, SCALE_FACTOR, VIEWPORT, list, paragraph, paragraphs, quad_grid};
use rui::Size;

const TURNS: usize = 4;
/// The largest difference per channel from Metal's pixels accepted, of 255.
#[cfg(all(target_os = "macos", feature = "metal"))]
const TOLERANCE: u8 = 2;

/// Draws several frames of each fixture incrementally, then checks the last against
/// the same scene drawn from nothing and, where Metal is built in, drawn by Metal.
pub(super) fn check_pixels() -> Result<(), Box<dyn std::error::Error>> {
    let viewport = Size::new(VIEWPORT.0, VIEWPORT.1);
    for case in ["list_full", "text_paragraphs", "quad_grid"] {
        let mut harness = Harness {
            renderer: BenchRenderer::Cpu(CpuRenderer::new()),
            ..Harness::new()?
        };
        for turn in 0..TURNS {
            match case {
                "list_full" => harness.frame(list(turn), viewport)?,
                "text_paragraphs" => harness.frame(paragraphs(turn, paragraph), viewport)?,
                _ => harness.frame(quad_grid(turn), viewport)?,
            }
        }
        let redrawn = harness.renderer.redrawn_percent().unwrap_or(100.0);
        if redrawn >= 50.0 {
            return Err(format!("{case}: the last frame redrew {redrawn:.1}%").into());
        }
        #[allow(irrefutable_let_patterns)] // without a GPU backend
        let BenchRenderer::Cpu(incremental) = &harness.renderer else {
            unreachable!("made above");
        };
        let mut fresh = CpuRenderer::new();
        fresh.render(&harness.scene, viewport, SCALE_FACTOR)?;
        if incremental.pixels() != fresh.pixels() {
            return Err(format!("{case}: incremental frames differ from a full one").into());
        }
        if fresh.pixels().iter().all(|byte| *byte == fresh.pixels()[0]) {
            return Err(format!("{case}: the frame is blank").into());
        }
        println!("cpu_pixels {case} redrawn_pct={redrawn:.2} incremental=same");
        #[cfg(all(target_os = "macos", feature = "metal"))]
        {
            let metal = BenchRenderer::metal()?.capture_frame_pixels_at_scale(
                &harness.scene,
                viewport,
                SCALE_FACTOR,
            )?;
            let mut counts = [0usize; 256];
            for (a, b) in fresh.pixels().iter().zip(&metal) {
                counts[usize::from(a.abs_diff(*b))] += 1;
            }
            let worst = counts.iter().rposition(|count| *count > 0).unwrap_or(0);
            println!(
                "cpu_pixels {case} metal_max_difference={worst} differing_channels_pct={:.3}",
                (metal.len() - counts[0]) as f64 / metal.len() as f64 * 100.0
            );
            if worst > usize::from(TOLERANCE) {
                return Err(format!("{case}: differs from Metal by up to {worst}").into());
            }
        }
    }
    Ok(())
}
