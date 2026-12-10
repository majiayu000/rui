# Measuring RUI on Linux

This page covers Linux `compare_frame` runs of RUI's wgpu backend. The results
below use Mesa's software Vulkan driver (lavapipe).

```sh
RUI_COMPARE_BACKEND=wgpu cargo bench --locked --bench compare_frame --no-default-features --features wgpu -- list_full paths_deformed quad_grid_cached
```

`--no-default-features` is needed on Linux: the default `metal` feature pulls in
`objc2`, which refuses to compile off Apple platforms.

The bench prints its selected backend and device to stderr. Keep that line
with your results and use `vulkaninfo --summary` to identify the device and
driver. `llvmpipe` or `lavapipe` indicates a software renderer. Set
`COMPARE_WGPU_SERIAL=1` to record single-frame completion p50/p95 alongside
submission timing. Keep single-frame results separate from the default
three-frame pacing. Linux process memory and offscreen completion are separate
from device memory and window presentation.

## What the bench counts on Linux

`benches/compare_frame/process_counters.rs` reads the process on both systems:

| | macOS | Linux |
|---|---|---|
| `instructions_m` | `proc_pid_rusage` `ri_instructions`, whole process | `perf_event_open(PERF_COUNT_HW_INSTRUCTIONS)`, user space only, inherited by every thread started after `main` begins |
| `thread_instructions_m` | — | the same counter on the main thread alone |
| memory | `footprint_mb`: `ri_phys_footprint` | `private_dirty_mb`: `Private_Dirty` from `/proc/self/smaps_rollup`. It counts pages the process wrote, with no compressed memory or driver-side GPU allocations, so it is not the same number and is printed under its own name |
| CPU utilization | — | `process_cpu_percent`: CPU time of all process threads divided by wall time over the sampled loop, excluding warmup and reporting. 100% is one fully busy core; workers can take it above 100%. Serial fence waits are included; the default queue is not drained at the end of this interval |
| process age (`startup`) | `ri_proc_start_abstime` | `/proc/self/stat` start time, 10 ms resolution |
| GPU time | Metal command buffers | none |

The main-thread count exists because a software Vulkan driver runs the "GPU" work on
threads of the bench process: lavapipe's rasterizer threads do 99% of the process's
instructions. The main thread builds, lays out, paints and encodes each frame, and
submits it. That is the CPU-side cost that compares with the macOS numbers.

The CPU percentage is not system or GPU utilization. On lavapipe it includes CPU rasterization. On a physical GPU, record GPU utilization separately with a driver-appropriate sampler. The process CPU clock works independently of the instruction counter (and prints `NaN` if unavailable).

Where the counter cannot be opened, the bench prints `NaN` and says why on stderr.

## Hardware counters were not available

Neither Linux machine available exposes the CPU's instruction counter:

- **GitHub Actions `ubuntu-latest`**: an Azure VM, AMD EPYC 9V74 under Hyper-V, 4
  vCPUs, kernel 7.0 (Azure), lavapipe on LLVM 21. `perf_event_paranoid` is 4;
  with it set to -1, `perf_event_open` still fails with `ENOENT`, as it does when
  the VM has no virtual PMU.
- **Docker on this Mac (OrbStack)**: the arm64 Linux VM. Unprivileged, the
  container's seccomp profile refuses the call (`EPERM`). `--privileged` gets as far
  as the kernel, which returns `ENOENT`: Apple's hypervisor gives the VM no PMU.

So the Linux numbers below come from **callgrind**: `scripts/compare_frame_callgrind.sh`
runs each case twice under `valgrind --tool=callgrind --separate-threads=yes`, with 2
and 12 sampled frames. Startup, renderer creation and the 10 warmup frames are the
same in both runs, so the difference divided by 10 is the mean cost of one steady
frame: a mean, where the macOS table reports a median. Callgrind's `Ir` is guest
instructions executed. On arm64 this is close to retired instructions, and on x86 it
is close too, apart from `rep`-prefixed string instructions.

## Results: arm64 Linux, lavapipe, callgrind (RUI `d578736`, 2026-12-02)

Docker on OrbStack on the same M2 Max, Debian bookworm, Mesa lavapipe on LLVM 15
(128-bit), valgrind 3.19, Rust 1.99. The ISA matches the M2 Max's, so the
instruction counts are the closest Linux gets to the macOS ones. Two repeated cases
matched to 0.01 M, and three re-run with the shader cache off moved by at most 0.03 M.

macOS columns are from [the wgpu comparison](wgpu-backend-comparison.md): hardware
retired instructions for the whole process, with Metal underneath wgpu.

| Case | Linux main thread (M) | macOS wgpu (M) | Linux / macOS | macOS Metal (M) | Linux whole process (M) |
|---|---|---|---|---|---|
| list_full | 16.10 | 17.55 | 0.92x | 17.07 | 4 855 |
| list_virtual_1k | 0.60 | 1.12–1.14 | 0.53x | 0.77 | 4 893 |
| text_paragraphs | 3.56 | 4.46–4.48 | 0.80x | 3.75–3.76 | 1 481 |
| quad_grid | 5.95 | 7.86–7.89 | 0.76x | 5.87–5.88 | 5 394 |
| resize_full | 36.05 | 39.54–39.80 | 0.91x | 39.05–39.32 | 4 621 |
| editor_scroll | 2.38 | 2.93–2.97 | 0.81x | 2.49–2.50 | 5 018 |
| terminal_rows | 2.94 | 3.66–3.71 | 0.80x | 3.15–3.16 | 5 470 |
| workbench_pane | 3.22 | 4.04–4.05 | 0.80x | 3.42–3.43 | 5 746 |
| workbench_full | 3.58 | 4.39–4.42 | 0.81x | 3.75–3.77 | 5 746 |
| paths | 7.66 | 17.65–18.27 | 0.43x | 6.81 | 37 189 |

Cases without a macOS wgpu figure, Linux main thread (whole process), M:
`list_full_rows` 2.38 (4 841), `list_virtual_100k` 0.61 (4 922), `text_complex`
8.56 (2 119), `quad_grid_cached` 0.58 (5 389), `resize_virtual` 1.01 (4 639),
`list_full_one_row` 2.38 (4 841), `editor_edit` 2.35 (5 016), `paths_icons` 4.70
(12 350).

## What it shows

- **The wgpu backend's CPU-side cost on Linux is at or below its macOS cost**: 0.76–0.92x
  for every case except `list_virtual_1k` (0.53x, where 0.6 M is small enough for
  fixed per-frame costs to dominate) and `paths` (below). Part of the gap is what the macOS number includes and
  this one does not: Metal's driver threads and the kernel. So the comparison says
  the Vulkan path adds no CPU cost on the main thread over the Metal path. It does
  not say Linux is faster.
- **`paths` is the outlier: 7.7 M on Linux's main thread against 17.7–18.3 M for the
  whole process on macOS.** So most of the 2.6x that
  [the wgpu comparison](wgpu-backend-comparison.md) found for paths may be driver
  work off the main thread, rather than RUI's encoder. That is unconfirmed: the
  macOS bench cannot split by thread.
- **On the main thread, RUI on wgpu/Vulkan is close to RUI on Metal**, within about
  ±10% on most cases (`list_full` 16.1 against 17.1, `quad_grid` 5.95 against 5.88).
  This is a different measure from the macOS Metal column, which covers the whole
  process.
- **Whole-process instructions are a software-rasterizer number**: 1.5–37 G per
  frame on arm64, almost all of it lavapipe filling a 2880x1800 target. They say nothing
  about a GPU and are listed only so nobody mistakes them for RUI's cost.
- **Wall time means nothing here.** Frames on lavapipe take 16–40 ms natively on the GitHub runner
  (273 ms for `paths`), set by the software rasterizer.

## Results: x86_64 Linux, lavapipe, callgrind (RUI `7b20e68`, 2026-12-02)

GitHub Actions `ubuntu-latest`: AMD EPYC 9V74 under Hyper-V, Ubuntu 24.04, Mesa
lavapipe on LLVM 21 (256-bit), Rust stable. Two repeated cases matched to 0.02 M.

| Case | x86 main thread (M) | arm64 main thread (M) | macOS wgpu (M) | x86 whole process (M) |
|---|---|---|---|---|
| list_full | 19.14 | 16.10 | 17.55 | 506 |
| list_virtual_1k | 0.73 | 0.60 | 1.12–1.14 | 498 |
| text_paragraphs | 4.52 | 3.56 | 4.46–4.48 | 383 |
| quad_grid | 7.94 | 5.95 | 7.86–7.89 | 772 |
| resize_full | 40.54 | 36.05 | 39.54–39.80 | 505 |
| editor_scroll | 2.66 | 2.38 | 2.93–2.97 | 535 |
| terminal_rows | 3.90 | 2.94 | 3.66–3.71 | 643 |
| workbench_pane | 4.35 | 3.22 | 4.04–4.05 | 716 |
| workbench_full | 4.71 | 3.58 | 4.39–4.42 | 716 |
| paths | 8.82 | 7.66 | 17.65–18.27 | 8 526 |

Others, x86 main thread: `list_full_rows` 5.45, `list_virtual_100k` 0.77,
`text_complex` 10.54, `quad_grid_cached` 0.60, `resize_virtual` 1.21,
`list_full_one_row` 5.39, `editor_edit` 2.63, `paths_icons` 5.83.

x86 executes 1.1–1.3x the arm64 instruction count for the same work, except
`list_full_rows` and `list_full_one_row`, where it executes 2.3x (5.4 M against 2.4 M).
Re-running those on arm64 with the shader cache off gave the same 2.4 M, and why
x86 differs there is not known. The main
thread lands within ±10% of the macOS wgpu process totals, `paths` aside. The first
x86 attempt ran with Mesa's disk shader cache on, and the first case in the job
came out at −7.8 M: its 2-frame run compiled the shaders and its 12-frame run read
them from disk. The script now turns the cache off.

## Not covered

- Hardware-counter numbers on Linux. They need bare metal, or a VM with a virtual
  PMU. `cargo bench` then prints `instructions_m` and `thread_instructions_m`
  directly, with no changes.
- A real GPU on Linux, so no GPU times.
- The other comparison benches (`perf_gate`, `stress_frame`, `pointer_frame`, …) and
  the `benchmarks/*_compare` harnesses still read `proc_pid_rusage` directly; only
  `compare_frame` uses `process_counters`.
