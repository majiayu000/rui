# RUI vs Vizia: Same Fixtures, Same Machine

Vizia 0.4.0 draws RUI's comparison fixtures on the same machine. It renders through
Skia (`skia-safe` 0.93.1) with Skia's Metal backend. The harness is
`benchmarks/vizia_compare`, a crate of its own so Vizia and Skia stay out of RUI's
build:

```sh
cargo run --release --manifest-path benchmarks/vizia_compare/Cargo.toml -- list_full
cargo bench --bench compare_frame -- list_full
```

Both print one line per case in the same format. With `COMPARE_PNG=<dir>` the Vizia
side also saves its last frame as `vizia_<case>.png`.

## Building Skia

`skia-bindings` downloads prebuilt Skia binaries from rust-skia's GitHub releases. The
first build here failed to download them (curl error 92, an HTTP/2 stream error). It
then fell back to building Skia from source. That build compiled, but its
bindgen output does not compile against the macOS 27 SDK's libc++ (`cannot find type
_Traits`). The same release file downloads fine over HTTP/1.1. If the download fails,
fetch it yourself and point the build at it:

```sh
curl -L --http1.1 -o /tmp/skia/skia-binaries-319323662b1685a112f5-aarch64-apple-darwin-gl-jpegd-jpege-metal-pdf-svg-textlayout.tar.gz \
  https://github.com/rust-skia/skia-binaries/releases/download/0.93.1/skia-binaries-319323662b1685a112f5-aarch64-apple-darwin-gl-jpegd-jpege-metal-pdf-svg-textlayout.tar.gz
SKIA_BINARIES_URL='file:///tmp/skia/skia-binaries-{key}.tar.gz' \
  cargo build --release --manifest-path benchmarks/vizia_compare/Cargo.toml
```

## How the harness drives Vizia

The harness drives Vizia's `BackendContext` without winit (`vizia` with default
features off). It builds the tree as `vizia_winit`'s `Application` does. Each frame
sets one signal and runs what `vizia_winit` runs before a redraw:

1. `Runtime::drain_pending_work`
2. `EventManager::flush_events`, which also runs the bindings
3. `process_style_updates`
4. `process_animations`
5. `process_visual_updates`, which runs text and layout

Then it runs the redraw: `draw` into a Skia surface, then `flush_and_submit`.

Vizia's winit backend draws through Skia's OpenGL backend into the window. Here Skia's
Metal backend draws into an offscreen 2880x1800 render target. Each frame submits to
Metal without waiting, as RUI's offscreen frames do. `draw` repaints the dirty rectangle
into a retained back surface and blits it to the target.

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 window at scale 2, 14 px
Arial, white on black. Arial is added with `add_font_mem` from
`/System/Library/Fonts/Supplemental/Arial.ttf` and set on `:root`. Vizia 0.4 is
signal-based: a view binds to a signal, and setting the signal rebuilds only what is
bound to it.

| Case | Vizia | RUI |
|---|---|---|
| `list_full` | a `ScrollView` around a `Binding` on the selected row that builds a `VStack` of 2000 rows (`HStack` 28 px with a background, two `Label`s and a stretching `Element`). Every frame the binding tears down and rebuilds all 2000 rows | 2000 `div` rows of two `text`s, laid out by taffy |
| `list_full_rows` (cached) | the rows built once; each row's background is bound to `selected.map(..)`, so only the two rows whose selection changed rebuild their binding. All 2000 memos are evaluated | the rows through `cx.rows` |
| `list_virtual_1k`, `_100k` | `VirtualList`, scrolled to the middle with the `ListEvent::Scroll` its scroll view sends; rows bind their background like `list_full_rows` | `virtual_list` |
| `text_paragraphs` | a `ScrollView` > `VStack` (padding 16, gap 8) of 200 `Label`s with `text_wrap(true)`; the edited label is bound to the revision. Vizia has no line-height property, so lines take the font's own height | `text(..).wrap()` |
| `quad_grid` | one view drawing the 12 000 cells with `Canvas::draw_rect` in `View::draw`, redrawn when the changed-cell signal is set | one `canvas` |
| `startup` | process start to the first `list_full` frame submitted, Skia's Metal context included | the same, renderer creation included |

The last frame of every case was saved and checked by eye. One difference: inside
`VirtualList` each row's `ListItem` has `Auto` width, so the time label sits mid-row,
not at the right edge. The row background still fills the width.

Both binaries count calls to their Rust global allocator. This excludes
allocations made directly by Skia's C++ code. The Metal hook in
`benchmarks/gpui_compare/gpu_time.rs` counts overlapping GPU intervals once and
attributes each buffer's added busy time to the frame that submitted it.

## Results (RUI `main` a27373b, Vizia 0.4.0, 2026-12-02)

Apple M2 Max, 96 GB, macOS 27.2.1. Three rounds, each running every case once per
side, each in its own process, the sides interleaved. The machine was shared with
other sessions' builds: the load average was 410–477 for the whole run. Instructions
and allocations are the numbers to compare. GPU time and milliseconds are shown
only as ranges.

| Case | Vizia instructions (M) | RUI instructions (M) | Vizia allocations | RUI allocations | Vizia GPU ms p50 | RUI GPU ms p50 |
|---|---|---|---|---|---|---|
| list_full | 1769–1788 | 16.98–17.08 | 222 085 | 4 077 | 0.31–0.78 | 0.15–0.24 |
| list_full_rows (cached) | 73.00–73.11 | 2.58–2.67 | 22 021 | 17 | 0.18–0.31 | 0.06–0.15 |
| list_virtual_1k | 2.22–2.42 | 0.75–0.77 | 393 | 151 | 0.22–0.26 | 0.15 |
| list_virtual_100k | 2.25–2.44 | 0.72–0.76 | 393 | 151 | 0.14–0.25 | 0.09–0.16 |
| text_paragraphs | 83.42–83.43 | 3.73–3.74 | 1 162 | 898 | 0.47 | 0.10–0.13 |
| quad_grid | 63.65–63.76 | 5.91–5.96 | 6 | 16 | 0.62 | 0.15 |

On `list_full` Vizia's footprint reached 1.7 GB after 70 frames (RUI's: 60 MB). Every
other case stayed at 69–175 MB.

| Startup, process start to first frame | Vizia | RUI |
|---|---|---|
| rounds 2 and 3 | 1685–2821 ms | 50–128 ms |
| footprint | 110 MB | 20–21 MB |

The first round of every startup stalled before `main` on both sides, so it is left
out.

## Where each is ahead

- **RUI uses fewer instructions in every case.** The gap is about 3x on the virtual
  lists, 10.7x on `quad_grid`, 22x on `text_paragraphs` and 28x on the cached rows.
- **Rebuilding 2000 rows cost Vizia the most CPU work.** Each frame used 1.77
  billion instructions (104x RUI) and 222 085 Rust allocations. Each rebuild
  creates and styles 8 000 entities and lays out their text. The footprint also
  grows to 1.7 GB. Fine-grained bindings (`list_full_rows`) cut the instruction
  count 24x, to 73 M.
- **Vizia's text is costly to change.** Changing one of 200 paragraphs costs 83 M
  instructions: text layout and the full-tree layout pass run again.
- **Vizia makes fewer Rust allocations on `quad_grid`** (6 against 16).
  Its custom `draw` paints straight into Skia's canvas.
- **RUI took 50–128 ms to start and Vizia took 1685–2821 ms** in rounds 2 and 3.
  Vizia's first frame includes building 2000 rows and Skia's Metal context.

## Not compared

The editor, resize, one-row and complex-text cases; draw calls on Vizia's side; and
Vizia as shipped, on Skia's OpenGL backend in a winit window.
