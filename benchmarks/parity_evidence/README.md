# Apple rendering comparison evidence

The frozen source trees and scripts below reproduce the source used for the
measurements in [#393](https://github.com/majiayu000/rui/pull/393) and
[#402](https://github.com/majiayu000/rui/pull/402). Tests used an Apple M2 Max,
macOS 27.2.1, Rust 1.99.1 and an offscreen 2880×1800 target. Runs were
interleaved and sampled 60 frames after warmup. The files record the
statistics from each individual run.

| Workload | RUI reference | RUI candidate | Peer |
|---|---|---|---|
| Aligned iced queue depths | `2184c455ce0a1724305917381c9632e5cf5f09a0`, retained quad upload only | `b7f5fa8` from #393 | iced 0.14.0, wgpu 27 |
| Aligned egui single frame | `a27373b27b2a0a72c3bb7e0047b5764da6b80bbf` | `c66605af911c8141be89473f5aa67e3a49faf1d9`, combined runtime tree | egui 0.37.0, wgpu 30 |

## Iced
Create a clean worktree for each RUI revision. Run
`python3 path/to/match_iced_harness.py path/to/worktree` once per worktree.
It adds the benchmark-only queue controls to the two comparison programs.
Build each from its own target directory so the binaries cannot share a
cached RUI artifact.

```sh
RUI_COMPARE_BACKEND=wgpu COMPARE_QUEUE_DEPTH=3 COMPARE_SAMPLES=60 COMPARE_GPU_REDRAWS=0 \
  cargo bench --locked --bench compare_frame --features wgpu -- quad_grid_cached quad_grid list_full
COMPARE_QUEUE_DEPTH=3 cargo run --locked --release \
  --manifest-path benchmarks/iced_compare/Cargo.toml -- quad_grid_cached quad_grid
```

Repeat at depths 1 and 3 and alternate which binary runs first. Set
`COMPARE_RAW=1` to print each sampled frame. [Per-run records](iced-rounds.txt).

## egui
Apply the benchmark files from [#402](https://github.com/majiayu000/rui/pull/402)
to both RUI worktrees before using its single-frame comparison command. For
example, fetch the PR and apply its benchmark diff:

```sh
git fetch origin refs/pull/402/head
git diff a27373b FETCH_HEAD -- benches/compare_frame.rs benches/compare_renderer/mod.rs \
  benchmarks/egui_compare/src/main.rs | git -C path/to/worktree apply
```

The same change aligns row styling and queue policy. Run the commands in
[`docs/egui-comparison.md` from #402](https://github.com/majiayu000/rui/pull/402/files).
The per-run files encode the mode as `0` for the default queue and `1` for
a single frame in flight. [Per-run records](egui-rounds.txt).
