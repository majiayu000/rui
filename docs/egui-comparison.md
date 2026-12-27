# RUI vs egui: Same Fixtures, Same Machine

egui 0.37 draws RUI's comparison fixtures through `egui_wgpu` 0.37 (wgpu 30, Metal)
on the same machine. The harness is `benchmarks/egui_compare`, a crate of its own so
egui stays out of RUI's build:

```sh
cargo run --release --manifest-path benchmarks/egui_compare/Cargo.toml -- list_full
cargo bench --bench compare_frame -- list_full
```

Both print one line per case in the same format.

## Fixtures

The fixtures are `benches/compare_frame.rs`'s: a 1440x900 window at scale 2, 14 px
Arial on both sides (egui loads `/System/Library/Fonts/Supplemental/Arial.ttf`, RUI's
default face). Each frame changes one thing, then egui runs the UI, tessellates,
uploads and draws into an offscreen texture and submits without waiting, as RUI's
offscreen frames do.

| Case | egui | RUI |
|---|---|---|
| `list_full` | `ScrollArea` of 2000 rows; each row allocates 28 px and paints its background and two texts with `Painter` | 2000 `div` rows of two `text`s, laid out by taffy |
| `list_virtual_1k`, `_100k` | `ScrollArea::show_rows`, scrolled to the middle | `virtual_list` |
| `text_paragraphs` | 200 wrapped `Label`s, margin 16, spacing 8 | `text(..).wrap()` |
| `quad_grid` | 12 000 `Painter::rect_filled` | one `canvas` |
| `startup` | process start to the first `list_full` frame submitted, device creation included | the same, renderer creation included |

The egui rows paint with `Painter` rather than nesting `Label`s in layouts: that is
egui at its cheapest, so its row numbers are a lower bound for egui.

Instructions are the whole process's, allocations are counted by each binary's
allocator, and GPU time comes from `benchmarks/gpui_compare/gpu_time.rs` on both
sides. The Metal hook attributes each command buffer to the frame that submitted
it and counts overlapping busy intervals once.

## Single-frame wgpu comparison

Use this mode to compare the two wgpu renderers with the same number of frames in
flight. Each submits the full frame and waits for the queue before building the
next frame. RUI skips the extra empty submission it uses as a fence in its
default pipelined wgpu benchmark. egui's default benchmark polls without an
in-flight limit. Use the same `COMPARE_SAMPLES` on both sides (60 by default).
Both warm up with 10 frames. The serial mode excludes saturated redraws and
does not apply to startup or native Metal.

```sh
COMPARE_WGPU_SERIAL=1 RUI_COMPARE_BACKEND=wgpu \
  cargo bench --locked --features wgpu --bench compare_frame -- list_full
COMPARE_WGPU_SERIAL=1 \
  cargo run --locked --release --manifest-path benchmarks/egui_compare/Cargo.toml -- list_full
```

`ms_p50` and `ms_p95` measure the CPU build through submission without the final
blocking wait. `completion_ms_p50` and `completion_ms_p95` include the CPU work,
submission, and device poll until completion. Poll scheduling influences these
values. `gpu_ms_p50` and `gpu_ms_p95` measure Metal busy time, and `gpu_frames`
reports the number of captured frames. These are offscreen runs.

### Checking the list selection

Both virtual lists start at the middle row and cycle the selection through
32 fully visible rows. Set item spacing to zero before calling `show_rows`.
egui 0.37 adds the parent UI's default 3 points to the 28-point row height
when it chooses the range. Clearing spacing inside the callback was too late.
At a scroll offset of 1,400,000 points the first row was 45,161, leaving the
selection at 50,000–50,031 offscreen. The same error affected the 1,000-row
case. The November 26 and December 2 tables below omit those comparisons.

```sh
cargo test --locked --release --manifest-path benchmarks/egui_compare/Cargo.toml
mkdir -p list-captures
COMPARE_SAMPLES=20 EGUI_COMPARE_PNG=list-captures \
  cargo run --locked --release --manifest-path benchmarks/egui_compare/Cargo.toml -- \
  list_virtual_1k list_virtual_100k list_full
```

After 10 warmup frames and 20 samples, the highlighted task numbers are
529, 50029 and 29 respectively. In all three 2880×1800 captures the highlight
spans pixel rows 1624–1679. With 22 and 23 samples the virtual lists show the
last fully visible row and then wrap to the first. `RUI_COMPARE_PNG` saves
`list_full` on the RUI side. Both renderers center white Arial text vertically
in each row. Text rasterization may differ.

### Apple M3 Max, macOS 26.5.1, corrected lists

On 2026-12-26, RUI `a7fcf72` used wgpu 30.0.2 and the corrected egui 0.37.0
harness used wgpu 30.0.1. Each cell is the median of five single-frame runs
with 60 samples per process. Each case ran in a fresh process, alternating
which renderer ran first between rounds. Captures were taken separately.
The one-minute system load was 27 at the start and 24 at the end.
[Per-process results](https://github.com/majiayu000/rui/blob/75a27ea48bf67e904675af6de71bb0d64c23d226/benchmarks/egui_compare/lists-2026-12-26.csv)
are in execution order.

| Case | Renderer | CPU instructions (M) | Allocations | CPU submission p95 (ms) | GPU p50 (ms) | Completion p95 (ms) |
|---|---|---:|---:|---:|---:|---:|
| list_virtual_1k | RUI | 0.70 | 218 | 0.132 | 0.274 | 0.832 |
| list_virtual_1k | egui | 0.94 | 306 | 0.205 | 0.337 | 1.108 |
| list_virtual_100k | RUI | 0.71 | 218 | 0.141 | 0.276 | 1.000 |
| list_virtual_100k | egui | 0.95 | 306 | 0.192 | 0.343 | 0.954 |
| list_full | RUI | 15.51 | 4144 | 1.287 | 0.273 | 2.051 |
| list_full | egui | 15.61 | 12097 | 1.331 | 0.327 | 2.191 |

RUI used fewer instructions and allocations in every virtual-list run.
The completion p95 ranges overlapped for all three cases. For 100,000 rows
they were 0.787–1.091 ms for RUI and 0.914–1.274 ms for egui.

### Apple M2 Max, macOS 27.2.1

Five interleaved processes per renderer on 2026-12-02, 60 sampled frames per
process. Each cell is the median of the five corresponding run statistics.
RUI used wgpu 29.0.4 and egui 0.37.0 used wgpu 30.0.1.
The RUI baseline is `a27373b`. The public optimization snapshot
[`c66605a`](https://github.com/majiayu000/rui/commit/c66605af911c8141be89473f5aa67e3a49faf1d9)
has the same source tree as the measured build. It includes the layout and
renderer changes from #393 and #394. All three were measured with the
single-frame protocol and matching row styles. See the
[reproduction steps and per-run results](https://github.com/majiayu000/rui/tree/992d8d7ee0b89b51d68aecfb0bd5d9d4b91cc8f0/benchmarks/parity_evidence).
Skip the archive's `list_virtual_100k` results. That revision still selected
an offscreen row in egui.

| Case | Build | CPU instructions (M) | CPU submission p95 (ms) | GPU p50 (ms) | Completion p95 (ms) |
|---|---|---:|---:|---:|---:|
| list_full | RUI baseline | 17.12 | 1.197 | 0.285 | 3.647 |
| list_full | RUI snapshot | 14.49 | 1.131 | 0.284 | 3.400 |
| list_full | egui | 14.65 | 1.404 | 0.321 | 2.872 |
| quad_grid | RUI baseline | 7.08 | 0.696 | 0.526 | 3.320 |
| quad_grid | RUI snapshot | 6.30 | 0.486 | 0.158 | 1.977 |
| quad_grid | egui | 21.94 | 2.004 | 0.393 | 3.416 |

The full-list GPU median ranged from 0.282 to 0.284 ms on the RUI snapshot and
0.320 to 0.322 ms on egui. egui had a lower median completion p95 for the
full list. The completion measurement includes the backend's wait.
Full-list captures at 2880×1800 showed the same selection and readable white
labels on each renderer. The default and single-frame captures were byte
identical within each renderer, and the two RUI builds produced identical
captures. This data covers offscreen rendering on one GPU.

## Results (RUI `main` 29544b1, egui 0.37.0, 2026-11-26)

Apple M2 Max, macOS 27, three runs per case, each in its own process, the two sides
interleaved. The machine was compiling at the same time (load average 50–150), so
instructions and allocations are the numbers to compare; GPU time moved by up to 2x
between runs and is shown only as a range.

| Case | egui instructions (M) | RUI instructions (M) | egui allocations | RUI allocations | egui GPU ms p50 | RUI GPU ms p50 |
|---|---|---|---|---|---|---|
| list_full | 16.56–16.69 | 16.95–16.96 | 12 097 | 4 077 | 0.32 | 0.15 |
| text_paragraphs | 5.44–5.46 | 3.78–3.80 | 941 | 898 | 0.10–0.17 | 0.06–0.13 |
| quad_grid | 23.08–23.18 | 5.91–5.92 | 101 | 16 | 0.39 | 0.09 |

RUI's first frame of each case costs far more than its steady frames
(`cold_instructions_m`: 166–170 M on `list_full`, 125 M on `text_paragraphs`); egui
reports no cold frame, so this is not compared.

Startup was not rerun under this load. The last measurement (RUI 27a9be7):

| Startup, process start to first frame | egui | RUI |
|---|---|---|
| five warm runs, interleaved | 35.9–57.6 ms | 60.1–74.8 ms |
| footprint | 28 MB | 25–30 MB |

## What the November runs showed

- **`list_full` is level** in instructions (16.6 M against 17.0 M); RUI allocates 3x
  less. At 27a9be7 egui was 1.4x ahead.
- **RUI is ahead on `text_paragraphs`**, by 1.4x in instructions. At 27a9be7 egui was
  1.9x ahead. GPU time was too noisy in this run to call.
- **RUI used fewer instructions on `quad_grid`** (5.9 M vs 23.1 M). egui
  tessellates every rectangle into triangles each frame.
- **egui started faster** at the last startup measurement, about 37 ms against 60 ms.

## Not compared yet

The editor, resize and one-row cases; draw calls on egui's side; and a `Label`-based
row for egui, which would cost it more than the `Painter` rows here.

## Complex text: `text_complex`

`text_paragraphs` is Latin only. `text_complex` uses the same layout (200 wrapped
paragraphs of 8 to 127 words, 14 px, one paragraph changed each frame) with words of
seven kinds. Both sides take them from `benchmarks/complex_text.rs`:

- Latin
- Simplified Chinese
- Arabic, right to left and joined
- Devanagari with conjuncts: क्षत्रिय, विद्यालय, संस्कृत, हिन्दी
- Thai, with no spaces between its words
- emoji: a ZWJ family, a flag, a skin tone, a face
- Arabic with digits in brackets, a right-to-left run inside left-to-right text

Any seven words in a row include one of each kind.

```sh
RUI_COMPARE_PNG=/tmp cargo bench --bench compare_frame -- text_complex
EGUI_COMPARE_PNG=/tmp cargo run --release --manifest-path benchmarks/egui_compare/Cargo.toml -- text_complex
```

The `*_COMPARE_PNG` variables save the last frame as `/tmp/rui_text_complex.png` and
`/tmp/egui_text_complex.png`.

### Fonts

Both sides use the same macOS faces. Every character takes the first face in this
list that has it:

| Script | Face | File |
|---|---|---|
| Latin, Arabic | Arial | `Supplemental/Arial.ttf` |
| Chinese | Hiragino Sans GB W3 | `Hiragino Sans GB.ttc` #0 |
| Devanagari | Kohinoor Devanagari Regular | `Kohinoor.ttc` #0 |
| Thai | Thonburi (ThonburiUI) | `ThonburiUI.ttc` #0 |
| Emoji | Apple Color Emoji | `Apple Color Emoji.ttc` #0 |

RUI's fallback picks these faces by itself (see
`devanagari_and_thai_take_the_system_faces`). egui gets them as an explicit chain, and
is built with `epaint/color_fonts` so emoji are drawn in color. egui reads the 180 MB
emoji file into memory, which is why its footprint is about 310 MB. RUI maps the file.

Line height differs between the two. RUI uses 1.4 × 14 px. egui uses the row height
from the fonts' own metrics.

### Correctness

Checked by eye against a CoreText rendering of the same strings (`NSAttributedString`,
Arial with system fallback).

| Check | RUI `main` | RUI this branch | egui 0.37 |
|---|---|---|---|
| Arabic joined | yes | yes | yes |
| Arabic right to left, digits left to right, brackets mirrored | yes, matches CoreText | yes | **no**: there is no bidi. A font run is shaped right to left as a whole, so `2024` is drawn `4202` and the space before a run moves to its end |
| RTL run inside LTR, first line of a paragraph | correct | correct | wrong (as above) |
| RTL run inside LTR, a wrapped line that starts with Arabic | **wrong**: the line is reordered as a right-to-left paragraph | yes: the line is laid out at its paragraph's level | wrong |
| Devanagari conjuncts | **partly**: falls back to Arial Unicode, which leaves न्द as न् + द | yes (Kohinoor) | yes |
| Thai | drawn in Arial Unicode | Thonburi, as CoreText | Thonburi |
| Thai line breaks | only at spaces; a Thai run with no spaces is one unbreakable word (no dictionary breaking, no UAX #14) | between dictionary words (ICU4X) | same as RUI `main` (spaces, CJK, then any character) |
| Fallback faces at the right size | **no**: sizes are descent-to-ascent heights, so Chinese is 12% larger than Latin and Devanagari 20% smaller | yes: fallback faces get the requested face's em | yes |
| Color emoji, ZWJ family as one glyph, flag, skin tone | yes | yes | yes, with `color_fonts` |
| Tofu | none | none | none |

Wrapped lines and bidi: each wrapped line is shaped as text on its own. It used to
take its base direction from its own first strong character, so a line of an LTR
paragraph that started with an Arabic word was laid out right to left. Now the wrap
resolves each paragraph's base direction (rules P2 and P3) and every `TextLine` carries
it. `TextRequest`, `Primitive::Text` and `GlyphResourceKey` carry a `BaseDirection`,
and the measure, wrap and shape caches key on it. A line's levels are resolved at its
paragraph's level from the line's own text. That differs from the full paragraph only
where a weak or neutral character next to a line break would take its level from the
previous line, or where an embedding or isolate spans a break.

Thai, Lao, Khmer and Myanmar lines break between words found in ICU4X's dictionaries
(`icu_segmenter`, `LineSegmenter::new_dictionary`). Only runs of those scripts reach the
segmenter. Other text pays one `is_ascii` or character scan per wrap miss. The
dictionaries add 1.06 MiB to a stripped release binary (`hello_world`: 5.30 to 6.36
MiB). The LSTM models are smaller (+0.36 MiB) but cost 18 M instructions a frame on
`text_complex`, more than the whole frame without them.

### Results

Apple M2 Max, macOS 26.5. Three interleaved rounds, each case in its own process.
Load average was 20–44 (1 min) and 76–153 (5 min) while other jobs ran. The
instruction and allocation counts varied by under 1% between rounds.

This complex-text table predates the [GPU timing fix](https://github.com/majiayu000/rui/commit/4b78d2901874d198a6cacb4583873c5ff29c6225).
Grouping buffers by completion order could undercount egui's GPU time. Use the
instruction and allocation columns for this comparison.

| `text_complex` | instructions (M) | allocations | GPU ms p50 | wall ms p50 | footprint (MB) |
|---|---|---|---|---|---|
| egui 0.37 | 15.29–15.42 | 3 078 | 0.133–0.139 | 1.18–1.25 | 308–315 |
| RUI `main` + fixture | 15.74 | 3 013 | 0.152–0.153 | 1.13–1.22 | 72–75 |
| RUI after the font fixes, before the classify fix | 17.45–17.47 | 3 157 | 0.117–0.158 | 1.42–1.79 | 76 |
| RUI with the classify fix | 15.57–15.60 | 3 157 | 0.157 | 1.20–1.25 | 73–76 |
| RUI this branch: bidi and Thai fixes, default-instance faces | 14.54–14.58 | 3 183 | 0.092 | 1.08 | 77 |

`text_paragraphs` did not move: RUI 4.98–4.99 M instructions and 908 allocations,
against 4.97–4.99 M before the bidi and Thai fixes. egui was 5.36–5.39 M.

On complex text, RUI now uses about 5% fewer instructions than egui, with bidi and
dictionary line breaking, which egui does not have, and about 3% more allocations.

The profile (`sample`, 30 000 frames) shows where RUI's frame goes. 63% is the changed
paragraph being shaped again for layout, and 16% is the same paragraph's lines being
shaped for drawing. Two hotspots were found:

- `char::is_alphabetic` took 14% of the frame. Cluster classification called it up to
  three times per character. It now reads the bidi class first, which saves 1.9 M
  instructions.
- ThonburiUI is a variable font without `HVAR`. For every glyph advance, ttf-parser
  decodes the outline and applies `gvar`, even at the default coordinates. That cost
  about 7% of the frame. RUI never sets variation coordinates, so such a face (variable,
  no `HVAR`, no `CFF2`) is now parsed without its variation tables, and advances come
  from `hmtx`. A test checks that every ThonburiUI glyph keeps its advance and box. This
  saves 1.2 M instructions a frame. The static faces in
  `Supplemental/Thonburi.ttc` are AAT (`morx`) only and cost far more under rustybuzz:
  26 M instructions. Sukhumvit Set is cheaper, at 14.2 M, but its Thai is loopless
  and does not look like the system's.

GPUI was not run for this fixture. `run.sh` builds Zed at a pinned revision, a long
build. The Zed checkout under `mooring/.deps` is at a different revision (1.24.3) and
has local changes. The machine's load was also above 100 for most of the session.
