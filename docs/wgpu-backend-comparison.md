# RUI on wgpu compared with RUI on Metal

These macOS measurements compare RUI's native Metal and wgpu backends on
the same fixtures. The egui figures at the end come from a separate November
run. For a direct comparison with both renderers using wgpu and one frame
in flight, see the [egui single-frame results](egui-comparison.md#single-frame-wgpu-comparison).

```sh
cargo bench --bench compare_frame --features wgpu -- list_full
RUI_COMPARE_BACKEND=wgpu cargo bench --bench compare_frame --features wgpu -- list_full
```

Both runs are macOS: wgpu draws through Metal underneath, so the difference is wgpu's
own work plus RUI's wgpu encoder. Linux on a software Vulkan driver is in
[linux-measurement.md](linux-measurement.md); Windows (DX12) is not measured.
The wgpu side draws into a kept offscreen texture per size and redraws all of it each
frame, and once three frames are in flight waits for the oldest, as the Metal side's
`render_offscreen` does. `WgpuRenderer::render` keeps its submission index, so the
bench submits an empty batch after each frame and waits on that; it costs the wgpu
side about 0.05 M instructions and one allocation a frame. wgpu commits several command buffers a frame; its GPU time is
their sum, as on egui's side.

## Results (RUI `main` 9092930 plus the kept path buffer, 2026-12-02)

Apple M2 Max, macOS 27, three runs per case, each in its own process, with the
build before the change ("wgpu before") run interleaved with this one. Load average
250–450 (other builds were running); instructions and allocations hold up under load,
milliseconds do not. Instructions and allocations are the numbers to compare.

| Case | Metal instructions (M) | wgpu before (M) | wgpu instructions (M) | wgpu / Metal | Metal allocations | wgpu allocations before | wgpu allocations | Metal footprint (MB) | wgpu footprint (MB) |
|---|---|---|---|---|---|---|---|---|---|
| list_full | 17.07–17.15 | 17.39–17.51 | 17.41–17.46 | 1.02x | 4 077 | 4 151 | 4 153–4 154 | 59–60 | 74–75 |
| list_virtual_1k | 0.75–0.76 | 0.99–1.06 | 1.02–1.07 | 1.37x | 151 | 224 | 227 | 47–50 | 65–72 |
| text_paragraphs | 3.73 | 4.17–4.21 | 4.16–4.28 | 1.13x | 898 | 972 | 975 | 54 | 69–78 |
| quad_grid | 6.05–6.07 | 6.70–6.76 | 6.69–6.75 | 1.11x | 16 | 90 | 93 | 58–59 | 72–80 |
| resize_full | 39.33–39.37 | 39.44–39.52 | 39.49–39.82 | 1.01x | 16 088 | 16 162 | 16 162–16 164 | 55–60 | 94–102 |
| editor_scroll | 2.50 | 2.85–2.91 | 2.85–2.90 | 1.15x | 677 | 751–752 | 753–754 | 59 | 83 |
| terminal_rows | 3.11–3.13 | 3.50–3.56 | 3.48–3.52 | 1.12x | 885 | 958–959 | 961 | 54–56 | 69–78 |
| workbench_pane | 3.37–3.41 | 3.78–3.82 | 3.76–3.85 | 1.12x | 893 | 966 | 969 | 54 | 66–75 |
| workbench_full | 3.73–3.75 | 4.12–4.17 | 4.08–4.14 | 1.10x | 1 082 | 1 156 | 1 158–1 159 | 54 | 66 |
| paths | 6.79–6.88 | 17.32–17.39 | 6.31–6.37 | 0.93x | 21 | 107 | 119–120 | 194–195 | 178–181 |
| paths_icons | 5.05–5.10 | 5.77–5.80 | 5.79–5.80 | 1.14x | 98 | 182 | 185 | 106–107 | 125–133 |

Only `paths` changes in instructions; the others are within run-to-run noise. Every
case makes 2–3 more allocations a frame than before, and `paths` 12–13 more; where
they come from has not been traced (binding a second buffer and the two path writes
are the likely sources). The 2026-11-26 run, before #393 made common quads cheaper,
had wgpu `paths` at 17.65–18.27 M.

### Why paths cost 2.6x before

Both backends plan with the same `plan` code, whose path cache keeps the tiles and
edges of paths drawn again at the start of the frame's `path_tiles` and
`path_edges` (the arena). In `paths` that is about 53 000 tiles and 235 000 edges,
9.7 MB of the frame's 10.2 MB of instance data. In this run Metal copied it into a
pooled shared buffer each frame. The wgpu backend appended it to a `Vec` and, since
the frame is over the staging belt's 2 MB, handed that to `queue.write_buffer`, which
copies it again into a staging buffer it allocates for the write: about 11 M
instructions a frame went to moving those bytes.

The wgpu backend now keeps path tiles and edges in a buffer of their own across
frames. Under one arena id the planner only appends to the arena, and packing it
gives it a new id, so a frame writes only the tiles and edges after the part the
buffer already holds, including paths planned that frame and newly kept ones.

Since this comparison, Metal also reuses the unchanged prefix. Each pooled
buffer remembers its own tiles and edges. A glyph upload invalidates both,
and a change in layout can require rewriting the edges. The table above
predates this optimization.

Startup, process start to the first `list_full` frame (2026-11-26 run): Metal
34–42 ms (one run of 987 ms left out as an outlier), wgpu 36–39 ms; footprint 22 MB against 24–25 MB.

## What it shows

- **wgpu adds 10–37% to most frames** and about 77 allocations a frame. `list_full`
  and `resize_full` are the exceptions at 1–2%: their cost is layout, not drawing.
- **Paths are level.** They cost 2.6x Metal's instructions until the wgpu backend
  kept the arena's tiles and edges on the GPU; see above.
- **The wgpu footprint is 1.1–1.5x Metal's**, and level on paths. An earlier version of this bench let
  wgpu frames queue without the three-frame limit and reported 1.5–3x, varying
  run to run; that was the backlog, not the backend.
- **Startup is level.**
- **Against the other libraries, with RUI on wgpu as well:**
  - `workbench_pane` and `workbench_full` are 3.8 M and 4.1 M, still under half of
    GPUI's 8.27 M and 10.34 M.
  - egui leads `list_full` by about 5% (16.6 M against 17.4 M).
  - RUI still leads `text_paragraphs` (4.2 M against 5.4 M) and `quad_grid`
    (6.7 M against 23.1 M).
- **So drawing through Metal directly accounts for part of RUI's lead, not most of it,**
  on paths too now.
