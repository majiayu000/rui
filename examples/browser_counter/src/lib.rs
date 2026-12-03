use rui::core::event::{KeyCode, KeyEvent, Modifiers};
use rui::prelude::*;
use rui::renderer::wgpu::{RetainedTarget, WgpuRenderer, WindowSurface};
use rui::renderer::{Primitive, RendererResourceLimits};
use rui::testing::{HeadlessViewSession, mount_view};
use wasm_bindgen::prelude::*;

fn failure(error: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&error.to_string())
}

#[derive(Default)]
struct Counter {
    count: u32,
}

impl View for Counter {
    type Element = Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Div {
        div()
            .w_full()
            .h_full()
            .bg(Color::hex(0x102028))
            .flex_col()
            .items_center()
            .justify_center()
            .gap(16.0)
            .child(
                text(format!("Count {}", self.count))
                    .size(34.0)
                    .color(Color::WHITE),
            )
            .child(
                button("Increment")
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
        let session = mount_view(size, Counter::default()).map_err(failure)?;
        let mut app = CounterCanvas {
            renderer,
            surface,
            session,
            target: RetainedTarget::new(),
            size,
        };
        app.paint()?;
        Ok(app)
    }

    pub fn pointer(&mut self, x: f32, y: f32, down: bool) -> Result<(), JsValue> {
        if down {
            self.session.pointer_down(Point::new(x, y));
        } else {
            self.session.pointer_up(Point::new(x, y));
        }
        self.paint()
    }

    pub fn key(&mut self, key: &str, repeat: bool) -> Result<(), JsValue> {
        let code = match key {
            "Enter" => KeyCode::Enter,
            " " => KeyCode::Space,
            _ => return Ok(()),
        };
        let mut event = KeyEvent::new(code, Modifiers::default());
        event.is_repeat = repeat;
        self.session.dispatch_key_event(&event);
        self.paint()
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f32) -> Result<(), JsValue> {
        self.size = Size::new(width as f32 / scale, height as f32 / scale);
        self.session.resize(self.size);
        self.surface.resize(&self.renderer, (width, height));
        self.paint()
    }

    pub fn counter_label(&self) -> String {
        self.session
            .primitives()
            .iter()
            .find_map(|primitive| match primitive {
                Primitive::Text { content, .. } if content.starts_with("Count ") => {
                    Some(content.to_string())
                }
                _ => None,
            })
            .unwrap_or_default()
    }
}

impl CounterCanvas {
    fn paint(&mut self) -> Result<(), JsValue> {
        self.session.frame().map_err(failure)?;
        let presented = self
            .surface
            .present(
                &mut self.renderer,
                self.session.scene(),
                &mut self.target,
                self.size,
            )
            .map_err(failure)?;
        if !presented {
            return Err(JsValue::from_str("The surface is not drawable"));
        }
        Ok(())
    }
}
