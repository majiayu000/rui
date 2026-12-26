# Cached grid frame tails and macOS presentation

Keep the wgpu 30.0.2 upgrade in [#463](https://github.com/majiayu000/rui/pull/463).
At three frames in flight it cut the time spent waiting for older submissions
and beat iced 0.14.0 on offscreen frame p95 on both Macs. In a visible window
the display interval stayed at the screen's refresh period. This resolves the
presentation question in [#389](https://github.com/majiayu000/rui/issues/389).

## Visible window

The [probe](../benchmarks/grid_present/run.py) draws the existing 200 × 60
cached grid with one moving white cell. RUI's `WindowSurface::present` renders
through a retained target to a 2880 × 1800 drawable. Core Animation scales it
into a 288 × 180 point, click-through panel. The panel stays visible without
taking key status or activating the app. The probe checks AppKit occlusion,
the window's own on-screen flag and the display state. Each drawable records
its Metal `presentedTime`. A zero time counts as missing.

On 2026-12-26 each combination ran in five separate processes, alternating
versions and reversing depth order each round. Each run warmed up for 20 frames
and measured 120. The table shows medians of per-run p95 values in milliseconds.
Depth caps outstanding render submissions. The layer kept three drawables with
display sync enabled at both depths.

| Mac and display | Depth | Interval, 29 → 30 | Frame start to display, 29 → 30 | Render callback, 29 → 30 | Callback after present, 29 → 30 |
| --- | ---: | ---: | ---: | ---: | ---: |
| M2 Max, 120 Hz | 1 | 8.336 → 8.336 | 40.464 → 40.413 | 10.062 → 9.831 | 10.062 → 15.894 |
| M2 Max, 120 Hz | 3 | 8.336 → 8.336 | 40.367 → 40.313 | 16.478 → 16.414 | 16.478 → 16.415 |
| M3 Max, 60 Hz | 1 | 16.668 → 16.668 | 65.504 → 65.457 | 19.563 → 19.545 | 19.564 → 32.024 |
| M3 Max, 60 Hz | 3 | 16.668 → 16.668 | 65.537 → 65.512 | 34.772 → 34.001 | 34.773 → 34.002 |

All 4,800 measured frames in this pass had positive, increasing display times.
640 of 800 warmup frames did. Five intervals exceeded 1.5 times their run's
median. The frame clock starts before waiting for the oldest real render
submission, so it includes drawable acquisition and queueing. The two callback
columns use that same clock. One stamps RUI's own completion callback, the other
registers a callback after presentation has been queued. At depth one the latter
got slower on both Macs in this pass. Callback delivery depends on when wgpu
gets polled. A repeat on the M3 Max measured 18.348 → 18.008 ms for that
callback, so the increase did not reproduce consistently. All 2,400 measured
frames in the repeat displayed, with interval p95 at 16.668 ms.

An earlier pass recorded only the callback after present. Both screens reported
120 Hz in that pass. All 4,800 measured frames displayed, with interval p95
within 8.335–8.338 ms across the eight group medians. The display settings
were left unchanged. The [per-run CSV](../benchmarks/grid_present/results.csv)
keeps that pass as `window_post_only`, the table's pass as `window` and the
M3 Max repeat as `window_repeat`.

## Offscreen comparison

The same grid ran for five interleaved rounds of 300 measured frames after 20
warmups. Both RUI and iced waited on the index returned by the actual draw.
This isolated experiment differs from `compare_frame`, which inserts an empty
submission to track pipelined frames. Values below are medians of the five
frame p95s in milliseconds, including the wait.

| Mac | Depth | RUI 29.0.4 | RUI 30.0.2 | iced 0.14.0 | RUI fence p95, 29 → 30 |
| --- | ---: | ---: | ---: | ---: | ---: |
| M2 Max | 1 | 4.065 | 1.911 | 4.724 | 3.189 → 1.730 |
| M2 Max | 3 | 2.747 | 0.361 | 1.678 | 2.180 → 0.305 |
| M3 Max | 1 | 1.624 | 0.750 | 1.624 | 1.522 → 0.669 |
| M3 Max | 3 | 1.593 | 0.224 | 1.590 | 1.521 → 0.188 |

At depth three the M3 Max cached-grid median rose from 0.035 to 0.132 ms.
Process physical footprint was 458.24 → 458.20 MiB on the M3 Max and
73.72 → 72.97 MiB on the M2 Max. Compare footprints within each machine.
Dynamic-grid p95 was 0.448 → 0.435 ms and 2.107 → 1.439 ms respectively.
The CSV includes both `cached` and `dynamic` runs. The M2 Max had wider
timing ranges under concurrent host load.

Both Macs produced identical RGBA bytes for the two wgpu versions at cells
0, 1, 199, 200, 11999 and 0 again. The retained and full redraws agreed at
every step, with exactly 840 changed pixels for each move. The M3 Max also
matched across versions for the text, image and path fixture at 1× and 2×,
on the first and second draw. These were separate texture readbacks.

## Reproduce the visible comparison

Use a full Git clone on an unlocked Mac with a visible Metal display,
Python 3, Rust and the Xcode command line tools. Tested with Rust 1.99.1
on macOS 27.2.1 (M2 Max) and 26.5.1 (M3 Max). Keep the panel unobscured.

```sh
python3 benchmarks/grid_present/run.py
```

The runner archives `a7fcf72` twice under the Cargo target directory. For the
control it restores the dependency files and wgpu API calls from `81af26a`,
the parent of #463. Only the two build copies expose submission indices and
timestamp the render callback. The command prints the per-frame CSV paths
and group summaries. It runs the visible `window` comparison only.

In the per-run CSV, times are milliseconds and `footprint_mib` is the process
physical footprint after the sample. `work_p95` excludes the explicit fence
and drawable waits. `gpu_p50` uses the shared Metal command buffer timer.
`late` counts intervals over 1.5 times the run's median. Blank fields were
not measured for that case.
