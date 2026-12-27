# RUI vs Dioxus Native: Same Fixtures, Same Machine

Dioxus Native 0.8.0-alpha.4 draws RUI's comparison fixtures on the same machine.
Dioxus Native is a `VirtualDom` (`dioxus-vdom`) writing into Blitz's DOM
(`blitz-dom` 0.3.0-beta.6). Stylo 0.24 styles it, Taffy 0.16 lays it out, `blitz-paint`
paints it into an anyrender scene, and Vello 0.12 renders it on wgpu 30 (Metal). The
harness is `benchmarks/dioxus_compare`, a crate of its own so Dioxus stays out of
RUI's build:

```sh
cargo run --release --manifest-path benchmarks/dioxus_compare/Cargo.toml -- list_full
cargo bench --bench compare_frame -- list_full
```

Both print one line per case in the same format. With `COMPARE_PNG=<dir>` the Dioxus
side also saves its last frame as `dioxus_<case>.png`.

## How the harness drives Dioxus

The harness uses `dioxus-native-dom` with only `system-fonts`, without the winit
shell, SVG or ICU text transforms. Blitz's `custom-widget` feature enables
`accessibility` and pulls in AccessKit. The harness does not build or submit an
accessibility tree. Each frame starts with a write to one root signal.

1. `DioxusDocument::poll`: the vdom re-renders the dirty scopes and the mutations are
   applied to the Blitz DOM.
2. `BaseDocument::resolve`: style, then layout.
3. `blitz_paint::paint_scene` into a `vello::Scene`.
4. `vello::Renderer::render_to_texture` into an offscreen 2880x1800 texture. The frame
   is submitted without waiting.

The shell's own renderer (`anyrender_vello::VelloWindowRenderer::render`) waits for the
GPU after every frame (`device.poll(wait_indefinitely)`). The harness does not, so
Dioxus is costed the way RUI's offscreen frames are. Stylo runs sequentially, which is
`DocumentConfig`'s default; the shell uses its parallel traversal.

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 viewport at scale 2, 14 px
Arial, white text on black. Blitz finds Arial through the system font collection
(`font-family: Arial` in a `style` element). Each frame changes one thing.

| Case | Dioxus | RUI |
|---|---|---|
| `list_full` | a scroll `div` with 2000 rows written inline in the component's `rsx!`; each row is a flex `div` (28 px, background) with two `span`s. The whole component re-renders and is diffed | 2000 `div` rows of two `text`s, laid out by taffy |
| `list_full_rows` (cached) | the same rows as a `Row` component with `index` and `selected` props. Dioxus re-renders only the two rows whose props changed | the rows through `cx.rows`, one view per row entity |
| `list_virtual_1k`, `_100k` | Dioxus has no virtual list. The rows on screen sit between two spacer `div`s, and the scroll container is scrolled to the middle with `BaseDocument::scroll_to` | `virtual_list` |
| `text_paragraphs` | 200 `div`s of text in a scroll column, padding 16, gap 8, `line-height: 1.4` | `text(..).wrap()` |
| `quad_grid` | a custom widget (`object` element with `CustomWidgetAttr`, Blitz's canvas) that paints all 12 000 cells into a fresh anyrender scene on every paint, the changed cell white | one `canvas` |
| `startup` | process start to the first `list_full` frame submitted, wgpu device and Vello renderer creation included | the same, renderer creation included |

The last frame of every case was saved and checked by eye: the selected row is
highlighted at row 50 005 in the 100k list, the white cell is at x 483 in the grid, and
paragraph 3 ends in "revision 69".

Instructions are the whole process's, allocations are counted by each binary's
allocator, and GPU time comes from `benchmarks/gpui_compare/gpu_time.rs` on both
sides. The hook counts overlapping GPU intervals once and attributes each
buffer's added busy time to the frame that submitted it. Vello uses compute
shaders, which do different work from RUI's quads and glyphs.

## Results (RUI `main` a27373b, Dioxus Native 0.8.0-alpha.4, 2026-12-02)

Apple M2 Max, 96 GB, macOS 27.2.1. Three rounds, each running every case once per
side, each in its own process, the sides interleaved. The machine was shared with
other sessions' builds: the load average was 410–477 for the whole run. Instructions
and allocations are the numbers to compare. Instruction counts varied most on
the virtual lists. GPU time and milliseconds are shown only as ranges.

| Case | Dioxus instructions (M) | RUI instructions (M) | Dioxus allocations | RUI allocations | Dioxus GPU ms p50 | RUI GPU ms p50 |
|---|---|---|---|---|---|---|
| list_full | 31.07–31.37 | 16.98–17.08 | 30 884 | 4 077 | 0.95–3.98 | 0.15–0.24 |
| list_full_rows (cached) | 18.19–18.24 | 2.58–2.67 | 12 910 | 17 | 1.34–2.35 | 0.06–0.15 |
| list_virtual_1k | 7.64–8.69 | 0.75–0.77 | 1 405 | 151 | 0.82–3.66 | 0.15 |
| list_virtual_100k | 7.51–7.92 | 0.72–0.76 | 1 405 | 151 | 0.92–1.74 | 0.09–0.16 |
| text_paragraphs | 21.87–22.18 | 3.73–3.74 | 4 134 | 898 | 1.42–1.72 | 0.10–0.13 |
| quad_grid | 44.82–45.28 | 5.91–5.96 | 36 592 | 16 | 1.99–2.66 | 0.15 |

Footprint at the end of the samples was 280–600 MB on the Dioxus side (284 MB on
`list_full`, about 580 MB on `quad_grid`). RUI's was 47–62 MB.

| Startup, process start to first frame | Dioxus | RUI |
|---|---|---|
| rounds 2 and 3 | 998–1589 ms | 50–128 ms |
| footprint | 56–58 MB | 20–21 MB |

The first round of every startup stalled 0.75–1.2 s before `main` on both sides, so it
is left out.

## Where each is ahead

- **RUI used fewer CPU instructions and allocations in the six frame cases.**
  Dioxus used about 1.8x as many instructions on `list_full`, 7x on the cached
  rows, 10x on the virtual lists, 5.9x on `text_paragraphs` and 7.6x on `quad_grid`.
- **Dioxus's component memoization helps less than RUI's row views.** `list_full_rows`
  saves Dioxus 42% (31.2 M to 18.2 M): the two changed rows re-render, but Stylo and
  Taffy still walk the document and the whole list is painted again. The same rows
  save RUI 85%.
- **GPU p50 was higher for Dioxus in each case.** Vello's compute pipeline
  runs on each frame. The machine was under heavy load.
- **Process startup took 50–128 ms for RUI and 998–1589 ms for Dioxus** in
  the last two rounds. Their footprints were 20–21 MB and 56–58 MB.

## Not compared

The editor, resize, one-row and complex-text cases, and draw calls on Dioxus's side.
The `dioxus-native` crate with its winit shell, parallel Stylo and its Vello renderer
was not measured as shipped. That renderer waits for the GPU each frame, so its frame
time would include the GPU.
