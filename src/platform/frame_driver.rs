//! Frame-driver pieces shared by the native runners: viewport sync, redraw
//! scheduling, input ordering and key routing. Nothing here calls a platform
//! API; each runner supplies its window through [`PlatformWindow`].

use crate::core::ElementId;
use crate::core::app::{AppContext, RedrawSource};
use crate::core::event::{KeyEvent, Modifiers, ScrollEvent};
use crate::core::geometry::Size;
use crate::core::presenter::Presenter;
use crate::core::text_editing::{TextInputCommand, Utf16TextRange};
use crate::elements::element::{
    Element, NativeTextEvent, PointerEvent, PointerEventKind, element_by_id_mut,
};
use crate::platform::window::{
    PlatformInputEvent, PlatformMouseEventKind, PlatformWindow, PlatformWindowEvent,
};
use crate::renderer::Scene;

/// Propagates a platform-reported size change to the single viewport-size owner.
pub(crate) fn synchronize_viewport_after_platform_events(
    context: &mut AppContext,
    viewport_size: Size,
    last_viewport_size: Size,
) -> bool {
    if viewport_size == last_viewport_size {
        return false;
    }

    context.set_viewport_size(viewport_size);
    context.request_window_rebuild();
    true
}

pub(crate) fn mark_platform_event_redraw(event: &PlatformWindowEvent, context: &mut AppContext) {
    let source = match event {
        PlatformWindowEvent::Created
        | PlatformWindowEvent::Minimized(false)
        | PlatformWindowEvent::ReopenRequested => RedrawSource::PlatformLifecycle,
        PlatformWindowEvent::CloseRequested | PlatformWindowEvent::QuitRequested => {
            RedrawSource::PlatformLifecycle
        }
        PlatformWindowEvent::Minimized(true) => return,
        PlatformWindowEvent::Resized(_) => RedrawSource::PlatformResize,
        PlatformWindowEvent::ScaleFactorChanged(_) => RedrawSource::PlatformScaleFactor,
        PlatformWindowEvent::FocusChanged(_) | PlatformWindowEvent::ApplicationActivated(_) => {
            RedrawSource::PlatformFocus
        }
        PlatformWindowEvent::RedrawRequested => RedrawSource::PlatformRedraw,
        PlatformWindowEvent::Input(_) => RedrawSource::PlatformInput,
    };
    context.mark_redraw_from(source);
}

pub(crate) fn schedule_platform_redraw<W: PlatformWindow>(
    window: &W,
    context: &mut AppContext,
    source: RedrawSource,
) {
    if context.request_platform_redraw_from(source)
        && let Err(err) = window.request_redraw()
    {
        panic!("failed to request platform redraw: {}", err);
    }
}

pub(crate) fn append_input_event(
    input: PlatformInputEvent,
    ordered_input_events: &mut Vec<OrderedInputEvent>,
) {
    match input {
        PlatformInputEvent::KeyDown(event) => ordered_input_events.push(OrderedInputEvent::Key {
            is_down: true,
            event,
        }),
        PlatformInputEvent::KeyUp(event) => ordered_input_events.push(OrderedInputEvent::Key {
            is_down: false,
            event,
        }),
        #[cfg(all(target_os = "macos", feature = "metal"))]
        PlatformInputEvent::Ime(event) => {
            ordered_input_events.push(OrderedInputEvent::Text((
                event.into_text_input_event().into(),
                None,
            )));
        }
        #[cfg(not(all(target_os = "macos", feature = "metal")))]
        PlatformInputEvent::Ime(_) => {}
        PlatformInputEvent::Mouse(event) => {
            let kind = match event.kind {
                PlatformMouseEventKind::Down => PointerEventKind::Down,
                PlatformMouseEventKind::Up => PointerEventKind::Up,
                PlatformMouseEventKind::Move => PointerEventKind::Move,
            };
            ordered_input_events.push(OrderedInputEvent::Pointer(
                PointerEvent {
                    kind,
                    position: event.position,
                    button: event.button,
                },
                event.modifiers,
            ));
        }
        PlatformInputEvent::Scroll(event) => {
            ordered_input_events.push(OrderedInputEvent::Scroll(event))
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum OrderedInputEvent {
    /// A pointer event and the modifier keys held with it.
    Pointer(PointerEvent, Modifiers),
    Scroll(ScrollEvent),
    Key {
        is_down: bool,
        event: KeyEvent,
    },
    #[cfg(all(target_os = "macos", feature = "metal"))]
    Text(NativeTextEvent),
    #[cfg(feature = "winit")]
    WinitKeyText(KeyEvent, winit::keyboard::SmolStr),
    #[cfg(feature = "winit")]
    WinitIme(winit::event::Ime),
    #[cfg(feature = "winit")]
    WinitFocus(bool),
    #[cfg(all(target_os = "macos", feature = "metal"))]
    Accessibility(crate::platform::mac::MacAccessibilityActionRequest),
    #[cfg(any(feature = "winit", all(target_os = "macos", feature = "metal")))]
    FileDrag(crate::core::drag::FileDragEvent),
}

/// Route an IME command to its editor without changing the user's focus.
pub(crate) fn dispatch_text_input_event_to<E: Element>(
    presenter: &mut Presenter<E>,
    target: ElementId,
    command: &TextInputCommand,
) -> (bool, bool) {
    dispatch_text_input_batch(presenter, target, command, None, None)
}

/// Keep preedit and selection on one target. On macOS, also pass the
/// original command so a masked field can map its replacement range.
pub(crate) fn dispatch_text_input_batch<E: Element>(
    presenter: &mut Presenter<E>,
    target: ElementId,
    command: &TextInputCommand,
    selection: Option<Utf16TextRange>,
    source: Option<&NativeTextEvent>,
) -> (bool, bool) {
    // A new modal can cover the focused editor before paint updates focus.
    // Cancellation still has to undo the old owner's provisional text.
    let cancel = matches!(command, TextInputCommand::CancelComposition);
    let overlays = if cancel {
        None
    } else {
        presenter.with_input_scene(Scene::overlay_stack)
    };
    presenter.with_event_context(|root, cx| {
        cx.set_overlays(overlays);
        if let Some(modal) = cx.modal_scope()
            && !element_by_id_mut(root, modal).is_some_and(|owner| owner.contains_id(target))
        {
            return false;
        }
        // A closed overlay keeps its editor for the next opening but no
        // longer routes text. Only cancellation may visit that hidden owner.
        let recipient: &mut dyn Element = if cancel && root.text_input_snapshot(target).is_none() {
            let Some(editor) = element_by_id_mut(root, target) else {
                return false;
            };
            if !editor
                .text_input_snapshot(target)
                .is_some_and(|s| s.composition().is_some())
            {
                return false;
            }
            editor
        } else {
            root
        };
        let focused = cx.focused.replace(target);
        let handled = if let Some(packet) = source {
            let mut delivery = cx.with_bounds(cx.layout_bounds());
            delivery.native_text = Some(packet);
            recipient.handle_text_input_command(&mut delivery, command)
        } else {
            recipient.handle_text_input_command(cx, command)
        };
        if handled && let Some(range) = selection {
            recipient
                .handle_text_input_command(cx, &TextInputCommand::SetCompositionSelection(range));
        }
        *cx.focused = focused;
        handled
    })
}

pub(crate) fn mark_deferred_frame_for_retry(context: &mut AppContext, presented: bool) -> bool {
    !presented && context.request_platform_redraw_from(RedrawSource::PlatformRedraw)
}

pub(crate) fn dispatch_key<E>(
    presenter: &mut Presenter<E>,
    context: &mut AppContext,
    is_down: bool,
    event: &KeyEvent,
) -> (bool, bool)
where
    E: Element,
{
    if !should_forward_key_event_to_tree(is_down) {
        return (false, false);
    }
    presenter.dispatch_key_event(context, event)
}

/// Only key-down events reach elements; key-up is consumed by the platform layer.
pub(crate) fn should_forward_key_event_to_tree(is_down: bool) -> bool {
    is_down
}
