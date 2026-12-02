# RUI vs Freya: Same Fixtures, Same Machine

Freya 0.5.4 draws RUI's comparison fixtures through Skia on the same machine. The
harness is `benchmarks/freya_compare`, a crate of its own so Freya and Skia stay out
of RUI's build:

```sh
cargo run --release --manifest-path benchmarks/freya_compare/Cargo.toml -- list_full
cargo bench --bench compare_frame -- list_full
```

Both print one line per case in the same format. The Freya harness runs one case per
process. `COMPARE_PNG=<dir>` saves the case's last frame as `<dir>/freya_<case>.png`.

## Renderer: Skia raster, CPU only

Freya draws offscreen only through `freya-testing`'s `TestingRunner`, which paints into
a Skia **raster** surface. That is the CPU path Freya ships as
`RendererPreference::Software`. Freya's default renderer on macOS is Skia on Metal, but
it needs a window (a `CAMetalLayer`), and the runner's element tree and font collection
are private, so a GPU surface cannot be put under the runner from outside.

So the Freya numbers include CPU rasterization of every pixel Skia draws, and there is
no GPU time. RUI rasterizes on the GPU. Compare instructions with that in mind: part of
Freya's frame is work RUI hands to the GPU.

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 window (2880x1800 surface)
at scale 2, 14 px Arial on both sides (Freya registers
`/System/Library/Fonts/Supplemental/Arial.ttf` and makes it the default font). Each
frame writes one `State` the root component reads, then does what a window's redraw
does:

1. `sync_and_update`: components rerun, the element tree is diffed and mutated, layout
   is measured (Torin), accessibility is committed.
2. `render_to_surface`: the tree is painted into the runner's kept raster surface.

Each case's last image was checked by eye against the fixture.

| Case | Freya | RUI |
|---|---|---|
| `list_full` | the root component rebuilds a `ScrollView` of 2000 keyed rows each frame. A row is a 28 px `rect` (background, horizontal, `SpaceBetween`, centered) of two `label`s | 2000 `div` rows of two `text`s, laid out by taffy, rebuilt each frame |
| `list_virtual_1k`, `_100k` | `VirtualScrollView` with `item_size` 28, scrolled to the middle by its `ScrollController`. The selected index is its builder data, so the visible rows rebuild each frame | `virtual_list` |
| `text_paragraphs` | a `ScrollView` of a `rect` (padding 16, spacing 8) of 200 `label`s, width fill, line height 1.4. The root rebuilds them each frame with paragraph 3 changed | `text(..).wrap()` |
| `quad_grid` | 12 000 7x15 `rect`s placed absolutely, rebuilt each frame with the changed one white. Freya 0.5 has no canvas element | one `canvas` painting all 12 000 cells each frame |
| `startup` | process start to the first `list_full` frame painted, font registration included | process start to the first frame submitted, renderer creation included |

Instructions are the whole process's and allocations are counted by each binary's
allocator.

## Results (RUI `main` a27373b, Freya 0.5.4, 2026-12-02)

Apple M2 Max, macOS 27.2.1. Three rounds; each round ran every case once per side
(RUI, Masonry, Freya, Floem), each in its own process. The machine was shared with
other builds: load average 284–352 (1 min) and about 420 (5 min) for the whole run.
Instructions and allocations moved by under 2% between rounds and are the numbers to
compare. Wall time is only indicative.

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

## Where each is ahead

- **RUI is ahead in every frame case** in instructions: 2.7x on `list_full`, 10x on the
  virtual lists, 5.4x on `text_paragraphs` and 27x on `quad_grid`. Part of Freya's cost
  is CPU rasterization, which RUI does on the GPU.
- **RUI allocates less** in every case: 7.9x on `list_full`, 4.8x on the virtual lists,
  1.6x on `text_paragraphs`, and 16 against 48 028 on `quad_grid`.
- **Freya uses less memory** on the virtual lists (28 MB against 47–48 MB) and is close
  on `list_full`. It holds no GPU resources.
- **`quad_grid` is Freya's weakest case** because 12 000 cells must be 12 000 elements:
  each frame builds, diffs and lays out all of them. A custom element painting on the
  Skia canvas would be cheaper, but Freya 0.5 offers no canvas element for apps.

## Not compared

Freya's Metal renderer and GPU time, for the reason above; a version where each row is a
`Component` so only changed rows rerun (`list_full_rows` on RUI's side: 2.59–2.63 M
instructions, 17 allocations); `text_complex`, the editor, resize and one-row cases.
