use rui::prelude::*;
use rui::renderer::RendererResourceLimits;
use rui::renderer::text::{TextMeasureCache, TextRequest};
use rui::renderer::wgpu::{RetainedTarget, WgpuRenderer, WindowSurface};
use rui::testing::{HeadlessViewSession, mount_view};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

const INCREMENT_BUTTON: &str = "counter-increment";
const COUNTER_RESULT: &str = "counter-result";
const LABEL_SIZE: f32 = 34.0;

fn failure(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

#[derive(Default)]
struct Counter {
    count: u32,
    name: Rc<RefCell<String>>,
}

impl View for Counter {
    type Element = Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Div {
        let name = self.name.borrow();
        let name = if name.is_empty() { "Count" } else { &name };
        div()
            .w_full()
            .h_full()
            .bg(Color::hex(0x102028))
            .flex_col()
            .items_center()
            .justify_center()
            .gap(16.0)
            .child(
                text(format!("{name} {}", self.count))
                    .id(COUNTER_RESULT)
                    .size(LABEL_SIZE)
                    .color(Color::WHITE),
            )
            .child(
                button("Increment")
                    .id(INCREMENT_BUTTON)
                    .primary()
                    .on_click(cx.listener(|view, _| view.count += 1)),
            )
    }
}

#[wasm_bindgen]
pub struct CounterCanvas {
    renderer: WgpuRenderer,
    surface: WindowSurface,
    target: RetainedTarget,
    session: HeadlessViewSession<Counter>,
    name: Rc<RefCell<String>>,
    size: Size,
}

#[wasm_bindgen]
impl CounterCanvas {
    pub async fn open(
        canvas: web_sys::HtmlCanvasElement,
        font: Vec<u8>,
        scale: f32,
    ) -> Result<CounterCanvas, JsValue> {
        rui::renderer::text::register_font(font)
            .map_err(|error| JsValue::from_str(&format!("{error:?}")))?;
        let (width, height) = (canvas.width(), canvas.height());
        let size = Size::new(width as f32 / scale, height as f32 / scale);
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(failure)?;
        let (renderer, surface) = WgpuRenderer::with_surface_async(
            &instance,
            surface,
            (width, height),
            RendererResourceLimits::default(),
        )
        .await
        .map_err(failure)?;
        let counter = Counter::default();
        let name = Rc::clone(&counter.name);
        let session = mount_view(size, counter).map_err(failure)?;
        Ok(CounterCanvas {
            renderer,
            surface,
            session,
            name,
            target: RetainedTarget::new(),
            size,
        })
    }

    pub fn button_label(&self) -> Result<String, JsValue> {
        let tree = self.session.accessibility_tree().map_err(failure)?;
        tree.find(INCREMENT_BUTTON.into())
            .filter(|node| node.a11y_actions().contains(&AccessibilityAction::Activate))
            .and_then(|node| node.a11y_label())
            .map(str::to_owned)
            .ok_or_else(|| failure("Missing accessible increment button"))
    }

    pub fn rename(&mut self, name: &str) -> bool {
        // Only the bundled font is available to WebAssembly. Keep unsupported
        // text in the native editor and draw the default label instead of .notdef.
        let name = name.trim();
        let supported = TextMeasureCache::new()
            .shape_single_line(TextRequest::new(name, LABEL_SIZE, 400, None, 1.0))
            .is_ok_and(|plan| plan.glyphs().iter().all(|glyph| glyph.glyph_id != 0));
        let label = if supported { name } else { "" };
        if *self.name.borrow() != label {
            self.name.replace(label.to_owned());
            self.session.app_context_mut().request_rebuild();
        }
        supported
    }

    pub fn focus(&mut self, focused: bool) {
        self.session
            .request_focus(focused.then(|| INCREMENT_BUTTON.into()));
    }

    pub fn pointer(&mut self, x: f32, y: f32, down: bool) {
        if down {
            self.session.pointer_down(Point::new(x, y));
        } else {
            self.session.pointer_up(Point::new(x, y));
        }
    }

    pub fn cancel_pointer(&mut self) {
        // Release the RUI capture outside the viewport to clear the press
        // without activating the button, even if cancellation happened over it.
        self.session.pointer_up(Point::new(-1.0, -1.0));
    }

    pub fn key(&mut self, key: &str, repeat: bool) {
        let code = match key {
            "Enter" => KeyCode::Enter,
            " " => KeyCode::Space,
            _ => return,
        };
        // A press on the canvas background can clear RUI focus while the
        // browser still has the canvas as its active button.
        self.focus(true);
        let mut event = KeyEvent::new(code, Modifiers::default());
        event.is_repeat = repeat;
        self.session.dispatch_key_event(&event);
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f32) {
        self.size = Size::new(width as f32 / scale, height as f32 / scale);
        self.session.resize(self.size);
        self.surface.resize(&self.renderer, (width, height));
    }

    pub fn counter_label(&self) -> Result<String, JsValue> {
        let tree = self.session.accessibility_tree().map_err(failure)?;
        tree.find(COUNTER_RESULT.into())
            .and_then(|node| node.a11y_label())
            .map(str::to_owned)
            .ok_or_else(|| failure("Missing accessible counter value"))
    }

    pub fn present(&mut self) -> Result<bool, JsValue> {
        self.session.frame().map_err(failure)?;
        self.surface
            .present(
                &mut self.renderer,
                self.session.scene(),
                &mut self.target,
                self.size,
            )
            .map_err(failure)
    }
}
