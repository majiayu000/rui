//! Hot patching under `dx serve --hot-patch` (feature `hot-reload`, ADR 0003).
//!
//! The dx devserver rebuilds the edited binary crate, links only the changed
//! functions against the running process, and sends the new jump table over a
//! websocket. Every view renders through `subsecond::HotFn` (see
//! `RuntimeView::render`), so once the table is applied the next render runs
//! the new code on the same view state.

use crate::core::app::AppContext;
use serde::Deserialize;

/// The part of the devserver's `DevserverMsg::HotReload` that carries a patch.
/// Other fields and messages are ignored.
#[derive(Deserialize)]
struct HotReloadMsg {
    jump_table: Option<subsecond::JumpTable>,
    for_pid: Option<u32>,
}

/// Listen for patches from the dx devserver on a background thread. Without one
/// (dx sets `DIOXUS_DEVSERVER_IP` and `DIOXUS_DEVSERVER_PORT`) this does nothing.
pub(crate) fn connect(app: &AppContext) {
    let Some(endpoint) = dioxus_cli_config::devserver_ws_endpoint() else {
        return;
    };
    let handle = app.app_handle();
    std::thread::spawn(move || {
        let uri = format!(
            "{endpoint}?aslr_reference={}&build_id={}&pid={}",
            subsecond::aslr_reference(),
            dioxus_cli_config::build_id(),
            std::process::id()
        );
        let mut socket = match tungstenite::connect(uri) {
            Ok((socket, _)) => socket,
            Err(err) => {
                log::warn!("hot-reload: cannot reach the dx devserver at {endpoint}: {err}");
                return;
            }
        };
        log::info!("hot-reload: connected to {endpoint}");
        while let Ok(message) = socket.read() {
            let tungstenite::Message::Text(text) = message else {
                continue;
            };
            let Some(table) = patch_for_this_process(&text) else {
                continue;
            };
            // Apply on the UI thread, between frames, so no render sees half a patch.
            let applied = handle.update(move |cx| {
                // SAFETY: the table was built by the dx devserver that launched
                // this process, for its pid, and is applied on the UI thread
                // while no hot function runs.
                if let Err(err) = unsafe { subsecond::apply_patch(table) } {
                    log::error!("hot-reload: patch rejected: {err}");
                    return;
                }
                log::info!("hot-reload: patch applied");
                cx.rerender_all_views();
            });
            if applied.is_err() {
                return;
            }
        }
    });
}

fn patch_for_this_process(text: &str) -> Option<subsecond::JumpTable> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let msg = HotReloadMsg::deserialize(value.get("HotReload")?).ok()?;
    if msg.for_pid != Some(std::process::id()) {
        return None;
    }
    msg.jump_table
}

impl AppContext {
    /// Render every view again on the next frame, keeping its state.
    fn rerender_all_views(&mut self) {
        let views: Vec<_> = self.child_views.keys().copied().collect();
        for id in views {
            self.notify(id);
        }
        self.request_rebuild();
    }
}
