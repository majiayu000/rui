//! Translate winit window events and keep the text of a key press with its key.

use crate::core::event::{KeyCode, KeyEvent, Modifiers, MouseButton, ScrollEvent};
use crate::core::geometry::{Point, Size};
use crate::platform::frame_driver::OrderedInputEvent;
use crate::platform::window::{
    PlatformInputEvent, PlatformMouseEvent, PlatformMouseEventKind, PlatformWindowEvent,
};
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::keyboard::{Key, NamedKey};
use winit::window::Window;

/// Logical pixels one scroll-wheel line moves, for devices reporting lines.
const SCROLL_LINE_HEIGHT: f32 = 20.0;

/// Where a pointer that left the window is reported: winit gives no position
/// for it, and no element is this far from the window.
const OUTSIDE_WINDOW: Point = Point::new(-1.0e6, -1.0e6);

/// What translating later events needs from earlier ones: winit reports the
/// pointer position and modifiers apart from the button and key events.
#[derive(Debug, Clone)]
pub(super) struct InputState {
    pub(super) scale_factor: f64,
    cursor: Point,
    modifiers: Modifiers,
    /// The mouse buttons held down, a bit each.
    held_buttons: u8,
}

impl InputState {
    pub(super) fn new(scale_factor: f64) -> Self {
        Self {
            scale_factor,
            cursor: Point::new(0.0, 0.0),
            modifiers: Modifiers::none(),
            held_buttons: 0,
        }
    }

    /// Logical size of `physical` device pixels.
    pub(super) fn logical_size(&self, physical: winit::dpi::PhysicalSize<u32>) -> Size {
        let logical = physical.to_logical::<f32>(self.scale_factor);
        Size::new(logical.width, logical.height)
    }

    /// A late X11 selection reply must not replace a press that began in
    /// this window. A native drop still carries its own complete file list.
    pub(super) fn ignore_file_hover(&self, event: &WindowEvent) -> bool {
        matches!(event, WindowEvent::HoveredFile(_))
            && self.held_buttons & button_bit(winit::event::MouseButton::Left) != 0
    }

    /// The platform event `event` is, if it is one the frame driver uses.
    pub(super) fn translate(&mut self, event: &WindowEvent) -> Option<PlatformWindowEvent> {
        let input = |input| Some(PlatformWindowEvent::Input(input));
        match event {
            WindowEvent::Resized(size) => {
                Some(PlatformWindowEvent::Resized(self.logical_size(*size)))
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = *scale_factor;
                Some(PlatformWindowEvent::ScaleFactorChanged(
                    *scale_factor as f32,
                ))
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.modifiers = Modifiers::none();
                    // A release that goes to another window is not reported.
                    self.held_buttons = 0;
                }
                Some(PlatformWindowEvent::FocusChanged(*focused))
            }
            WindowEvent::Occluded(occluded) => Some(PlatformWindowEvent::Minimized(*occluded)),
            WindowEvent::CloseRequested => Some(PlatformWindowEvent::CloseRequested),
            WindowEvent::RedrawRequested => Some(PlatformWindowEvent::RedrawRequested),
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.modifiers = Modifiers {
                    shift: state.shift_key(),
                    ctrl: state.control_key(),
                    alt: state.alt_key(),
                    meta: state.super_key(),
                };
                None
            }
            WindowEvent::CursorMoved { position, .. } => {
                let position = position.to_logical::<f32>(self.scale_factor);
                self.cursor = Point::new(position.x, position.y);
                input(self.mouse(PlatformMouseEventKind::Move, None))
            }
            // winit reports moves only inside the window, so without this one
            // what the pointer left the window from stays hovered. A held
            // button keeps the moves coming from outside (X11, Windows) or the
            // pointer from leaving (Wayland), and a drag is not to jump.
            // `cursor` keeps the last place in the window: winit on Windows
            // reports no move for a pointer that returns to it, and a press
            // there is at that place.
            WindowEvent::CursorLeft { .. } if self.held_buttons == 0 => {
                input(PlatformInputEvent::Mouse(PlatformMouseEvent {
                    kind: PlatformMouseEventKind::Move,
                    position: OUTSIDE_WINDOW,
                    button: None,
                    modifiers: self.modifiers,
                }))
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let kind = match state {
                    ElementState::Pressed => {
                        self.held_buttons |= button_bit(*button);
                        PlatformMouseEventKind::Down
                    }
                    ElementState::Released => {
                        self.held_buttons &= !button_bit(*button);
                        PlatformMouseEventKind::Up
                    }
                };
                input(self.mouse(kind, Some(mouse_button(*button))))
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (delta_x, delta_y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => {
                        (x * SCROLL_LINE_HEIGHT, y * SCROLL_LINE_HEIGHT)
                    }
                    MouseScrollDelta::PixelDelta(delta) => {
                        let delta = delta.to_logical::<f32>(self.scale_factor);
                        (delta.x, delta.y)
                    }
                };
                input(PlatformInputEvent::Scroll(ScrollEvent {
                    position: self.cursor,
                    delta_x,
                    delta_y,
                    modifiers: self.modifiers,
                }))
            }
            _ => None,
        }
    }

    pub(super) fn keyboard_input(
        &self,
        logical_key: &Key,
        text: Option<&winit::keyboard::SmolStr>,
        state: ElementState,
        repeat: bool,
    ) -> OrderedInputEvent {
        let mut key = KeyEvent::new(key_code(logical_key), self.modifiers);
        key.is_repeat = repeat;
        key.char = text
            .and_then(|text| text.chars().next())
            .filter(|ch| !ch.is_control());
        // A failed dead-key combination can produce two characters for one
        // press. Keep the key for shortcuts and the full text for an editor.
        if state.is_pressed()
            && let (Some(ch), Some(text)) = (key.char, text)
            && text.len() > ch.len_utf8()
            && !text.chars().any(char::is_control)
        {
            return OrderedInputEvent::WinitKeyText(key, text.clone());
        }
        OrderedInputEvent::Key {
            is_down: state.is_pressed(),
            event: key,
        }
    }

    fn mouse(
        &self,
        kind: PlatformMouseEventKind,
        button: Option<MouseButton>,
    ) -> PlatformInputEvent {
        PlatformInputEvent::Mouse(PlatformMouseEvent {
            kind,
            position: self.cursor,
            button,
            modifiers: self.modifiers,
        })
    }
}

/// The current native cursor, sampled when the drop reaches winit. winit 0.30
/// omits the location from the event; the last normal mouse move may predate
/// the entire drag.
pub(super) fn file_drop_position(window: &Window) -> Option<Point> {
    let position = native_cursor_position(window)?.to_logical::<f32>(window.scale_factor());
    Some(Point::new(position.x, position.y))
}

#[cfg(target_os = "linux")]
fn native_cursor_position(window: &Window) -> Option<winit::dpi::PhysicalPosition<i32>> {
    use std::sync::OnceLock;
    use wgpu::rwh::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use x11_dl::xlib::Xlib;

    let RawWindowHandle::Xlib(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let RawDisplayHandle::Xlib(display) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    let display = display.display?;
    static XLIB: OnceLock<Option<Xlib>> = OnceLock::new();
    let xlib = XLIB.get_or_init(|| Xlib::open().ok()).as_ref()?;
    let (mut root, mut child, mut root_x, mut root_y, mut x, mut y, mut mask) =
        (0, 0, 0, 0, 0, 0, 0);
    // The display and window handles belong to this live winit window, and
    // each pointer names writable storage for the corresponding Xlib output.
    let same_screen = unsafe {
        (xlib.XQueryPointer)(
            display.as_ptr().cast(),
            handle.window,
            &mut root,
            &mut child,
            &mut root_x,
            &mut root_y,
            &mut x,
            &mut y,
            &mut mask,
        )
    };
    (same_screen != 0).then(|| winit::dpi::PhysicalPosition::new(x, y))
}

#[cfg(target_os = "windows")]
fn native_cursor_position(window: &Window) -> Option<winit::dpi::PhysicalPosition<i32>> {
    use wgpu::rwh::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let mut point = POINT::default();
    // GetCursorPos fills the point; ScreenToClient converts it relative to
    // the live window represented by the handle.
    let ok = unsafe {
        GetCursorPos(&mut point) != 0 && ScreenToClient(handle.hwnd.get() as _, &mut point) != 0
    };
    ok.then(|| winit::dpi::PhysicalPosition::new(point.x, point.y))
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn native_cursor_position(_window: &Window) -> Option<winit::dpi::PhysicalPosition<i32>> {
    None
}

/// The bit of `button` in [`InputState::held_buttons`]; the buttons winit
/// has no name for share one.
fn button_bit(button: winit::event::MouseButton) -> u8 {
    match button {
        winit::event::MouseButton::Left => 1,
        winit::event::MouseButton::Right => 1 << 1,
        winit::event::MouseButton::Middle => 1 << 2,
        winit::event::MouseButton::Back => 1 << 3,
        winit::event::MouseButton::Forward => 1 << 4,
        winit::event::MouseButton::Other(_) => 1 << 5,
    }
}

fn mouse_button(button: winit::event::MouseButton) -> MouseButton {
    match button {
        winit::event::MouseButton::Left => MouseButton::Left,
        winit::event::MouseButton::Right => MouseButton::Right,
        winit::event::MouseButton::Middle => MouseButton::Middle,
        winit::event::MouseButton::Back => MouseButton::Other(3),
        winit::event::MouseButton::Forward => MouseButton::Other(4),
        winit::event::MouseButton::Other(number) => {
            MouseButton::Other(number.min(u16::from(u8::MAX)) as u8)
        }
    }
}

fn key_code(key: &Key) -> KeyCode {
    match key {
        Key::Named(named) => named_key_code(*named),
        Key::Character(text) => text
            .chars()
            .next()
            .map_or(KeyCode::Unknown(0), character_key_code),
        _ => KeyCode::Unknown(0),
    }
}

fn named_key_code(key: NamedKey) -> KeyCode {
    match key {
        NamedKey::Escape => KeyCode::Escape,
        NamedKey::Tab => KeyCode::Tab,
        NamedKey::CapsLock => KeyCode::CapsLock,
        NamedKey::Shift => KeyCode::Shift,
        NamedKey::Control => KeyCode::Control,
        NamedKey::Alt => KeyCode::Alt,
        NamedKey::Super | NamedKey::Meta => KeyCode::Meta,
        NamedKey::Space => KeyCode::Space,
        NamedKey::Enter => KeyCode::Enter,
        NamedKey::Backspace => KeyCode::Backspace,
        NamedKey::Delete => KeyCode::Delete,
        NamedKey::ArrowUp => KeyCode::ArrowUp,
        NamedKey::ArrowDown => KeyCode::ArrowDown,
        NamedKey::ArrowLeft => KeyCode::ArrowLeft,
        NamedKey::ArrowRight => KeyCode::ArrowRight,
        NamedKey::Home => KeyCode::Home,
        NamedKey::End => KeyCode::End,
        NamedKey::PageUp => KeyCode::PageUp,
        NamedKey::PageDown => KeyCode::PageDown,
        NamedKey::Insert => KeyCode::Insert,
        NamedKey::F1 => KeyCode::F1,
        NamedKey::F2 => KeyCode::F2,
        NamedKey::F3 => KeyCode::F3,
        NamedKey::F4 => KeyCode::F4,
        NamedKey::F5 => KeyCode::F5,
        NamedKey::F6 => KeyCode::F6,
        NamedKey::F7 => KeyCode::F7,
        NamedKey::F8 => KeyCode::F8,
        NamedKey::F9 => KeyCode::F9,
        NamedKey::F10 => KeyCode::F10,
        NamedKey::F11 => KeyCode::F11,
        NamedKey::F12 => KeyCode::F12,
        NamedKey::F13 => KeyCode::F13,
        NamedKey::F14 => KeyCode::F14,
        NamedKey::F15 => KeyCode::F15,
        NamedKey::F16 => KeyCode::F16,
        NamedKey::F17 => KeyCode::F17,
        NamedKey::F18 => KeyCode::F18,
        NamedKey::F19 => KeyCode::F19,
        NamedKey::F20 => KeyCode::F20,
        _ => KeyCode::Unknown(0),
    }
}

fn character_key_code(ch: char) -> KeyCode {
    const LETTERS: [KeyCode; 26] = [
        KeyCode::A,
        KeyCode::B,
        KeyCode::C,
        KeyCode::D,
        KeyCode::E,
        KeyCode::F,
        KeyCode::G,
        KeyCode::H,
        KeyCode::I,
        KeyCode::J,
        KeyCode::K,
        KeyCode::L,
        KeyCode::M,
        KeyCode::N,
        KeyCode::O,
        KeyCode::P,
        KeyCode::Q,
        KeyCode::R,
        KeyCode::S,
        KeyCode::T,
        KeyCode::U,
        KeyCode::V,
        KeyCode::W,
        KeyCode::X,
        KeyCode::Y,
        KeyCode::Z,
    ];
    const DIGITS: [KeyCode; 10] = [
        KeyCode::Key0,
        KeyCode::Key1,
        KeyCode::Key2,
        KeyCode::Key3,
        KeyCode::Key4,
        KeyCode::Key5,
        KeyCode::Key6,
        KeyCode::Key7,
        KeyCode::Key8,
        KeyCode::Key9,
    ];
    let lower = ch.to_ascii_lowercase();
    match lower {
        'a'..='z' => LETTERS[(lower as u8 - b'a') as usize],
        '0'..='9' => DIGITS[(lower as u8 - b'0') as usize],
        ' ' => KeyCode::Space,
        '-' => KeyCode::Minus,
        '=' => KeyCode::Equal,
        '[' => KeyCode::BracketLeft,
        ']' => KeyCode::BracketRight,
        '\\' => KeyCode::Backslash,
        ';' => KeyCode::Semicolon,
        '\'' => KeyCode::Quote,
        ',' => KeyCode::Comma,
        '.' => KeyCode::Period,
        '/' => KeyCode::Slash,
        '`' => KeyCode::Backquote,
        _ => KeyCode::Unknown(ch as u32),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elements::element::{PointerEvent, PointerEventKind};
    use std::cell::Cell;
    use std::rc::Rc;
    use winit::dpi::PhysicalPosition;
    use winit::event::DeviceId;

    /// The pointer event the window dispatches for `event`, if it is one.
    fn pointer(state: &mut InputState, event: &WindowEvent) -> Option<PointerEvent> {
        let PlatformWindowEvent::Input(PlatformInputEvent::Mouse(mouse)) =
            state.translate(event)?
        else {
            return None;
        };
        Some(PointerEvent {
            kind: match mouse.kind {
                PlatformMouseEventKind::Down => PointerEventKind::Down,
                PlatformMouseEventKind::Up => PointerEventKind::Up,
                PlatformMouseEventKind::Move => PointerEventKind::Move,
            },
            position: mouse.position,
            button: mouse.button,
        })
    }

    fn moved(x: f64, y: f64) -> WindowEvent {
        WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(x, y),
        }
    }

    fn left() -> WindowEvent {
        WindowEvent::CursorLeft {
            device_id: DeviceId::dummy(),
        }
    }

    fn button(state: ElementState) -> WindowEvent {
        WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state,
            button: winit::event::MouseButton::Left,
        }
    }

    #[test]
    fn a_local_press_ignores_late_file_hovers_but_not_drops() {
        let mut input = InputState::new(1.0);
        let hover = WindowEvent::HoveredFile("late".into());
        assert!(!input.ignore_file_hover(&hover));
        input.translate(&button(ElementState::Pressed));
        assert!(input.ignore_file_hover(&hover));
        assert!(!input.ignore_file_hover(&WindowEvent::DroppedFile("actual".into())));
        input.translate(&button(ElementState::Released));
        assert!(!input.ignore_file_hover(&hover));
        input.translate(&button(ElementState::Pressed));
        input.translate(&WindowEvent::Focused(false));
        assert!(!input.ignore_file_hover(&hover));
    }

    #[test]
    fn a_pointer_that_left_the_window_hovers_nothing() {
        let hovered = Rc::new(Cell::new(false));
        let seen = Rc::clone(&hovered);
        let mut session = crate::testing::mount(Size::new(200.0, 100.0), move |_| {
            let seen = Rc::clone(&seen);
            crate::elements::div()
                .w(200.0)
                .h(100.0)
                .on_hover(move |hovered| seen.set(hovered))
        })
        .expect("mount");
        let mut state = InputState::new(2.0);

        let over = pointer(&mut state, &moved(200.0, 100.0)).expect("a move");
        assert_eq!(over.position, Point::new(100.0, 50.0));
        session.dispatch_pointer_event(over);
        assert!(hovered.get());

        // winit reports no move once the pointer is outside the window.
        if let Some(away) = pointer(&mut state, &left()) {
            session.dispatch_pointer_event(away);
        }
        assert!(
            !hovered.get(),
            "the pointer left the window and its last place in it is still hovered"
        );
    }

    #[test]
    fn a_pointer_dragged_out_of_the_window_is_still_followed() {
        let mut state = InputState::new(1.0);
        pointer(&mut state, &moved(10.0, 20.0)).expect("a move");
        pointer(&mut state, &button(ElementState::Pressed)).expect("a press");
        // The window goes on getting the moves of a pointer it holds a button
        // of: the drag is not sent out of the window when it crosses the edge.
        assert!(pointer(&mut state, &left()).is_none());
        let outside = pointer(&mut state, &moved(-30.0, 20.0)).expect("a move");
        assert_eq!(outside.position, Point::new(-30.0, 20.0));

        let released = pointer(&mut state, &button(ElementState::Released)).expect("a release");
        assert_eq!(released.position, Point::new(-30.0, 20.0));
        let away = pointer(&mut state, &left()).expect("a move out of the window");
        assert_eq!(away.kind, PointerEventKind::Move);
        // A press with no move before it is where the pointer was last seen.
        let pressed = pointer(&mut state, &button(ElementState::Pressed)).expect("a press");
        assert_eq!(pressed.position, Point::new(-30.0, 20.0));
    }

    #[test]
    fn letters_digits_and_named_keys_map_to_key_codes() {
        assert_eq!(key_code(&Key::Character("A".into())), KeyCode::A);
        assert_eq!(key_code(&Key::Character("7".into())), KeyCode::Key7);
        assert_eq!(key_code(&Key::Named(NamedKey::Enter)), KeyCode::Enter);
        assert_eq!(key_code(&Key::Named(NamedKey::F12)), KeyCode::F12);
    }

    #[test]
    fn sizes_are_logical_at_the_window_scale() {
        let mut state = InputState::new(2.0);
        let Some(PlatformWindowEvent::Resized(size)) = state.translate(&WindowEvent::Resized(
            winit::dpi::PhysicalSize::new(200, 100),
        )) else {
            panic!("a resize should translate to Resized");
        };
        assert_eq!(size, Size::new(100.0, 50.0));
    }
}
