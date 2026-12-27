# Browser counter

This standalone Rust app mounts a RUI `View`, routes browser input through
RUI, and presents RUI's scene to an HTML canvas through WebGPU. It uses
`testing::mount_view` to host the same view, layout, focus and event handling
outside a native runner. The page forwards primary pointer and activation keys
and updates the backing buffer for CSS resize or a device-pixel ratio change.

## Run

Install the Rust `wasm32-unknown-unknown` target and wasm-bindgen CLI 0.2.130.
The build accepts `WASM_BINDGEN` for a CLI binary outside PATH.

```sh
site="$HOME/Documents/claude-pages/rui/$(date +%F)-browser-counter"
examples/browser_counter/build.sh "$site"
python3 -m http.server 8039 --bind 127.0.0.1 --directory "$site"
```

Open the server's localhost address in a WebGPU-capable browser.

1. Click **Increment**, or press Tab to focus the canvas and then Enter or Space.
2. Press Tab again to edit **Counter name**. Try typing `Café`, selecting
   part of the name and pasting over it. Clearing the field restores `Count`.
   During IME composition the native field shows the draft while the RUI
   view keeps the last committed name.
3. Press Shift+Tab to return to the button. The next increment keeps the name.

The canvas has one action. Its button name comes from the RUI accessibility
tree. A pointer-free click uses the same RUI activation path as Enter. After
each successful presentation, an HTML `output` announces changes to the RUI
result. The browser owns selection, composition and clipboard shortcuts in
the native input. This example provides no general browser runner or bridge
for arbitrary RUI controls.

The example registers
[JetBrains Mono v2.304](https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304)
from the example directory under the [SIL Open Font License](OFL.txt).
Browser WebAssembly has no native system font directories. If the font lacks
a glyph, the editor keeps the name and the page explains why the canvas
displays `Count`.

## Smoke test

Start Chromium in headless mode with a separate user-data directory,
`--remote-debugging-port` on a free port, `--window-size=800,600`, and the
localhost example address. With Node.js 22 or later, run:

```sh
node examples/browser_counter/smoke.mjs "http://127.0.0.1:DEBUG_PORT" "$site/evidence"
```

After the first frame the harness blocks the counter module on reload,
checks the accessible error message, then restores the module and reloads
again. It uses actual browser pointer and key events to check keyboard-only
activation, outside release, lost pointer capture, touch cancellation, and
continued input after a 2x backing-buffer resize. To test retry scheduling
it skips one presentation at the Rust-to-JavaScript boundary before resuming
real WebGPU drawing.

The test drives composition and cancellation through Chrome DevTools, compares
canvas screenshots, reads the browser accessibility tree and sends a click
to the button it finds. It checks that synthetic copy and paste events remain
uncancelled, then inserts the selected text through DevTools. This leaves the
system clipboard untouched. Real input methods, screen readers and system
clipboard transfers still need manual testing.

To exercise the failure message, launch a new headless profile with
`--disable-gpu --disable-software-rasterizer` and append `--no-webgpu` to the
Node.js command. The test checks that the unavailable counter exposes no
button or text field.
