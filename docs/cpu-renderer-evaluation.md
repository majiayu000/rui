# Drawing RUI without a GPU: evaluation

Question (#391): what do memory and CPU cost if RUI draws its pixels on the CPU, for
the list, paragraph and grid fixtures, with Slint's software renderer as the target?

**Decision: feasible, not adopted.** A CPU renderer over RUI's existing scene and
glyph cache uses less memory than Slint's on all three fixtures, and fewer
instructions when it redraws only what changed. It stays a benchmark prototype. RUI
keeps its two GPU backends, because the prototype draws only a small part of what the
elements paint and nobody has yet needed a window on a machine without a GPU or a
software driver. Reopen this when such a target exists; the work would then be the
unsupported list below, plus presenting the buffer in a window.

## The prototype

`benches/compare_renderer/cpu.rs`, outside the library and its API. It draws into one
2880x1800 RGBA buffer that it keeps:

- **Fills**: rectangles whose edges lie on device pixels, opaque or translucent.
- **Text**: glyphs shaped, rasterized and packed by `TextGlyphCache`, which the GPU
  backends use too, with the Metal shader's coverage remap.
- **Clips**: rectangular, rounded to device pixels as the GPU backends round them.
- **Damage**: this frame's visible items are compared with the last frame's, and only
  the areas where they differ are drawn again (at most 16 areas, else their union).

```sh
RUI_COMPARE_BACKEND=cpu cargo bench --no-default-features --bench compare_frame -- list_full
cargo bench --bench compare_frame -- cpu_pixels
```

`--no-default-features` builds neither Metal nor wgpu. `RUI_COMPARE_CPU_FULL=1` redraws
the whole buffer every frame.

## Pixels

`cpu_pixels` draws four frames of each fixture incrementally, and of a scene of nested
clips, which the fixtures do not use. The last must equal the same scene drawn from
nothing, byte for byte; where Metal is built in, it is compared with Metal's pixels
too. On an M3 Max:

| Fixture | Largest difference from Metal, of 255 | Channels that differ |
|---|---|---|
| `list_full` | 1 | 0.04% |
| `text_paragraphs` | 1 | 0.95% |
| `quad_grid` | 0 | 0% |
| `clips` | 1 | 0.45% |

## Cost

Apple M3 Max, macOS 26.5.1, RUI db78e2d plus the prototype, Slint 1.18.1, 1440x900 at
scale 2. Five interleaved rounds, each case in its own process; load average 11 on 16
cores. The CPU build links no Metal. RUI ran 20 frames after 10 warm-up frames, so the
selected row stays in view; Slint's harness runs 60. Milliseconds are the range over
the rounds; instructions, allocations and memory hardly moved. MB are 1 048 576 bytes.

| Fixture | Side | Redrawn | Instr. (M) | ms p50 | ms p95 | Allocs | Steady MB | Peak MB |
|---|---|---|---|---|---|---|---|---|
| `list_full` | RUI CPU | 6.2% | 15.7 | 0.92–1.00 | 0.99–1.05 | 4 071 | 34.4–35.6 | 34.4–35.6 |
| | RUI CPU, all redrawn | 100% | 23.3 | 1.63–1.88 | 1.68–2.07 | 4 071 | 34.4–34.5 | 34.4–34.5 |
| | Slint software | 100% | 32.3 | 1.93–2.22 | 1.99–2.36 | 12 435 | 46.0–46.3 | 46.0–46.3 |
| | RUI Metal | | 15.4 | 0.87–0.94 | 0.94–1.16 | 4 070 | see below | |
| `text_paragraphs` | RUI CPU | 0.2% | 3.5 | 0.22–0.26 | 0.23–0.27 | 895 | 27.7–27.8 | 27.7–27.9 |
| | RUI CPU, all redrawn | 100% | 35.0 | 1.85–2.28 | 1.91–2.42 | 895 | 27.7–28.0 | 27.7–28.0 |
| | Slint software | 11.4% | 22.3 | 1.33–1.49 | 1.38–1.64 | 5 007 | 31.0–31.1 | 31.0–31.2 |
| | RUI Metal | | 3.9 | 0.24–0.28 | 0.25–0.29 | 894 | see below | |
| `quad_grid` | RUI CPU | 0.02% | 5.0 | 0.24–0.26 | 0.25–0.27 | 3 | 27.3 | 27.3 |
| | RUI CPU, all redrawn | 100% | 27.2 | 1.65–1.87 | 1.69–2.19 | 3 | 27.3 | 27.3 |
| | Slint software | 0.02% | 41.9 | 2.23–2.52 | 2.36–2.62 | 36 025 | 31.3–31.6 | 31.3–31.6 |
| | RUI Metal | | 6.0 | 0.35–0.38 | 0.36–0.40 | 2 | see below | |

- **Memory target met.** 34 MB against Slint's 46 MB for the list; the pixel buffer is
  19.8 MB of either.
- **CPU depends on how much changes.** With damage, a frame costs about what the Metal
  path's CPU side does. When everything changes, as in a scroll, text on the CPU costs
  35 M instructions where the Metal path hands the pixels to the GPU, and more than
  Slint's frame, which redraws 11% there.
- **Metal's footprint cannot be compared here.** This machine charges the process
  280–443 MB for the same Metal cases that took 57–68 MB on the M2 Max of
  [the Slint comparison](slint-comparison.md). Slint's FemtoVG renderer rises with it,
  from 137–471 MB there to 600–907 MB here (one run per fixture). Against the M2 Max
  figures, the CPU list would save about 23 MB.

### On a machine without a GPU

GitHub's `ubuntu-24.04` runner, the same build with no GPU API, 20 frames after 10
warm-up frames, one run, each case in its own process
([log](https://github.com/majiayu000/rui/actions/runs/51248998847)). The fonts are
DejaVu there. Instructions are not available on that runner, and memory is private
dirty pages rather than a footprint.

| Fixture | Redrawn | ms p50 | ms p95 | Private dirty MB |
|---|---|---|---|---|
| `list_full` | 6.2% | 1.81 | 1.88 | 35.7 |
| `text_paragraphs` | 1.1% | 0.48 | 0.50 | 28.6 |
| `quad_grid` | 0.02% | 0.62 | 0.62 | 27.4 |

CI keeps the pixel check from there, without Metal's half.

## Not supported

Each of these is an `UnsupportedPrimitive` error, not a wrong pixel:

- `Shadow`, `LinearGradient`, `RadialGradient`, `Image`, `Path`, `Picture`, `Glyph`;
- quads with a border, rounded corners or an edge between device pixels;
- color glyphs, such as emoji.

Rounded clips cut to their rectangle, as in both GPU backends.

Not measured: scrolling, resizing, a window presenting the buffer, more than one
thread, SIMD.
