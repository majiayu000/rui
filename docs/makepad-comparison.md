# RUI vs Makepad: Same Fixtures, Same Machine

Makepad 1.0.0 (`makepad-widgets`, `makepad-platform`, `makepad-draw` 1.0.0, from
crates.io) draws RUI's comparison fixtures on the same machine, through its own Metal
backend. The harness is `benchmarks/makepad_compare`, a crate of its own so Makepad
stays out of RUI's build:

```sh
cargo run --release --manifest-path benchmarks/makepad_compare/Cargo.toml -- list_full
cargo bench --bench compare_frame -- list_full
```

Both print one line per case in the same format. The Makepad binary runs one case per
process.

## Makepad has no offscreen frame you can call

Makepad has no headless mode. Its frames come from its own macOS event loop: an 8 ms
timer runs the `NextFrame` handlers, the draw event if anything needs redrawing, and the
Metal repaint. The harness cannot call a frame itself the way the other harnesses do.

Makepad Studio's child mode (`--stdin-loop`) renders into a texture that another
Makepad process creates and shares over an XPC service. That service is registered
with `launchctl` under `~/Library/LaunchAgents`. A harness can't stand in for the
Studio side, so this mode was not used.

What the harness does instead:

- The app opens no window. It draws into an offscreen `Pass` with a texture of its
  own, which Makepad repaints as `DrawPassMode::Texture`: no drawable and no vsync
  wait.
- Each repaint commits one Metal command buffer and does not wait for it.
- **A frame is the span from one `NextFrame` event to the next.** It includes the state
  change, the draw event, the Metal encode and commit, and what Makepad's timer tick
  does around them (signal polling, live-edit checks). Instructions are measured over
  that span. They therefore include the event loop's own cost, which the other
  harnesses don't have. The whole `list_virtual_*` frame is 2.0 M instructions, so that
  overhead is at most 2.0 M.
- **Milliseconds are not reported:** frames are paced by the timer.

Makepad reads frames back only for Studio, so the frames were not saved as images.
The harness instead reports the draw calls and instances in the pass's draw list each
frame. Those counts confirm the work is drawn:

| Case | draw calls | instances |
|---|---|---|
| `list_full` | 4 | 64 551: all 2000 row backgrounds and their glyphs |
| `list_virtual_100k` | 4 | 1 191: about 33 rows |
| `text_paragraphs` | 2 | 65 095: glyphs of all 200 paragraphs |
| `quad_grid` | 1 | 12 000 |

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 view at scale 2 (the pass
size and a dpi override of 2), white text on black. Text is Arial loaded from
`/System/Library/Fonts/Supplemental/Arial.ttf` in the `live_design!` text style, at
10.5 pt, which is 14 px: Makepad sizes text in points at 96 dpi.

Makepad is retained widgets drawn immediately: a redraw walks the draw list again and
re-emits every instance in it. The harness mutates a widget only when its data
changes, as a Makepad app does.

| Case | Makepad | RUI |
|---|---|---|
| `list_full` | a `FlatList` drawing 2000 `Row` widgets (a `View` 28 px tall with a background, two `Label`s and a `Filler`) from a template. Labels are set once; the two rows whose selection changed get their background through `apply_over`. The whole list is redrawn every frame | 2000 `div` rows of two `text`s, laid out by taffy |
| `list_full_rows` | not measured: Makepad has no row-level cache short of giving each row its own draw list | the rows through `cx.rows` |
| `list_virtual_1k`, `_100k` | `PortalList` over the range, `set_first_id_and_scroll` to the middle; each visible row's texts and background are set as it is drawn | `virtual_list` |
| `text_paragraphs` | a `FlatList` (padding 16, spacing 8) of 200 `Label`s, width `Fill`, `line_spacing: 1.4`. The edited label gets `set_text` every frame | `text(..).wrap()` |
| `quad_grid` | one widget drawing 12 000 `DrawColor` rects with `draw_abs`, the changed cell white | one `canvas` |
| `startup` | Makepad's `Startup` event to the `NextFrame` after the first frame was committed. This includes up to one 8 ms tick | process start to first `list_full` frame submitted |

GPU time comes from `benchmarks/gpui_compare/gpu_time.rs` on both sides. Each frame
commits one Makepad command buffer.

## Results (RUI `main` a27373b, Makepad 1.0.0, 2026-12-02)

Apple M2 Max, 96 GB, macOS 27.2.1. Three rounds, each running every case once per
side, each in its own process, the sides interleaved. The machine was shared with
other sessions' builds: the load average was 410–477 for the whole run. Instructions
and allocations are the numbers to compare; they moved by under 3.5% between rounds.
GPU time is shown only as a range.

| Case | Makepad instructions (M) | RUI instructions (M) | Makepad allocations | RUI allocations | Makepad GPU ms p50 | RUI GPU ms p50 |
|---|---|---|---|---|---|---|
| list_full | 78.08–78.35 | 16.98–17.08 | 20 | 4 077 | 0.19–1.21 | 0.15–0.24 |
| list_virtual_1k | 2.00 | 0.75–0.77 | 86 | 151 | 0.15 | 0.15 |
| list_virtual_100k | 2.00–2.07 | 0.72–0.76 | 86 | 151 | 0.10–0.15 | 0.09–0.16 |
| text_paragraphs | 59.54–59.55 | 3.73–3.74 | 99 | 898 | 0.20–0.33 | 0.10–0.13 |
| quad_grid | 7.58–7.61 | 5.91–5.96 | 15 | 16 | 0.13–0.14 | 0.15 |

Footprint at the end of the samples was 92–176 MB for Makepad and 47–60 MB for RUI.

| Startup | Makepad | RUI |
|---|---|---|
| process start to first frame, rounds 2 and 3 | 403–426 ms | 50–128 ms |
| footprint | 111–160 MB | 20–21 MB |

The first round of every startup stalled before `main`, so it is left out. Makepad's
`Startup` event to its first frame took 87–167 ms. The rest of its startup is before
`Startup`: building the live registry and parsing the `live_design!` DSL. Shaders are
compiled at the first draw.

## Where each is ahead

- **RUI uses fewer instructions in every case.** The gap is 4.6x on `list_full`, 16x on
  `text_paragraphs` and 2.7x on the virtual lists (Makepad's span includes its timer
  tick). On `quad_grid` it is 1.28x: Makepad's `draw_abs` loop is close to RUI's canvas.
- **Makepad never culls.** It draws every row and every paragraph's glyphs each frame,
  on screen or not: 64 551 instances on `list_full` against RUI's 1 033. That is
  where its instructions go on the two long cases.
- **Makepad allocates less.** On `list_full` it makes 20 allocations against 4 077, on
  `text_paragraphs` 99 against 898, and on the virtual lists 86 against 151. On
  `quad_grid` they are level. Makepad reuses its widgets and instance buffers across
  frames. RUI's plain case rebuilds its element tree.
- **GPU time is close.** Makepad's single pass is in RUI's range on every case.
- **RUI starts faster:** 50–128 ms against 403–426 ms, with less memory.

## Not compared

The editor, resize and complex-text cases; a cached list (`View { optimize:
DrawList }` per row) on Makepad's side; Makepad's git `main`, which has moved far past
1.0.0; and Makepad in a window, where `nextDrawable` blocks on vsync.
