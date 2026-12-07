# Getting started with state and events

Use Rust 1.88 or later and a desktop session. The default backend opens native
windows on macOS with Metal. Linux and Windows use the experimental winit
backend. Headless tests can exercise state and event routing without opening a
window.

## Run the counter

From a checkout of this repository:

```sh
git clone https://github.com/majiayu000/rui.git
cd rui
cargo run --example counter
```

On Linux or Windows, run
`cargo run --example counter --no-default-features --features winit` from the
same checkout.

Click `+` and `-` to change the number on the following frame. The complete
[counter example](../examples/counter.rs) keeps its count as an ordinary `i32`.
It does not need shared cells or a notifier for each button.

## Build your own view

Create a binary project with `cargo new my-counter` and use the
[dependency entry for your platform](../README.md#build-your-own-desktop-app).
The `ruikit` package is imported as `rui`. Replace `src/main.rs` with this
program and run `cargo run`:

```rust
use rui::prelude::*;

#[derive(Default)]
struct Counter {
    count: i32,
}

impl View for Counter {
    type Element = Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Div {
        div()
            .w(320.0)
            .h(180.0)
            .flex_col()
            .gap(12.0)
            .child(text(format!("Count: {}", self.count)))
            .child(button("+").on_click(cx.listener(|this, _| this.count += 1)))
    }
}

fn main() {
    App::new().run_view(Counter::default());
}
```

With `ruikit 0.3.0-rc.1` installed from crates.io in fresh projects, this
program built on macOS with the default Metal features. On Linux X11 under
Xvfb and Mesa lavapipe, and on a
[Windows hosted desktop](https://github.com/majiayu000/rui/actions/runs/47802524779),
clicking `+` changed the window text from `Count: 0` to `Count: 1`. The macOS
check for this exact published example covered compilation. The checkout's
[native interaction tests](native-interaction-acceptance.md) cover other
desktop paths, including Wayland and assistive technology.

`render` builds an element tree from the view's current state. `cx.listener`
returns the callback expected by `on_click`. When the event fires, it queues your
closure. Before the owning view renders again, the closure receives `&mut Self`
and `&mut ViewContext<Self>`, then the view renders with the updated state.
No explicit `notify()` is needed for that owning view. Do not rely on the mutation
having happened synchronously when the raw callback returns.

## Edit and rebuild the published starter on Linux

With the counter open, click `+`, then change the label and the `.gap(...)`
value in `src/main.rs`. In a second terminal at the project root, run:

```bash
cargo build
```

The running counter stays open while Cargo builds. If Cargo reports an error,
fix the source and run `cargo build` again. After a successful build, stop the
old `cargo run` with Ctrl-C and run `cargo run` again to see the change. The
new process starts with the count reset to zero.

## Text and other event values

For a view with a `draft: String` field, bind the current value and update it with
`text_listener` inside `render`:

```rust,ignore
input()
    .accessibility_label("Draft")
    .value(self.draft.clone())
    .on_change(cx.text_listener(|this, value, _| this.draft = value))
```

The input needs no id: layout derives a stable one from its place in the tree,
so its focus and caret survive each render. Give it one when it moves among its
siblings, for example in a list that reorders: `.id("draft")` takes a name, and
`.id(ElementId(100))` still works. `text_listener` copies the event's
borrowed `&str` into a `String` so it can reach the queued closure safely. It also
works with `on_submit`; both callbacks receive the text as their second argument.
For an owned event value, use `listener_with`, for example a checkbox's boolean:

```rust,ignore
rui::advanced_ui::Checkbox::new("Sync")
    .checked(self.checked)
    .on_change(cx.listener_with(|this, checked, _| this.checked = checked))
```

The callback context reaches other entities. `Entity::update` changes one and
notifies it, so every view that read it renders again. For example, with an
existing `Entity<String>` in `this.saved`:

```rust,ignore
cx.text_listener(|this, value, cx| {
    this.saved.update(cx, |saved, _| *saved = value);
})
```

`update` returns `None` once the entity was released. Handle that according to
your application's lifetime rules rather than assuming every handle is live.

## Async work

`cx.spawn` runs a task on the UI thread with a handle on the view. Slow work
goes to a background thread with `background_spawn`; the result goes back into
the view with `this.update`, and the view renders again without a `notify`:

```rust,ignore
cx.spawn(|this, cx| async move {
    let body = cx.background_spawn(async move { fetch(url) }).await;
    this.update(&cx, |this, _| this.body = body).ok();
})
.detach();
```

The handle does not keep the view alive: `update` returns `Err(ViewReleased)`
once it is gone. The [spawn example](../examples/spawn_reply.rs) streams a reply
this way.

## Key bindings

A key bound to an action in the app's keymap is offered to the tree from its
root. Each div passes it to the child the focused element is in, then to its
other children from the last to the first, and handles it itself when none of
them did: the focused element comes first, and a handler on the div around a
view runs when nothing in the view handled the action. `Div::on_action` handles
one in the view that renders it:

```rust,ignore
// Once, at startup:
cx.keymap_mut().bind(KeyCode::N, Modifiers::meta(), ActionId::custom("todo.add"))?;

// In render:
div().on_action(ActionId::custom("todo.add"), cx.listener(|this, _| this.add()))
```

The [interaction example](../examples/interaction_acceptance.rs) combines text
editing, save/revert, and a confirmation dialog. These adapters use the existing
element callbacks; there is no separate handler-context API to migrate to.

## Check the update path

From the RUI repository root:

```sh
cargo test --no-default-features --test view_listener --test listener_workflow --test view_updates
```

These tests drive pointer and keyboard events, check changed state in the next
frame's accessibility tree, and cover updates to another entity. The workflow
test types text, submits it into an entity, clears the draft, and checks that a
later edit leaves the saved value intact. They do not prove first-time developer
usability, native IME behavior, or what the Metal-rendered window looks like.

## Logging

Your application chooses how to handle RUI's `log` output. To enable
`RUST_LOG` with `env_logger`, add the dependency to your application and call
`env_logger::init()` in `main`.

## Hot reload

On macOS, the opt-in `hot-reload` feature patches a `View::render` body while
the app is running, keeping the view's state. The crates.io release
`ruikit 0.3.0-rc.1` predates this feature. To try it from the standalone
counter above, replace its RUI dependency and add a feature that forwards
to the library:

```toml
[dependencies]
rui = { package = "ruikit", git = "https://github.com/majiayu000/rui.git", rev = "a238962c33af879f556b691a1d006d1c4593b699" }

[features]
hot-reload = ["rui/hot-reload"]
```

Use the Dioxus CLI version that matches RUI's `subsecond` dependency. Check
`dx --version` for `dioxus 0.7.10`. If another `dx` is earlier on your
PATH, use the full path to the Dioxus binary.

```bash
cargo install dioxus-cli@0.7.10 --locked
dx serve --hot-patch --platform macos --features hot-reload
```

From a RUI checkout, add `--example counter` to the same command. Once the app
opens, increment the counter, change the heading or spacing inside
`View::render`, and save. Check that the window shows the edit and keeps the
count. A syntax error can leave the last successful render on screen. If
`dx` does not print a diagnostic, run `cargo check --features hot-reload` in
a second terminal, then fix the code and save again.

Edits to RUI, to other libraries, or to a view struct's fields need a restart.
Existing listener closures and spawned tasks may keep their old code until
they are created again. See [the hot reload design](adr/0003-hot-reload.md)
for the full limits.
