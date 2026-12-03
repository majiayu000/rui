#!/usr/bin/env bash
# Instructions per frame of compare_frame's cases, counted by callgrind, for Linux
# machines whose CPU counters are not exposed (most VMs and containers).
#
#   scripts/compare_frame_callgrind.sh <compare_frame binary> <case>...
#
# Each case runs twice under callgrind, with LOW and HIGH sampled frames
# (COMPARE_SAMPLES); everything else (startup, renderer creation, the 10 warmup
# frames) is the same in both runs, so the difference over HIGH - LOW frames is the
# mean instructions of one steady frame. `process` sums every thread, the software
# Vulkan driver's included; `main` is the thread that builds, lays out, paints and
# encodes each frame. Counts are callgrind's Ir: guest instructions executed.
set -euo pipefail

bin=$1
shift
low=${LOW:-2}
high=${HIGH:-12}
out=${OUT:-target/compare-callgrind}
mkdir -p "$out"
export RUI_COMPARE_BACKEND=wgpu
# Mesa's disk cache would let the first run compile the shaders and the second skip
# it; without it both compile the same ones and the difference cancels.
export MESA_SHADER_CACHE_DISABLE=true

# Sum of callgrind's per-thread totals: all threads, or only thread 1 (main).
ir() {
  local files=("$1".*)
  [ "${2:-}" = main ] && files=("$1".*-01)
  awk '/^(summary|totals):/ { sum += $2; nextfile } END { printf "%.0f", sum }' "${files[@]}"
}

for case in "$@"; do
  for samples in "$low" "$high"; do
    rm -f "$out/$case.$samples".*
    COMPARE_SAMPLES=$samples valgrind --tool=callgrind --separate-threads=yes \
      --callgrind-out-file="$out/$case.$samples.%p" "$bin" "$case" \
      >"$out/log.$case.$samples" 2>&1
  done
  frames=$((high - low))
  process=$(($(ir "$out/$case.$high") - $(ir "$out/$case.$low")))
  main=$(($(ir "$out/$case.$high" main) - $(ir "$out/$case.$low" main)))
  awk -v c="$case" -v p="$process" -v m="$main" -v f="$frames" 'BEGIN {
    printf "rui %s callgrind_instructions_m=%.2f callgrind_main_thread_instructions_m=%.2f frames=%d\n", c, p / f / 1e6, m / f / 1e6, f
  }'
done
