# RUI vs Floem: Same Fixtures, Same Machine

Floem 0.2.0, the latest release, draws RUI's comparison fixtures through its default
renderer, vger (`floem_vger_renderer` 0.2.0, wgpu 22, Metal), on the same machine. The
harness is `benchmarks/floem_compare`, a crate of its own so Floem stays out of RUI's
build:

```sh
cargo run --release --manifest-path benchmarks/floem_compare/Cargo.toml -- list_full
cargo bench --bench compare_frame -- list_full
```

Both print one line per case in the same format. The Floem harness runs one case per
process and opens a window.

Floem's `main` branch (last commit 2026-09-24) is 22 months newer than 0.2.0 and has a
`floem::headless` harness, but that harness runs only update, style and layout. It does
not paint, so it would not change the setup below.

## Floem cannot draw offscreen: measured in a real window

Floem 0.2's renderer is created on a window's wgpu surface, and its window handle is
private to the crate, so there is no offscreen path. The harness opens a real 1440x900
window (scale 2 on this machine's built-in Retina display) and runs Floem's own event
loop. A Floem frame is:

1. the change, made by a timer,
2. Floem's update, style, layout and paint passes,
3. vger's encode and submit to the surface texture,
4. the surface present, which waits for the display.

A frame is measured from one paint to the next. A 1x1 probe view, painted last in the
window, marks each paint and schedules the next change with `exec_after(0)`. The timer,
the change and every pass that follows count to the next frame.

This is not the setup RUI's side uses. RUI's frames are offscreen and leave out the
event loop and present. Floem's instructions therefore include work RUI's do not: the
winit event loop, the timer and the present. Floem's wall time is bound by the display
refresh (8.3 ms, 120 Hz) and is not compared.

**Floem's frames were not checked by eye.** Floem cannot read its frame back, and the
screenshot tools on this machine lack Screen Recording permission. `COMPARE_HOLD=1`
keeps the window open on the last frame so it can be checked by hand.

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 window at scale 2, 14 px
Arial on both sides (Floem's labels name the system's Arial).

Floem is fine-grained reactive. Views are built once. A change sets a signal, and only
the closures that read it run again. There is no way to rebuild the whole view each
frame short of a `dyn_container`, so Floem's cases are its idiomatic retained versions.

| Case | Floem | RUI |
|---|---|---|
| `list_full` | `scroll` > `v_stack_from_iter` of 2000 rows. A row is an `h_stack` of two `text`s, 28 px, `justify_between`, whose background style reads the row's own `RwSignal<bool>`. A frame flips two of them | `list_full`: 2000 `div` rows rebuilt each frame. `list_full_rows`: one view per row, only the two changed rows render again |
| `list_virtual_1k`, `_100k` | `virtual_stack` with a fixed 28 px item size, in a `scroll` scrolled to the middle with `scroll_to`. Row backgrounds read a memo of the selected index | `virtual_list` |
| `text_paragraphs` | `scroll` > `v_stack_from_iter` (padding 16, gap 8) of 200 wrapping labels, line height 1.4. Paragraph 3 is a `label` whose text closure reads the turn signal; the rest are static `text`s | `text(..).wrap()`, rebuilt each frame |
| `quad_grid` | a custom view whose `paint` fills all 12 000 cells, the changed one white. An effect requests its paint each frame. Floem 0.2 has no canvas view | one `canvas` painting all 12 000 cells each frame |
| `empty` | the window with no fixture, for Floem's per-frame overhead | none |
| `startup` | process start to the end of the first paint's frame (window, device and renderer creation included) | process start to the first offscreen frame submitted |

Instructions are the whole process's, allocations are counted by each binary's
allocator, and GPU time comes from `benchmarks/gpui_compare/gpu_time.rs` on both sides,
summed over the command buffers committed between two paints.

## Results (RUI `main` a27373b, Floem 0.2.0, 2026-12-02)

Apple M2 Max, macOS 27.2.1, built-in Liquid Retina XDR display at 120 Hz. Three
rounds; each round ran every case once per side (RUI, Masonry, Freya, Floem), each in
its own process. The machine was shared with other builds: load average 284–352
(1 min) and about 420 (5 min) for the whole run. Instructions and allocations moved by
under 5% between rounds and are the numbers to compare.

| Case | Floem instructions (M) | RUI instructions (M) | Floem allocations | RUI allocations | Floem GPU ms p50 | RUI GPU ms p50 |
|---|---|---|---|---|---|---|
| list_full | 7.66–7.74 | 16.97–17.00 | 564 | 4 077 | 2.64–2.69 | 0.15 |
| list_full (RUI `list_full_rows`) | 7.66–7.74 | 2.59–2.63 | 564 | 17 | 2.64–2.69 | 0.07–0.11 |
| list_virtual_1k | 8.48–8.51 | 0.67–0.76 | 3 377 | 151 | 2.15–2.66 | 0.10–0.15 |
| list_virtual_100k | 8.53–8.59 | 0.74–0.77 | 3 377 | 151 | 1.19–2.69 | 0.05–0.12 |
| text_paragraphs | 13.20–13.23 | 3.74–3.78 | 1 826 | 898 | 2.05–2.07 | 0.13–0.21 |
| quad_grid | 9.26–9.72 | 5.90–5.93 | 82 | 16 | 2.61–2.68 | 0.15 |
| `empty` (Floem only) | 2.14–2.15 | | 70 | | 1.82–1.85 | |

`empty` is the same window with no fixture: the probe requests each frame itself. It is
what Floem's event loop, timer, paint pass over an empty tree and present cost, and it
is the part of Floem's numbers that RUI's offscreen frames leave out. It was run
separately after the three rounds (three runs, load average 86–96), so its numbers are
not interleaved with the others.

Net of `empty`, Floem's frames cost:

| Case | Floem net instructions (M) | RUI instructions (M) | Floem net allocations | RUI allocations |
|---|---|---|---|---|
| list_full | 5.5–5.6 | 17.0 (full rebuild), 2.6 (`list_full_rows`) | 494 | 4 077, 17 |
| list_virtual_1k, _100k | 6.3–6.5 | 0.67–0.77 | 3 307 | 151 |
| text_paragraphs | 11.1 | 3.74–3.78 | 1 756 | 898 |
| quad_grid | 7.1–7.6 | 5.90–5.93 | 12 | 16 |

| Startup and memory | Floem (window) | RUI (offscreen) |
|---|---|---|
| process start to first frame, three runs | 421–1805 ms | 48–170 ms |
| footprint at startup | 176–177 MB | 20–22 MB |
| footprint after `list_full` | 268–269 MB | 59–60 MB |

Startup is not like for like: Floem's includes creating and showing a window.

## Where each is ahead

Comparing Floem's frames net of `empty` with RUI's:

- **Floem beats RUI's full rebuild on `list_full`**: 5.5 M instructions against 17.0 M,
  and 494 allocations against 4 077. Floem never rebuilds the list; a frame restyles
  two rows. Even gross, with its event loop and present, Floem is at 7.7 M.
- **Against RUI's retained list (`list_full_rows`), RUI is ahead by 2.1x** in
  instructions (2.6 M against 5.5 M) and allocates 17 against 494.
- **RUI is ahead on the virtual lists (about 9x), `text_paragraphs` (3.0x) and
  `quad_grid` (1.2–1.3x)** in instructions. On the virtual lists Floem allocates 3 307
  a frame against RUI's 151. On `quad_grid` the two are close in both.
- **GPU time is higher on Floem.** The empty window alone takes 1.8 ms of GPU time, and
  the fixtures add 0.2–0.9 ms more. RUI's offscreen frames take 0.05–0.21 ms and have no
  present.
- **RUI uses far less memory**: 59–60 MB against 268–269 MB after `list_full`, 20–22 MB
  against 176–177 MB at startup. Floem's includes the window and its drawables (the
  empty window: 112–115 MB).

## Not compared

A Floem version that rebuilds the
whole list through `dyn_container`; Floem's `main` branch; `text_complex`, the editor,
resize and one-row cases; draw calls. Floem's frames were not checked by eye.
