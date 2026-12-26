#!/usr/bin/env bash
# Opens examples in real Wayland windows under a headless sway, drives them
# through sway's seat and wtype, and compares screenshots of the windows with
# the references in tests/wayland_window/.
#
# Run after building the examples with the winit feature:
#   cargo build --no-default-features --features winit --example hello_world --example counter --example interaction_acceptance
#   scripts/wayland_window_pixels.sh
# Needs sway, grim, wtype, wl-clipboard, jq, ImageMagick and a Vulkan driver (Mesa lavapipe in
# CI). RUI_PIXELS_UPDATE=1 rewrites the references from this run.
set -euo pipefail

EXAMPLES="${CARGO_TARGET_DIR:-target}/debug/examples"
REFERENCES=tests/wayland_window
OUT="${RUI_PIXELS_OUT:-target/wayland-window-pixels}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
# shellcheck source=scripts/window_pixels_compare.sh
source "$(dirname "$0")/window_pixels_compare.sh"

# shellcheck source=scripts/wayland_session.sh
source "$(dirname "$0")/wayland_session.sh"
start_sway "$REFERENCES/sway.conf" "$OUT/sway.log"
trap 'kill "$sway_pid" 2>/dev/null || true' EXIT

# Headless sway starts without input devices.
wait_for_input() {
  for _ in $(seq 50); do
    swaymsg -t get_inputs | jq -e --arg kind "$1" 'any(.type == $kind)' >/dev/null && return
    sleep 0.1
  done
  echo "No $1 on the headless seat" >&2
  return 1
}

python3 "$(dirname "$0")/wayland_virtual_pointer.py" &
pointer_pid=$!
keyboard_pid=""
trap 'kill "$pointer_pid" "$sway_pid" ${keyboard_pid:+"$keyboard_pid"} 2>/dev/null || true' EXIT
wait_for_input pointer

# Keep an idle keyboard attached while the window opens. A one-shot wtype
# can send its keys and disconnect before the app binds wl_keyboard.
attach_keyboard() {
  wtype -s 300000 &
  keyboard_pid=$!
  wait_for_input keyboard
}

app=""

# The window's position and size in the layout: "x y width height".
window_rect() {
  swaymsg -t get_tree | jq -r --argjson pid "$app" \
    '.. | objects | select(.pid? == $pid) | .rect | "\(.x) \(.y) \(.width) \(.height)"'
}

# Start example $1 and wait until its window presented the first frame.
open_example() {
  local log="$OUT/$1.log"
  RUST_LOG=rui=info "$EXAMPLES/$1" 2>"$log" &
  app=$!
  for _ in $(seq 100); do
    grep -q "winit window presenting through" "$log" && [[ -n "$(window_rect)" ]] && break
    sleep 0.1
  done
  grep "winit window presenting through" "$log"
  settle
}

close_example() {
  kill "$app"
  wait "$app" || true
}

# Let input reach the app and the next frame present.
settle() {
  sleep 1
}

# Move the pointer to $1,$2 in window coordinates.
pointer_to() {
  local x y _w _h
  read -r x y _w _h <<<"$(window_rect)"
  swaymsg -q "seat - cursor set $((x + $1)) $((y + $2))"
}

click() {
  pointer_to "$1" "$2"
  swaymsg -q "seat - cursor press button1"
  swaymsg -q "seat - cursor release button1"
  sleep 0.2
}

# Compare the window with reference $1.png.
check() {
  # Park the pointer outside the window so no hover state shows.
  swaymsg -q "seat - cursor set 1279 799"
  settle
  local x y w h
  read -r x y w h <<<"$(window_rect)"
  grim -g "$x,$y ${w}x$h" "$OUT/$1-grim.png"
  convert "$OUT/$1-grim.png" -alpha off "PNG24:$OUT/$1.png"
  compare_capture "$1"
}

open_example hello_world
check hello_world
close_example

attach_keyboard
open_example counter
for _ in 1 2 3; do
  click 231 236
done
# Return presses the focused "+" button. Disconnect the keyboard so the
# window loses keyboard focus before the captures, as in the references.
wtype -k Return
kill "$keyboard_pid"
wait "$keyboard_pid" || true
keyboard_pid=""
check counter_input
swaymsg -q "[pid=$app] resize set width 500 px height 340 px"
check counter_resized
close_example

# The system clipboard: paste text another app copied, then copy it back.
attach_keyboard
open_example interaction_acceptance
# A click on the empty bottom of the window focuses it.
click 300 500
printf 'from-system' | wl-copy
# Tab focuses the first input; pasting twice shows the text came through the app.
wtype -k Tab -M ctrl -k v -k v -k a -k c -m ctrl
settle
check_clipboard "$(wl-paste --no-newline)"
close_example

exit "$failed"
