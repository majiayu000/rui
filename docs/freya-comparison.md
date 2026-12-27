# RUI vs Freya: Same Fixtures, Same Machine

Freya 0.5.4 draws RUI's comparison fixtures through Skia on the same machine. The
harness is `benchmarks/freya_compare`, a crate of its own so Freya and Skia stay out
of RUI's build. To redraw the entire grid on the CPU in both programs on macOS,
run these commands from the repository root.

```sh
cargo run --release --locked --manifest-path benchmarks/freya_compare/Cargo.toml -- quad_grid
RUI_COMPARE_BACKEND=cpu RUI_COMPARE_CPU_FULL=1 cargo bench --bench compare_frame -- quad_grid
```

Each program warms up for 10 frames and measures 60 by default. Timing starts
before each frame's UI update and ends when CPU drawing returns. Freya runs one
case per process. To inspect the grid, set `COMPARE_PNG` for Freya and
`RUI_COMPARE_PNG` for RUI to an existing directory. Both redraw the final scene
after timing and save `freya_quad_grid.png` and `rui_quad_grid.png`, respectively.

## Renderer: Skia raster, CPU only

Freya draws offscreen only through `freya-testing`'s `TestingRunner`, which paints into
a Skia **raster** surface. That is the CPU path Freya ships as
`RendererPreference::Software`. Freya's default renderer on macOS is Skia on Metal, but
it needs a window (a `CAMetalLayer`), and the runner's element tree and font collection
are private, so a GPU surface cannot be put under the runner from outside.

The commands above use RUI's [CPU benchmark prototype](cpu-renderer-evaluation.md).
The historical results below used RUI's GPU renderer, so Freya's CPU instruction
counts include rasterization work that RUI handed to the GPU.

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 window (2880x1800 surface)
at scale 2, 14 px Arial on both sides (Freya registers
`/System/Library/Fonts/Supplemental/Arial.ttf` and makes it the default font). Each
frame writes one `State` the root component reads, then does what a window's redraw
does:

1. `sync_and_update` reruns the affected components, updates the element tree,
   calls Torin’s layout pass and commits the accessibility changes. Torin can
   reuse a clean layout without measuring the nodes again.
2. `render_to_surface`: the tree is painted into the runner's kept raster surface.

In `quad_grid`, Freya 0.5.4 passes a Skia canvas to a `RenderCallback` on a
single rectangle's background. The `engine` feature exposes the drawing types.
Both programs repaint all 200 × 60 cells every frame, moving one white cell
across the grid.

| Case | Freya | RUI |
|---|---|---|
| `list_full` | the root component rebuilds a `ScrollView` of 2000 keyed rows each frame. A row is a 28 px `rect` (background, horizontal, `SpaceBetween`, centered) of two `label`s | 2000 `div` rows of two `text`s, laid out by taffy, rebuilt each frame |
| `list_virtual_1k`, `_100k` | `VirtualScrollView` with `item_size` 28, scrolled to the middle by its `ScrollController`. The selected index is its builder data, so the visible rows rebuild each frame | `virtual_list` |
| `text_paragraphs` | a `ScrollView` of a `rect` (padding 16, spacing 8) of 200 `label`s, width fill, line height 1.4. The root rebuilds them each frame with paragraph 3 changed | `text(..).wrap()` |
| `quad_grid` | one background callback drawing 12 000 7x15 cells on the Skia canvas | one `canvas` painting all 12 000 cells each frame |
| `startup` | process start to the first `list_full` frame painted, font registration included | process start to the first frame submitted, renderer creation included |

Instructions cover the whole process. Allocation counts come from the Rust
global allocator and exclude allocations made directly by Skia's C++ code.

## Historical results (RUI `main` a27373b, Freya 0.5.4, 2026-12-02)

The [original Freya harness](https://github.com/majiayu000/rui/blob/6a50c728c660b448be57cbcbbbeeda7bc6610004/benchmarks/freya_compare/src/main.rs#L236-L263)
rebuilt and diffed 12 000 absolutely positioned `rect` elements per frame for
`quad_grid`. Their positions and sizes stayed fixed. Only the previous and new
highlights changed color. The grid numbers below measure that implementation.
Each case's last image was checked by eye.

Apple M2 Max, macOS 27.2.1. Three rounds; each round ran every case once per side
(RUI, Masonry, Freya, Floem), each in its own process. The machine was shared with
other builds: load average 284–352 (1 min) and about 420 (5 min) for the whole run.
The table gives the range across rounds. For example, RUI on
`list_virtual_1k` used 0.67–0.76 M instructions. Treat wall time as indicative
given the other builds on the machine.

| Case | Freya instructions (M) | RUI instructions (M) | Freya allocations | RUI allocations | Freya wall ms p50 | RUI wall ms p50 |
|---|---|---|---|---|---|---|
| list_full | 45.88–46.04 | 16.97–17.00 | 32 143–32 236 | 4 077 | 4.0–17.5 | 1.1–2.6 |
| list_virtual_1k | 7.15–7.29 | 0.67–0.76 | 730 | 151 | 1.4–2.5 | 0.2 |
| list_virtual_100k | 7.46–7.54 | 0.74–0.77 | 730 | 151 | 1.4–2.0 | 0.1–0.3 |
| text_paragraphs | 20.18–20.20 | 3.74–3.78 | 1 469 | 898 | 2.1 | 0.3–0.7 |
| quad_grid | 156.65–156.98 | 5.90–5.93 | 48 028 | 16 | 16.0–17.5 | 0.4–0.5 |

| Startup and memory | Freya | RUI |
|---|---|---|
| first frame alone, three runs | 109–368 ms | 40–136 ms |
| process start to first frame | 116–1351 ms | 48–170 ms |
| footprint at startup | 69–70 MB | 20–22 MB |
| footprint after `list_full` | 75–76 MB | 59–60 MB |
| footprint after `list_virtual_100k` | 28 MB | 47–48 MB |

In the first round Freya spent 1145 ms before `main` (7–27 ms later), so the
process-to-frame range is mostly load.

### Observations from that run

- **RUI used fewer CPU instructions** in every frame case. Freya used 2.7x as
  many on `list_full`, 10x on the virtual lists, 5.4x on `text_paragraphs` and
  27x on the grid of 12 000 elements.
- **RUI made fewer allocations** in every case. Freya made 7.9x as many on
  `list_full`, 4.8x on the virtual lists and 1.6x on `text_paragraphs`. On
  `quad_grid`, RUI made 16 allocations against Freya's 48 028.
- **Freya used less memory** on the virtual lists (28 MB against 47–48 MB) and
  was close on `list_full`. It held no GPU resources.

### Outside that run

The comparison omitted Freya's Metal renderer and GPU time, `text_complex`, the
editor, resize and one-row cases. It also omitted a Freya list with a `Component`
per row so only changed rows rerun. RUI's `list_full_rows` took 2.59–2.63 M
instructions and 17 allocations.
