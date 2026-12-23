//! Pixel check of the CPU prototype on the three fixtures it was evaluated with, and on
//! nested clips, which those do not use.

use super::compare_renderer::{BenchRenderer, cpu::CpuRenderer};
use super::{Harness, SCALE_FACTOR, VIEWPORT, list, paragraph, paragraphs, quad_grid};
use rui::renderer::{Primitive, Scene};
use rui::{Bounds, Rgba, Size};

const TURNS: usize = 4;
/// The largest difference per channel from Metal's pixels accepted, of 255.
#[cfg(all(target_os = "macos", feature = "metal"))]
const TOLERANCE: u8 = 2;

/// Quads and text cut by nested clips whose edges fall between device pixels, one of
/// them past the window's left and top. One quad moves each turn.
fn clipped(turn: usize) -> Scene {
    let quad = |x, y, width, height, background| Primitive::Quad {
        bounds: Bounds::from_xywh(x, y, width, height),
        background,
        border_color: Rgba::TRANSPARENT,
        border_widths: Default::default(),
        corner_radii: Default::default(),
    };
    let clip = |x, y, width, height| Primitive::PushClip {
        bounds: Bounds::from_xywh(x, y, width, height),
        corner_radii: Default::default(),
    };
    let text = |x, y| Primitive::Text {
        bounds: Bounds::from_xywh(x, y, 400.0, 40.0),
        content: "Clipped on every side".into(),
        color: Rgba::new(0.9, 0.8, 0.3, 0.8),
        font_size: 32.0,
        font_weight: 400,
        font_family: None,
        font_features: Default::default(),
        line_height: 1.25,
        align: Default::default(),
        direction: Default::default(),
    };
    let blue = Rgba::new(0.2, 0.4, 0.9, 1.0);
    let veil = Rgba::new(0.9, 0.2, 0.4, 0.5);
    let mut scene = Scene::new();
    for primitive in [
        clip(-10.3, -5.2, 90.6, 60.4),
        quad(0.0, 0.0, 200.0, 200.0, blue),
        text(-20.0, 30.0),
        Primitive::PopClip,
        clip(100.3, 100.3, 220.4, 90.4),
        quad(90.0, 90.0, 400.0, 400.0, blue),
        clip(120.7, 80.0, 400.0, 45.3),
        text(110.0, 95.0),
        quad(130.0 + 7.0 * turn as f32, 90.0, 60.5, 60.0, veil),
        Primitive::PopClip,
        text(110.0, 160.0),
        Primitive::PopClip,
        quad(300.0, 150.0, 100.0, 20.0, veil),
    ] {
        scene.insert(primitive);
    }
    scene.finish();
    scene
}

/// Draws several frames of each fixture incrementally, then checks the last against
/// the same scene drawn from nothing and, where Metal is built in, drawn by Metal.
pub(super) fn check_pixels() -> Result<(), Box<dyn std::error::Error>> {
    let viewport = Size::new(VIEWPORT.0, VIEWPORT.1);
    for case in ["list_full", "text_paragraphs", "quad_grid", "clips"] {
        let mut harness = Harness {
            renderer: BenchRenderer::Cpu(CpuRenderer::new()),
            ..Harness::new()?
        };
        for turn in 0..TURNS {
            match case {
                "list_full" => harness.frame(list(turn), viewport)?,
                "text_paragraphs" => harness.frame(paragraphs(turn, paragraph), viewport)?,
                "quad_grid" => harness.frame(quad_grid(turn), viewport)?,
                _ => {
                    harness.scene = clipped(turn);
                    harness
                        .renderer
                        .render_offscreen(&harness.scene, viewport, SCALE_FACTOR)?;
                }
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
