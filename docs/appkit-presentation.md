# AppKit first paint and redraw after occlusion

On 2026-12-26, RUI `a7fcf72` displayed the final selection after all three
recorded reveals on an M3 Max. The median time from removing the cover to
the first matching WindowServer frame was **34.339 ms**. The Metal timestamp
for that drawable remained unavailable. This follows the window-stream
measurement proposed in [#392](https://github.com/majiayu000/rui/issues/392#issuecomment-7973581266).

## Repeating the probe

The two CSV files contain trial summaries. A separate probe used unmodified
RUI and GPUI runtime sources.

1. Build a Metal release binary for each framework at the revisions below.
   Use Rust 1.99.1 on M2 and 1.100.0 on M3. Draw the same two-button canvas
   and 15 rows of 8 cells in a 720 × 480 pt AppKit window at 2×. Index the
   palette `243450 / 293c5c / 35527a / 253551` by
   `(row + column + selection) % 4` from zero. Draw 57 × 18 pt cells at
   (170 + 66 × column, 77 + 24 × row). Keep the desktop unlocked and awake.
   Both displays reported a 120 Hz maximum.
2. Post AppKit mouse moves, left presses and releases to the probe's own
   window. Alternate (55, 64) and (105, 64) in top-left content coordinates.
   Update the selection on release. Tag the first paint after each input
   with its index. Log the submission sequence and drawable ID before present.
   Match the presented handler by sequence and ID. Abort on lost focus.
3. For the RUI scene trials, start a cursor-free `SCStream` on the probe's
   window using `initWithDesktopIndependentWindow:` and existing Screen
   Recording access. Request sRGB BGRA at a minimum interval of 1/120 s.
   Wait for a complete blank frame and key status before the first submission.
   For recovery, check the initial colors, cover the window and check
   `occlusionState` after 500 ms and before each input. Remove the cover
   112 ms after posting release 48. Record the first complete matching frame
   after each transition.

## What became visible

The probe sampled three sRGB pixels in each complete frame at content
coordinates (180, 82), (246, 82) and (390, 400). They changed from white to
`243450 / 293c5c / 243450` on startup and to `293c5c / 35527a / 293c5c` after
the last selection. The comparison allowed three levels per channel for
color conversion. The stream samples matched exactly.

The probe converted `SCStreamFrameInfoDisplayTime` from Mach ticks to the
same clock as `CACurrentMediaTime`. An independent window stream can include
occluded content. A match counted only while AppKit reported the window
active, key and visible. The timestamp identifies the first matching frame
observed in the stream. Physical scanout and any frames between samples
remain unmeasured.

- **Startup.** The probe armed the stream before requesting a drawable and
  observed a blank frame before the first submission. All six launches
  displayed the initial scene before input. Three had just one submission
  before the match, at 1.842, 60.651 and 67.569 ms from submission. The
  other three had two submissions of the same scene. Across all six, the
  median was 50.144 ms. This interval excludes process startup.
- **Recovery.** After checking the initial scene, an opaque window from the
  same process covered it. Each trial delivered all 144 events and 48 clicks
  while AppKit reported the target occluded. No drawable was submitted while
  covered. Each reveal had one submission carrying input 144. The preceding
  stream frame still showed the initial selection.

| M3 Max, ms from return of the cover's `orderOut:` | Trial 1 | Trial 2 | Trial 3 |
|---|---:|---:|---:|
| GPU command completed | 21.695 | 20.141 | 25.698 |
| WindowServer frame with the final selection | 35.523 | 25.257 | 34.339 |

In the six startup recordings the first drawable's callback returned
`presentedTime == 0`. Recovery had no callback by the end of the observation
window (at least 1.1 s after reveal). Reading each target drawable again
after about 400 ms returned zero. Three unstreamed M2 Max controls also
showed the final colors in an own-window snapshot, with no recovery timestamp.
The [scene trials](appkit-scenes.csv) leave unmeasured values blank. Frame
indices count complete stream samples from zero. `before_cover` records the
startup of each recovery trial.

## Foreground input

Each machine ran three fresh process pairs in RUI/GPUI, GPUI/RUI, RUI/GPUI
order, without capture streaming or delayed drawable retention. An interrupted
third pair on each machine was discarded and rerun in full. Each process
received 48 hover, press and release sequences, alternating the two targets.
The requested gaps after each phase were 24, 64 and 112 ms. Pinned GPUI
reported each hover twice. Only identical adjacent reports for the same
input were collapsed.

Times are ms from application input handling to a positive Metal
`presentedTime` for that phase. Each cell gives the median across trials of
the trial p50 and nearest-rank p95. Coverage counts inputs with a positive
timestamp. Every phase had a GPU completion time. No callback arrival time,
snapshot time or GPU completion was substituted for presentation.

| Machine and framework | Hover p50 / p95 | Press p50 / p95 | Release p50 / p95 | Coverage | CPU | GPU |
|---|---:|---:|---:|---:|---:|---:|
| M2 Max, RUI | 23.621 / 24.628 | 20.350 / 28.497 | 20.093 / 25.221 | 428/432 | 2.765% | 0.473% |
| M2 Max, [pinned GPUI](https://github.com/zed-industries/zed/tree/784374c6794ace885137bc4806427a5f47cc3f06) | 48.746 / 49.141 | 44.953 / 48.831 | 46.384 / 49.122 | 425/432 | 3.561% | 0.714% |
| M3 Max, RUI | 20.502 / 23.456 | 20.158 / 24.852 | 20.520 / 23.537 | 429/432 | 3.018% | 0.817% |
| M3 Max, [GPUI](https://github.com/zed-industries/gpui/tree/46f70de6e9654aa0129379731ba44ff1a25844f8) | 27.952 / 32.559 | 22.429 / 29.303 | 27.902 / 32.573 | 429/432 | 3.900% | 0.911% |

Compare within each machine. The M2 Max ran macOS 27.2.1 and Zed GPUI
`784374c`. The M3 Max ran macOS 26.5.1 and standalone GPUI `46f70de`.
The [per-phase trials](appkit-input.csv) separate zero timestamps and missing
callbacks from input-to-completion (`GPUEndTime`) and GPU execution
(`GPUEndTime - GPUStartTime`). Process percentages repeat across the three
phases of each run. They use CPU time from `proc_pid_rusage` and accumulated
Metal time from matching AGX clients for that PID, each divided by sampled
wall time during input. The table reports the median of the three runs.
