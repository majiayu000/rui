# ADR 0003: Hot reload: subsecond hot patching of `View::render`

Status: accepted. Date: 2026-11-26, verified 2026-12-02 on `main` at a27373b.

## Context

Editing a rui view today means `cargo run` again: relink, reopen the window,
and lose every bit of state (the count, scroll offsets, text typed so far).
egui, Dioxus (`dx serve --hot-patch`) and Slint (live preview) give much faster
iteration, and `docs/ahead-of-gpui-roadmap.md` lists hot reload as "Not
scheduled". The goal here: edit `render`, see the change in the running window,
and keep the view's state.

rui already helps. A view is a long-lived struct and `render(&mut self, cx)`
builds a fresh element tree from it on each rebuild (`RuntimeView::render` in
`src/core/app.rs` is the single place every root and child view renders from).
So the state is already separate from the code that draws it. What is missing
is a way to get new code for `render` into the running process.

## Options

### A. subsecond hot patching (what Dioxus `dx serve --hot-patch` does)

The `dx` CLI watches the sources, recompiles only the binary ("tip") crate,
links the changed functions against the running process's symbols and sends a
jump table over a websocket. Calls made through `subsecond::HotFn` go to the
newest version of the function. Nothing is unloaded and the heap is untouched,
so every view struct keeps its state.

- API cost: none for apps. rui wraps the `render` call in `HotFn` inside
  `RuntimeView::render`, and its runners connect to the devserver. `counter.rs`
  is unchanged.
- Build cost: an optional `hot-reload` feature (subsecond, tungstenite,
  dioxus-cli-config: 14 small crates in the lock file), plus installing the
  `dx` CLI at the same 0.7 version (`cargo install dioxus-cli@0.7.10 --locked`,
  a several-minute build) and running `dx serve` instead of `cargo run`.
- Limits: only the tip crate is patched, so edits to rui itself or to other
  workspace crates need a full rebuild. Changing a struct's fields (layout) is
  unsound for live values of the old layout. Thread-locals in the tip crate reset
  on each patch. subsecond only acts with `debug_assertions`.

### B. dylib reload of the view crate (hot-lib-reloader / libloading style)

Move the views into a `crate-type = ["dylib"]` crate, rebuild it with
`cargo watch`, and `libloading` the new copy into the host.

- API cost: the app splits into a host binary and a view library with exported,
  `#[no_mangle]` entry points (or hot-lib-reloader's macros); state types move to
  a third crate both sides share, since a type must not change across a reload.
- Build cost: a workspace restructure for every app. rui must be linked
  dynamically (`-C prefer-dynamic`) or the host and the library each get their
  own copy of rui: two sets of statics and thread-locals (the executor's
  `POLLING_APP`, font and text caches), which silently disagree.
- Limits: rui keeps `Box<dyn Element>`s, listener closures and tasks whose
  vtables live in the loaded library. Unloading the old copy dangles them, so
  in practice old copies are never unloaded (memory grows per reload), or every
  tree and listener must be dropped first. No external tool needed, but more of
  rui's internals become part of the contract.

### C. Re-render while keeping entity state (no code loading)

Keep all entity and view state and render everything again. On its own this
cannot pick up new Rust code, so it comes in two forms:

1. Restart and restore: snapshot view state, relaunch the rebuilt binary,
   restore. Needs `serde` (or similar) on every view's state, cannot restore
   tasks, timers, focus or GPU caches, and costs a full link and window open on
   each edit (seconds, not sub-second).
2. Data-driven render: styles or layout read from a file that is watched (as
   Slint does with `.slint` markup). That is a second UI language, a large API
   and the opposite of rui's "the view is Rust" design.

It is, though, the step both A and B need after new code arrives: mark every
view for render and rebuild every window, with state left alone. The prototype
adds exactly that (`AppContext::rerender_all_views`, private).

## Decision

Option A. It is the only one with no API change, it keeps all state for free
because nothing is unloaded, and it is the tooling the Rust UI ecosystem is
converging on (Dioxus, Bevy). Its costs fall on the developer's machine (one
CLI install) and behind an off-by-default feature, not on rui's API or on
release builds. B's dylib duplication fights rui's statics and its boxed
closures; C does not reload code.

## Implementation

- `Cargo.toml`: feature `hot-reload` (off by default).
- `src/core/app.rs`: `RuntimeView::render` calls
  `subsecond::HotFn::current(V::render)` under the feature. `App::run`,
  `run_with_options` and `run_view_with_options` call `hot_reload::connect`.
- `src/core/app/hot_reload.rs`: when dx's `DIOXUS_DEVSERVER_IP` / `_PORT` are
  set, a background thread reads the devserver websocket; a jump table for this
  pid is sent through `AppHandle::update`, applied on the UI thread between
  frames, then every view is notified and every window rebuilt. dioxus-devtools
  is not used: it depends on dioxus-core, which does not build against the
  current futures-channel, so the 20 lines of protocol it provides are inlined.

Try it (macOS, Metal):

```bash
cargo install dioxus-cli@0.7.10 --locked
dx serve --hot-patch --platform macos --example counter --features hot-reload
```

Then change, say, the `Counter` title text or a color in
`examples/counter.rs` and save: the window shows the new code and the count is
kept. Without dx running, the feature does nothing beyond one `HotFn` lookup
per view render (the counter runs and logs `cannot reach the dx devserver`
when pointed at a closed port). Without the feature, none of the dependencies
are built (`cargo tree -i subsecond` finds nothing).

## Verification (2026-12-02)

macOS, dx 0.7.10 (`~/.cargo/bin/dx`; `/opt/homebrew/bin/dx` may be Deno's),
`dx serve --hot-patch --platform macos --example <probe> --features hot-reload`.
The probe view counts up once a second from a spawned task and logs its title,
count and pid on every render.

- First build of the fat binary: 63 s (207 s for `counter` with a cold
  `target/dx`). The app connects to `ws://127.0.0.1:8080/_dioxus`.
- Edit the title string in `render`, save: dx reports "Hot-patching ... took
  3890ms", rui logs `hot-reload: patch applied`, and the next render shows the
  new title with the count going on from 33 (it was 33 before the patch), same
  pid. No restart.
- Second edit, structural: change the background color and add a child text
  element. Patched in 2.8 s; the new child renders, count kept, same pid.

Before and after window screenshots were not taken: the session had no macOS
Screen Recording permission (`screencapture` fails with "could not create image
from window"), so the evidence is the devserver and app log above.

## What does not work yet

- Edits outside the tip crate (rui itself, other workspace crates) are not
  patched; dx falls back to a full rebuild and restart.
- Adding, removing or retyping fields of a view struct is unsound for the live
  value. Restart for those. A future version could re-instance (drop and
  rebuild) views whose `TypeId`-keyed layout changed.
- Only `View::render` is a hot entry point. The `App::run` root closure,
  listener closures already stored in the tree (until the rebuild replaces
  them) and spawned tasks keep running old code.
- Only the Metal runner on macOS was compiled; the winit runner goes through
  the same `App` methods but is untested.
- No UI signal yet (a toast or overlay for "patch applied" / "patch failed");
  only `log` lines.

## Consequences

- No public API changes; one optional feature and its dependencies.
- Release builds and builds without the feature are unchanged.
- The roadmap lists hot reload as done behind the feature, and
  `docs/getting-started.md` says how to use it and what it does not patch.
