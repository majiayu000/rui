# RUI vs Xilem/Masonry: Same Fixtures, Same Machine

Masonry 0.4.0, the widget layer that Xilem 0.4.0 renders through, draws RUI's
comparison fixtures through Vello 0.6 (wgpu 26, Metal) on the same machine. The
harness is `benchmarks/xilem_compare`, a crate of its own so Masonry stays out of
RUI's build:

```sh
cargo run --release --manifest-path benchmarks/xilem_compare/Cargo.toml -- list_full
cargo bench --bench compare_frame -- list_full
```

Both print one line per case in the same format. `COMPARE_PNG=<dir>` saves each
case's last Masonry frame as `<dir>/masonry_<case>.png`.

## What is measured, and what is not

Xilem's own view layer (building views, diffing them, rebuilding widgets) is **not**
measured. Xilem's `ViewCtx` can only be made inside `masonry_winit`'s event loop
(`ViewCtx::new` is `pub(crate)`), so Xilem views cannot be driven offscreen.

What is measured is Masonry, driven the way Xilem's rebuild leaves it once it has
diffed the views: each frame edits the widgets that changed (`RenderRoot::edit_widget`),
then does what `masonry_winit` does for a redraw:

1. `RenderRoot::redraw`: the update, layout and paint passes into a Vello `Scene`.
2. The scene appended to a fresh one under `Affine::scale(2)`.
3. `vello::Renderer::render_to_texture` into an offscreen 2880x1800 `Rgba8Unorm`
   texture, with `AaConfig::Area`. Submitted without waiting.

`masonry_winit` then blits that texture to the window surface. That blit is left out.

Because Xilem's diff is skipped, these numbers are a lower bound for a Xilem app.

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 window at scale 2, 14 px
Arial on both sides (Masonry registers `/System/Library/Fonts/Supplemental/Arial.ttf`
and every `Label` names it). Each frame's last image was checked by eye against the
fixture.

| Case | Masonry | RUI |
|---|---|---|
| `list_full` | `Portal` > `Flex::column` (gap 0, fill) > 2000 rows. A row is a 28 px `SizedBox` with a `Background` around a `Flex::row` of two `Label`s and a flex spacer. A frame sets `Background` on the old and new selected rows | 2000 `div` rows of two `text`s, laid out by taffy, rebuilt each frame |
| `list_virtual_1k`, `_100k` | `VirtualScroll` anchored at the middle row. The harness answers its `VirtualScrollAction`s as an app driver does. A frame sets `Background` on two rows | `virtual_list` |
| `text_paragraphs` | `Portal` > `Flex::column` (padding 16, gap 8) > 200 `Label`s with `LineBreaking::WordWrap` and line height 1.4. A frame calls `Label::set_text` on paragraph 3 | `text(..).wrap()` |
| `quad_grid` | one custom widget that fills all 12 000 cells into the `Scene` in `paint`. A frame changes the white cell and calls `request_paint_only`. Masonry has no canvas widget; its own examples draw this way | one `canvas` |
| `startup` | process start to the first `list_full` frame submitted, device and renderer creation included | the same, renderer creation included |

Masonry's `list_full` touches only the two rows that change. RUI's `list_full`
rebuilds all 2000 rows each frame. RUI's `list_full_rows` (one view per row, only the
two changed rows render again) is the closer match, so both RUI numbers are shown.

Instructions are the whole process's, allocations are counted by each binary's
allocator, and GPU time comes from `benchmarks/gpui_compare/gpu_time.rs` on both
sides, summed over the command buffers a frame commits.

## Results (RUI `main` a27373b, Masonry 0.4.0, 2026-12-02)

Apple M2 Max, macOS 27.2.1, built-in Retina display. Three rounds; each round ran every
case once per side (RUI, Masonry, Freya, Floem), each in its own process. The machine
was shared with other builds: load average 284–352 (1 min) and about 420 (5 min) for the
whole run. Instructions and allocations moved by under 2% between rounds and are the
numbers to compare. Wall time and GPU time are shown as ranges and are only indicative.

| Case | Masonry instructions (M) | RUI instructions (M) | Masonry allocations | RUI allocations | Masonry GPU ms p50 | RUI GPU ms p50 |
|---|---|---|---|---|---|---|
| list_full | 115.46–115.90 | 16.97–17.00 | 808 | 4 077 | 2.62–3.52 | 0.15 |
| list_full (RUI `list_full_rows`) | 115.46–115.90 | 2.59–2.63 | 808 | 17 | 2.62–3.52 | 0.07–0.11 |
| list_virtual_1k | 11.97–12.32 | 0.67–0.76 | 698 | 151 | 0.73–1.00 | 0.10–0.15 |
| list_virtual_100k | 11.70–12.22 | 0.74–0.77 | 698 | 151 | 0.78–1.03 | 0.05–0.12 |
| text_paragraphs | 129.12–129.22 | 3.74–3.78 | 749 | 898 | 3.01–4.31 | 0.13–0.21 |
| quad_grid | 13.24–14.96 | 5.90–5.93 | 585 | 16 | 0.71–1.00 | 0.15 |

| Startup and memory | Masonry | RUI |
|---|---|---|
| process start to first frame, three runs | 153–1209 ms | 48–170 ms |
| first frame alone (fixture built, device, renderer, frame) | 146–369 ms | 40–136 ms |
| footprint at startup | 116–142 MB | 20–22 MB |
| footprint after `list_full` | 372–380 MB | 59–60 MB |

In the first round Masonry spent 839 ms before `main` (6.5–27 ms later), so its
process-to-frame range is mostly load. The first frame alone is the steadier number:
146–369 ms against RUI's 40–136 ms, round for round.

## Where each is ahead

- **RUI is ahead in every case** in instructions: 6.8x on `list_full` against RUI's
  full rebuild and 44x against `list_full_rows`, 16x on the virtual lists, 34x on
  `text_paragraphs` and 2.3x on `quad_grid`.
- **Masonry allocates less on `list_full`** (808 against 4 077) when RUI rebuilds every
  row, because Masonry keeps its widgets. Against `list_full_rows` RUI allocates 17.
  Masonry also allocates fewer on `text_paragraphs` (749 against 898).
- **GPU time is 6–25x higher on Masonry.** Vello rasterizes everything in compute
  shaders every frame. This is the same pattern as in the Vello comparison
  (`docs/vector-paths-comparison.md`).

A `sample` profile of `list_full` shows where Masonry's frame goes. Its paint pass
appends every widget's cached scene fragment, all 2000 rows of them, to the window's
scene each frame: there is no culling to the viewport. Vello then re-encodes and
resolves every glyph run (`Encoding::append`, `Resolver::resolve`, its glyph cache).
`text_paragraphs` is the same: all 200 paragraphs are appended and resolved each frame.

## Not compared

Xilem's view layer, for the reason above; `list_full_rows` and `quad_grid_cached` as
separate Masonry cases (Masonry already keeps its widgets); `text_complex`, the editor,
resize and one-row cases; draw calls.
