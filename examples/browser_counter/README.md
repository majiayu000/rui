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

Open the server's localhost address in a WebGPU-capable browser. Use the
button, or press Tab to focus the canvas and then press Enter or Space. The example registers
[JetBrains Mono v2.304](https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304)
font from the example directory under the [SIL Open Font License](OFL.txt). Browser
WebAssembly has no native system font directories.

## Smoke test

Start Chromium in headless mode with a separate user-data directory,
`--remote-debugging-port` on a free port, `--window-size=800,600`, and the
localhost example address. With Node.js 22 or later, run:

```sh
node examples/browser_counter/smoke.mjs "http://127.0.0.1:DEBUG_PORT" "$site/evidence"
```

The harness uses actual browser pointer and key events. It checks keyboard-only
activation, outside release, lost pointer capture, touch cancellation, and
continued input after a 2x backing-buffer resize. It records the text drawn by
RUI and saves screenshots. To test retry scheduling it skips one presentation
at the Rust-to-JavaScript boundary before resuming real WebGPU drawing.
Its scope is a single WebGPU canvas and counter. Native window services
including IME, system clipboard and an accessibility tree bridge need their
own browser integration.
