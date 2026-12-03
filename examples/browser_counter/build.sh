#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 1 ]; then
    echo "Usage: $0 SITE_DIRECTORY" >&2
    exit 2
fi

example="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "$1"
site="$(cd "$1" && pwd)"
target="${CARGO_TARGET_DIR:-"$example/target"}"
bindgen="${WASM_BINDGEN:-wasm-bindgen}"

if [ "$("$bindgen" --version)" != "wasm-bindgen 0.2.130" ]; then
    echo "This example requires wasm-bindgen CLI 0.2.130." >&2
    exit 2
fi

cargo build --manifest-path "$example/Cargo.toml" --locked \
    --release --target wasm32-unknown-unknown --target-dir "$target"
"$bindgen" --target web --out-dir "$site" \
    "$target/wasm32-unknown-unknown/release/rui_browser_counter.wasm"
cp "$example/index.html" "$example/JetBrainsMono-Regular.ttf" "$example/OFL.txt" "$site/"
