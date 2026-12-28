//! One winit window: its presenter, wgpu surface and frame.

mod frame_size;

use self::frame_size::FrameSize;
use super::UserEvent;
use super::accessibility::WindowAccessibility;
use super::accessibility_diff::{Activation, WholeTree};
use super::clipboard::WindowClipboard;
use super::ime::ImeSession;
use super::input::{InputState, file_drop_position};
use crate::core::ElementId;
use crate::core::app::{AppContext, RedrawSource};
use crate::core::drag::FileDragEvent;
use crate::core::event::{Cursor, Event, KeyEvent};
use crate::core::frame_pipeline::{
    FramePipeline, FramePipelineError, FramePresentation, FrameStage, IdlePolicy,
};
use crate::core::geometry::{Bounds, Point, Size};
use crate::core::presenter::Presenter;
use crate::core::text_editing::TextInputCommand;
use crate::core::window::{WindowId, WindowOptions};
use crate::elements::element::{Element, PointerEventKind};
use crate::platform::accessibility_request::{
    AccessibilityRequest, dispatch_accessibility_request,
};
use crate::platform::frame_driver::{
    OrderedInputEvent, append_input_event, dispatch_key, dispatch_text_input_event_to,
    mark_deferred_frame_for_retry, mark_platform_event_redraw, schedule_platform_redraw,
    synchronize_viewport_after_platform_events,
};
use crate::platform::window::{
    PlatformWindow, PlatformWindowError, PlatformWindowEvent, PlatformWindowFeatures,
    PlatformWindowState,
};
use crate::renderer::RendererResourceLimits;
use crate::renderer::wgpu::{RetainedTarget, WgpuRenderer, WindowSurface};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::{Ime, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};
use winit::window::CursorIcon;

pub(super) const PLATFORM: &str = "winit";

/// The winit window behind the shared [`PlatformWindow`] contract.
pub(super) struct WinitWindow {
    window: Arc<winit::window::Window>,
    /// The cursor last shown, so a pointer move over the same element sets none.
    cursor: Cell<Cursor>,
    ime: Cell<ImeSession>,
    last_ime_area: Cell<Option<Bounds>>,
    clipboard: WindowClipboard,
    /// The title last set, which names the window to screen readers. winit
    /// cannot read it back on X11.
    title: String,
}

impl WinitWindow {
    /// Point the system input method at the focused field's painted caret.
    fn sync_ime<E: Element>(&self, presenter: &mut Presenter<E>) -> bool {
        let mut session = self.ime.get();
        let (focused, redraw) = session.sync_focus(presenter);
        if matches!(session, ImeSession::Inactive) {
            self.disable_ime();
        }
        if let Some((id, text)) = focused {
            if matches!(self.ime.get(), ImeSession::Inactive) {
                self.ime.set(ImeSession::Waiting(id));
                self.window.set_ime_allowed(true);
            }
            if matches!(
                self.ime.get(),
                ImeSession::Active(_) | ImeSession::Composing(_)
            ) && let Some(bounds) = text.caret_bounds()
                && self.last_ime_area.get() != Some(bounds)
            {
                self.last_ime_area.set(Some(bounds));
                self.window.set_ime_cursor_area(
                    LogicalPosition::new(bounds.x(), bounds.y()),
                    LogicalSize::new(bounds.width().max(1.0), bounds.height().max(1.0)),
                );
            }
        }
        redraw
    }

    fn release_ime_if_focus_changed<E: Element>(
        &self,
        presenter: &mut Presenter<E>,
        focused: Option<ElementId>,
    ) -> bool {
        let mut session = self.ime.get();
        let (released, redraw) = session.release_if_focus_changed(presenter, focused);
        if released {
            self.disable_ime();
        }
        redraw
    }

    fn disable_ime(&self) {
        if !matches!(self.ime.replace(ImeSession::Inactive), ImeSession::Inactive) {
            self.last_ime_area.set(None);
            self.window.set_ime_allowed(false);
        }
    }

    /// Show the cursor the elements under the pointer asked for.
    fn show_cursor(&self, cursor: Cursor) {
        if self.cursor.replace(cursor) == cursor {
            return;
        }
        self.window.set_cursor(match cursor {
            Cursor::Default => CursorIcon::Default,
            Cursor::Pointer => CursorIcon::Pointer,
            Cursor::Text => CursorIcon::Text,
            Cursor::Crosshair => CursorIcon::Crosshair,
            Cursor::Move => CursorIcon::Move,
            Cursor::NotAllowed => CursorIcon::NotAllowed,
            Cursor::Grab => CursorIcon::Grab,
            Cursor::Grabbing => CursorIcon::Grabbing,
            Cursor::ResizeNS => CursorIcon::NsResize,
            Cursor::ResizeEW => CursorIcon::EwResize,
            Cursor::ResizeNESW => CursorIcon::NeswResize,
            Cursor::ResizeNWSE => CursorIcon::NwseResize,
            Cursor::Wait => CursorIcon::Wait,
            Cursor::Progress => CursorIcon::Progress,
        });
    }
}

impl PlatformWindow for WinitWindow {
    fn platform_name(&self) -> &'static str {
        PLATFORM
    }

    fn features(&self) -> PlatformWindowFeatures {
        PlatformWindowFeatures {
            clipboard: self.clipboard.is_available(),
            renderer_attachment: false,
            ..PlatformWindowFeatures::supported()
        }
    }

    fn state(&self) -> Result<PlatformWindowState, PlatformWindowError> {
        let scale_factor = self.window.scale_factor();
        let size = self.window.inner_size().to_logical::<f32>(scale_factor);
        Ok(PlatformWindowState {
            size: Size::new(size.width, size.height),
            scale_factor: scale_factor as f32,
            focused: self.window.has_focus(),
            visible: self.window.is_visible().unwrap_or(true),
            renderer_attached: true,
        })
    }

    fn set_title(&mut self, title: &str) -> Result<(), PlatformWindowError> {
        self.window.set_title(title);
        self.title = title.to_string();
        Ok(())
    }

    fn request_redraw(&self) -> Result<(), PlatformWindowError> {
        self.window.request_redraw();
        Ok(())
    }

    fn read_clipboard_text(&mut self) -> Result<String, PlatformWindowError> {
        self.clipboard.read_text()
    }

    fn write_clipboard_text(&mut self, text: &str) -> Result<(), PlatformWindowError> {
        self.clipboard.write_text(text)
    }
}

/// Creating a window, its surface or its renderer, or using the clipboard, failed.
pub(super) fn backend_error(message: impl std::fmt::Display) -> PlatformWindowError {
    PlatformWindowError::backend(PLATFORM, message.to_string())
}

/// One open window, behind the type the runner stores.
pub(crate) trait WinitWindowDriver {
    fn id(&self) -> WindowId;
    fn winit_id(&self) -> winit::window::WindowId;
    /// Queue `event` for the next frame.
    fn push_event(&mut self, event: &WindowEvent);
    /// Take a screen reader's request for the tree or an action.
    fn accessibility_event(&mut self, event: accesskit_winit::WindowEvent);
    /// Handle the queued events and draw if there is work. `context` has this
    /// window active. Returns whether the window asked to close.
    fn run_iteration(&mut self, context: &mut AppContext) -> bool;
}

/// A winit window with its surface and renderer, before its content is
/// attached.
pub(crate) struct WinitWindowParts {
    id: WindowId,
    window: Arc<winit::window::Window>,
    renderer: WgpuRenderer,
    surface: WindowSurface,
    clipboard: WindowClipboard,
    accessibility: WindowAccessibility,
    title: String,
    input: InputState,
    viewport_size: Size,
    /// The refresh interval of the window's monitor, when it reports one.
    frame_interval: Option<Duration>,
}

impl WinitWindowParts {
    /// Create the window for `options` and its surface and renderer.
    pub(super) fn create(
        event_loop: &ActiveEventLoop,
        instance: &wgpu::Instance,
        id: WindowId,
        options: &WindowOptions,
        clipboard: WindowClipboard,
        accessibility_proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self, PlatformWindowError> {
        // AccessKit's adapter must exist before the window is first shown.
        let window = Arc::new(
            event_loop
                .create_window(window_attributes(options).with_visible(false))
                .map_err(backend_error)?,
        );
        let whole = WholeTree::default();
        let activation = Activation {
            window_id: window.id(),
            proxy: accessibility_proxy.clone(),
            whole: whole.clone(),
        };
        let adapter = accesskit_winit::Adapter::with_mixed_handlers(
            event_loop,
            &window,
            activation,
            accessibility_proxy,
        );
        window.set_visible(true);
        let surface = instance
            .create_surface(Arc::clone(&window))
            .map_err(backend_error)?;
        let physical = window.inner_size();
        let (renderer, surface) = WgpuRenderer::with_surface(
            instance,
            surface,
            (physical.width, physical.height),
            RendererResourceLimits::default(),
        )?;
        let frame_interval = window
            .current_monitor()
            .and_then(|monitor| monitor.refresh_rate_millihertz())
            .map(|millihertz| Duration::from_secs_f64(1000.0 / f64::from(millihertz)));
        let device = crate::renderer::Renderer::diagnostics(&renderer).device;
        log::info!(
            "winit window presenting through {} on {}",
            device.backend,
            device.device_name
        );
        let input = InputState::new(window.scale_factor());
        let viewport_size = input.logical_size(physical);
        Ok(Self {
            id,
            window,
            clipboard,
            accessibility: WindowAccessibility::new(Some(adapter), whole),
            title: options.title.clone(),
            renderer,
            surface,
            input,
            viewport_size,
            frame_interval,
        })
    }
}

/// Attach `build_root` to a created window and build its first tree.
/// `context` has the window active.
pub(crate) fn winit_window<F, E>(
    context: &mut AppContext,
    parts: WinitWindowParts,
    mut build_root: F,
) -> Box<dyn WinitWindowDriver>
where
    F: FnMut(&mut AppContext) -> E + 'static,
    E: Element + 'static,
{
    if let Some(interval) = parts.frame_interval {
        context.set_frame_interval(interval);
    }
    // AppContext is the single owner of viewport size. The window's frame state
    // and its presenter start from the same size, so its first build and its
    // first layout agree.
    context.set_viewport_size(parts.viewport_size);
    let root = build_root(context);
    let presenter = Presenter::with_root(parts.viewport_size, root);
    parts.window.request_redraw();
    Box::new(WindowDriver {
        id: parts.id,
        window: WinitWindow {
            window: parts.window,
            cursor: Cell::new(Cursor::Default),
            title: parts.title,
            ime: Cell::new(ImeSession::Inactive),
            last_ime_area: Cell::new(None),
            clipboard: parts.clipboard,
        },
        renderer: parts.renderer,
        surface: parts.surface,
        retained: RetainedTarget::new(),
        presenter,
        build_root,
        accessibility: parts.accessibility,
        input: parts.input,
        last_viewport_size: parts.viewport_size,
        events: Vec::new(),
        file_drag: NativeFileDrag::default(),
    })
}

#[derive(Default)]
struct NativeFileDrag {
    hovered: Vec<PathBuf>,
    dropped: Vec<PathBuf>,
    drop_position: Option<Point>,
}

impl NativeFileDrag {
    fn push(
        &mut self,
        event: &WindowEvent,
        position: impl FnOnce() -> Option<Point>,
        events: &mut Vec<QueuedEvent>,
    ) -> bool {
        // winit sends one consecutive event per file. Sample the native drop
        // position once, even if it is unavailable.
        if let WindowEvent::DroppedFile(path) = event {
            if self.dropped.is_empty() {
                self.drop_position = position();
            }
            self.dropped.push(path.clone());
            return true;
        }
        self.finish_drop(events);
        match event {
            WindowEvent::HoveredFile(path) => {
                if let Some(QueuedEvent::FileDrag(FileDragEvent::Entered { paths, .. })) =
                    events.last_mut()
                {
                    paths.push(path.clone());
                    self.hovered.push(path.clone());
                } else if let Some(position) = position() {
                    // A later batch can extend a hover that was already dispatched.
                    if !self.hovered.is_empty() {
                        events.push(QueuedEvent::FileDrag(FileDragEvent::Exited));
                    }
                    self.hovered.push(path.clone());
                    events.push(QueuedEvent::FileDrag(FileDragEvent::Entered {
                        position,
                        paths: self.hovered.clone(),
                    }));
                }
            }
            // An X11 selection reply can arrive after the drag left. A new
            // press starts a separate gesture and must still reach the tree.
            WindowEvent::HoveredFileCancelled
            | WindowEvent::MouseInput {
                state: winit::event::ElementState::Pressed,
                button: winit::event::MouseButton::Left,
                ..
            } => {
                if !self.hovered.is_empty() {
                    self.hovered.clear();
                    events.push(QueuedEvent::FileDrag(FileDragEvent::Exited));
                }
                return matches!(event, WindowEvent::HoveredFileCancelled);
            }
            _ => return false,
        }
        true
    }

    fn finish_drop(&mut self, events: &mut Vec<QueuedEvent>) {
        if self.dropped.is_empty() {
            return;
        }
        let paths = std::mem::take(&mut self.dropped);
        let hovered = std::mem::take(&mut self.hovered);
        let Some(position) = self.drop_position.take() else {
            log::warn!("winit file drop did not have a native cursor position");
            events.push(QueuedEvent::FileDrag(FileDragEvent::Exited));
            return;
        };
        if !hovered.is_empty() && hovered != paths {
            events.push(QueuedEvent::FileDrag(FileDragEvent::Exited));
        }
        // Keep the paths until dispatch, when we know if the hover survived.
        events.push(QueuedEvent::FileDrag(FileDragEvent::Entered {
            position,
            paths,
        }));
        events.push(QueuedEvent::FileDrag(FileDragEvent::Dropped { position }));
    }
}

enum QueuedEvent {
    Platform(PlatformWindowEvent),
    Key(OrderedInputEvent),
    Ime(Ime),
    FileDrag(FileDragEvent),
}

struct WindowDriver<F, E> {
    id: WindowId,
    window: WinitWindow,
    renderer: WgpuRenderer,
    surface: WindowSurface,
    /// This window's last frame, so each frame redraws only what changed.
    retained: RetainedTarget,
    presenter: Presenter<E>,
    build_root: F,
    accessibility: WindowAccessibility,
    input: InputState,
    last_viewport_size: Size,
    events: Vec<QueuedEvent>,
    file_drag: NativeFileDrag,
}

impl<F, E> WinitWindowDriver for WindowDriver<F, E>
where
    F: FnMut(&mut AppContext) -> E,
    E: Element,
{
    fn id(&self) -> WindowId {
        self.id
    }

    fn winit_id(&self) -> winit::window::WindowId {
        self.window.window.id()
    }

    fn push_event(&mut self, event: &WindowEvent) {
        self.accessibility
            .process_window_event(&self.window.window, event);
        if self.input.ignore_file_hover(event) {
            self.file_drag.finish_drop(&mut self.events);
            return;
        }
        if self.file_drag.push(
            event,
            || file_drop_position(&self.window.window),
            &mut self.events,
        ) {
            return;
        }
        if let WindowEvent::Ime(event) = event {
            self.events.push(QueuedEvent::Ime(event.clone()));
        } else if let WindowEvent::KeyboardInput { event, .. } = event {
            self.events.push(QueuedEvent::Key(self.input.keyboard_input(
                &event.logical_key,
                event.text.as_ref(),
                event.state,
                event.repeat,
            )));
        } else if let Some(event) = self.input.translate(event) {
            self.events.push(QueuedEvent::Platform(event));
        }
    }

    fn accessibility_event(&mut self, event: accesskit_winit::WindowEvent) {
        if self.accessibility.handle_event(event) {
            self.window.window.request_redraw();
        }
    }

    fn run_iteration(&mut self, context: &mut AppContext) -> bool {
        // Elements queue action feedback only while a reader can hear it.
        let reading = self.accessibility.is_reading();
        self.presenter
            .set_accessibility_announcements_enabled(reading);
        if self.accessibility.has_requests() {
            context.mark_redraw_from(RedrawSource::PlatformInput);
        }
        let accessibility_requests = self.accessibility.take_requests();
        self.file_drag.finish_drop(&mut self.events);
        let mut frame_size = FrameSize::new(self.last_viewport_size);
        let mut ordered = Vec::new();
        let mut close_requested = false;
        for event in std::mem::take(&mut self.events) {
            let event = match event {
                QueuedEvent::Platform(event) => event,
                QueuedEvent::Key(event) => {
                    context.mark_redraw_from(RedrawSource::PlatformInput);
                    ordered.push(event);
                    continue;
                }
                QueuedEvent::Ime(event) => {
                    context.mark_redraw_from(RedrawSource::PlatformInput);
                    append_winit_ime(event, &mut ordered);
                    continue;
                }
                QueuedEvent::FileDrag(drag) => {
                    context.mark_redraw_from(RedrawSource::PlatformInput);
                    ordered.push(OrderedInputEvent::FileDrag(drag));
                    continue;
                }
            };
            mark_platform_event_redraw(&event, context);
            match event {
                event @ (PlatformWindowEvent::Resized(_)
                | PlatformWindowEvent::ScaleFactorChanged(_)) => {
                    frame_size.update(&event, || {
                        self.input.logical_size(self.window.window.inner_size())
                    });
                }
                PlatformWindowEvent::FocusChanged(focused) => {
                    ordered.push(OrderedInputEvent::WinitFocus(focused))
                }
                PlatformWindowEvent::CloseRequested => close_requested = true,
                PlatformWindowEvent::Input(input) => append_input_event(input, &mut ordered),
                _ => {}
            }
        }

        let viewport_size = frame_size.logical;
        let viewport_changed = synchronize_viewport_after_platform_events(
            context,
            viewport_size,
            self.last_viewport_size,
        );
        if viewport_changed {
            schedule_platform_redraw(&self.window, context, RedrawSource::PlatformResize);
        }
        if frame_size.surface_changed {
            let physical = self.window.window.inner_size();
            self.surface
                .resize(&self.renderer, (physical.width, physical.height));
        }

        let Self {
            window,
            renderer,
            surface,
            retained,
            presenter,
            build_root,
            accessibility,
            ..
        } = self;
        let outcome = FramePipeline::run_frame(
            context,
            presenter,
            build_root,
            viewport_size,
            IdlePolicy::SkipWhenIdle,
            |presenter, context| {
                dispatch_events(
                    presenter,
                    context,
                    window,
                    viewport_changed.then_some(viewport_size),
                    close_requested,
                    &ordered,
                );
                dispatch_accessibility_requests(
                    presenter,
                    context,
                    window,
                    &accessibility_requests,
                    accessibility.published_tree(),
                );
                Ok(())
            },
            |presenter, _context| {
                let presented = surface
                    .present(renderer, presenter.scene(), retained, viewport_size)
                    .map_err(|err| {
                        FramePipelineError::stage(FrameStage::Present, err.to_string())
                    })?;
                Ok(if presented {
                    FramePresentation::Presented(Some(crate::renderer::Renderer::diagnostics(
                        renderer,
                    )))
                } else {
                    FramePresentation::Deferred
                })
            },
        );
        let frame_ran = match outcome {
            Ok(Some(outcome)) => {
                self.last_viewport_size = viewport_size;
                if self.window.sync_ime(&mut self.presenter) {
                    schedule_platform_redraw(&self.window, context, RedrawSource::PlatformInput);
                }
                if mark_deferred_frame_for_retry(context, outcome.presented) {
                    self.window.window.request_redraw();
                }
                true
            }
            Ok(None) => false,
            Err(err) => panic!("frame failed: {err}"),
        };
        if self.accessibility.is_reading() && (frame_ran || self.accessibility.needs_tree()) {
            self.accessibility.publish(
                &mut self.presenter,
                &self.window.title,
                self.input.scale_factor,
            );
        }
        close_requested
    }
}

fn append_winit_ime(event: Ime, ordered: &mut Vec<OrderedInputEvent>) {
    // winit sends an empty preedit immediately before a commit. Keep the
    // composition intact when the two events arrive in this frame.
    if matches!(&event, Ime::Commit(_))
        && matches!(
            ordered.last(),
            Some(OrderedInputEvent::WinitIme(Ime::Preedit(text, _))) if text.is_empty()
        )
    {
        ordered.pop();
    }
    ordered.push(OrderedInputEvent::WinitIme(event));
}

fn window_attributes(options: &WindowOptions) -> winit::window::WindowAttributes {
    let size = |size: Size| winit::dpi::LogicalSize::new(size.width, size.height);
    let mut attributes = winit::window::Window::default_attributes()
        .with_title(options.title.clone())
        .with_inner_size(size(options.size))
        .with_resizable(options.resizable)
        .with_decorations(options.decorations)
        .with_transparent(options.transparent);
    if let Some(min_size) = options.min_size {
        attributes = attributes.with_min_inner_size(size(min_size));
    }
    if let Some(max_size) = options.max_size {
        attributes = attributes.with_max_inner_size(size(max_size));
    }
    attributes
}

/// Dispatch the screen reader requests that arrived since the last frame,
/// checked against the tree the platform holds.
fn dispatch_accessibility_requests<E: Element>(
    presenter: &mut Presenter<E>,
    context: &mut AppContext,
    window: &WinitWindow,
    requests: &[(ElementId, AccessibilityRequest)],
    published: Option<&crate::core::accessibility::AccessibilityTree>,
) {
    for (id, request) in requests {
        let (handled, redraw_requested) =
            dispatch_accessibility_request(presenter, *id, request, published, PLATFORM);
        if handled || redraw_requested {
            schedule_platform_redraw(window, context, RedrawSource::PlatformInput);
        }
    }
}

fn dispatch_winit_key<E: Element>(
    presenter: &mut Presenter<E>,
    context: &mut AppContext,
    is_down: bool,
    event: &KeyEvent,
    text: Option<&str>,
) -> (bool, bool) {
    // As on macOS, a typed character goes to a focused text input
    // as text instead of as a key press.
    if is_down
        && !event.modifiers.ctrl
        && !event.modifiers.meta
        && let Some(ch) = event.char
        && let Some(target) = presenter.focused_element()
        && presenter.root().text_input_snapshot(target).is_some()
    {
        return dispatch_text_input_event_to(
            presenter,
            target,
            &TextInputCommand::InsertText(text.map_or_else(|| ch.to_string(), str::to_owned)),
        );
    }
    dispatch_key(presenter, context, is_down, event)
}

/// The `DispatchEvents` stage for a winit window.
fn dispatch_events<E: Element>(
    presenter: &mut Presenter<E>,
    context: &mut AppContext,
    window: &WinitWindow,
    resized: Option<Size>,
    close_requested: bool,
    ordered: &[OrderedInputEvent],
) {
    if let Some(size) = resized {
        presenter.handle_window_event(&Event::WindowResize {
            width: size.width,
            height: size.height,
        });
    }
    if close_requested {
        presenter.handle_window_event(&Event::WindowClose);
        schedule_platform_redraw(window, context, RedrawSource::PlatformLifecycle);
    }
    if presenter.dispatch_menu_actions(context) {
        schedule_platform_redraw(window, context, RedrawSource::PlatformInput);
    }
    for event in ordered {
        let (handled, redraw_requested, source) = match event {
            OrderedInputEvent::Pointer(event, modifiers) => {
                let dispatch = presenter.dispatch_winit_pointer(event, *modifiers);
                if matches!(event.kind, PointerEventKind::Move) {
                    window.show_cursor(presenter.cursor());
                }
                (
                    dispatch.stopped,
                    dispatch.redraw_requested,
                    RedrawSource::Element,
                )
            }
            OrderedInputEvent::FileDrag(event) => {
                let dispatch = presenter.dispatch_winit_file_drag(event);
                (
                    dispatch.stopped,
                    dispatch.redraw_requested,
                    RedrawSource::Element,
                )
            }
            OrderedInputEvent::Scroll(event) => {
                let (handled, redraw_requested) = presenter.dispatch_scroll_event(event);
                (handled, redraw_requested, RedrawSource::Element)
            }
            OrderedInputEvent::Key { is_down, event } => {
                let (handled, redraw_requested) =
                    dispatch_winit_key(presenter, context, *is_down, event, None);
                (handled, redraw_requested, RedrawSource::PlatformInput)
            }
            OrderedInputEvent::WinitKeyText(event, text) => {
                let (handled, redraw_requested) =
                    dispatch_winit_key(presenter, context, true, event, Some(text));
                (handled, redraw_requested, RedrawSource::PlatformInput)
            }
            OrderedInputEvent::WinitFocus(focused) => {
                presenter.handle_window_focus(*focused);
                (true, false, RedrawSource::PlatformFocus)
            }
            OrderedInputEvent::WinitIme(event) => {
                let mut session = window.ime.get();
                let (handled, redraw_requested) = session.dispatch(presenter, event);
                if matches!(session, ImeSession::Inactive) {
                    window.disable_ime();
                } else {
                    window.ime.set(session);
                }
                (handled, redraw_requested, RedrawSource::PlatformInput)
            }
            // Native text and accessibility from AppKit are queued by its runner.
            #[cfg(all(target_os = "macos", feature = "metal"))]
            OrderedInputEvent::Text(_) | OrderedInputEvent::Accessibility(_) => continue,
        };
        let focused = presenter.focused_element();
        let cancelled = window.release_ime_if_focus_changed(presenter, focused);
        if handled || redraw_requested || cancelled {
            schedule_platform_redraw(window, context, source);
        }
    }
    if context.consume_runtime_view_notification() {
        schedule_platform_redraw(window, context, RedrawSource::ViewNotification);
    }
}

#[cfg(test)]
#[path = "window_tests.rs"]
mod tests;
