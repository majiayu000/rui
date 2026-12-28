//! Logical ownership and targeted dispatch for macOS text input sessions.

use crate::core::ElementId;
use crate::core::presenter::Presenter;
use crate::core::text_editing::{
    TextEditError, TextInputCommand, TextInputSnapshot, Utf16TextRange,
};
use crate::elements::element::{Element, NativeTextCoordinates, NativeTextEvent, element_by_id};
use crate::elements::{Input, TextArea};
use crate::platform::frame_driver::{
    OrderedInputEvent, dispatch_text_input_batch, dispatch_text_input_event_to,
};
use crate::platform::mac::window::MacWindow;

#[derive(Default)]
pub(crate) struct NativeImeState {
    composition_owner: Option<ElementId>,
    // Only for legacy event consumers. Never expose this through AppKit's
    // display snapshot, which may intentionally hide the accepted text.
    accepted_mark: Option<String>,
}

impl NativeImeState {
    fn discard_owner(&mut self) -> Option<ElementId> {
        self.accepted_mark = None;
        self.composition_owner.take()
    }

    pub(crate) fn target_for_event(
        &mut self,
        event: &TextInputCommand,
        focused: Option<ElementId>,
    ) -> Option<ElementId> {
        match event {
            TextInputCommand::Undo
            | TextInputCommand::Redo
            | TextInputCommand::SetAccessibilitySelection(_) => focused,
            TextInputCommand::InsertText(_) | TextInputCommand::InsertTextReplacing { .. } => {
                focused
            }
            TextInputCommand::BeginComposition(_)
            | TextInputCommand::BeginCompositionReplacing { .. } => {
                self.accepted_mark = None;
                self.composition_owner = focused;
                focused
            }
            TextInputCommand::UpdateComposition(_)
            | TextInputCommand::UpdateCompositionReplacing { .. }
            | TextInputCommand::SetCompositionSelection(_) => self.composition_owner,
            TextInputCommand::CommitComposition(_)
            | TextInputCommand::CommitCurrentComposition { .. }
            | TextInputCommand::CommitCompositionReplacing { .. }
            | TextInputCommand::CancelComposition => self.composition_owner.take(),
        }
    }

    pub(crate) fn cancel_owner_after_focus_change(
        &mut self,
        focused: Option<ElementId>,
        owner_exists: bool,
    ) -> Option<ElementId> {
        if self.composition_owner.is_some() && (self.composition_owner != focused || !owner_exists)
        {
            self.discard_owner()
        } else {
            None
        }
    }
}

// AppKit already reflects the last callback in this window's batch, even if
// the earlier callbacks were drained separately before sendEvent.
pub(super) fn should_discard_marked_text(requested: bool, pending: &[OrderedInputEvent]) -> bool {
    use TextInputCommand::{BeginComposition, BeginCompositionReplacing};
    requested
        && !pending.iter().any(|event| {
            matches!(
                event,
                OrderedInputEvent::Text((
                    BeginComposition(_) | BeginCompositionReplacing { .. },
                    _
                ))
            )
        })
}

fn masked_mark_in_doubt(packet: &NativeTextEvent) -> bool {
    matches!(
        packet.1,
        Some(NativeTextCoordinates::Masked {
            check_mark: true,
            ..
        })
    )
}

pub(super) fn should_restore_marked_text(
    packet: &NativeTextEvent,
    pending: &[OrderedInputEvent],
) -> bool {
    if masked_mark_in_doubt(packet) {
        // A following insert may still be a commit. Only the last callback
        // can tell us whether the original composition survived the batch.
        return !pending.iter().any(
            |event| matches!(event, OrderedInputEvent::Text(next) if masked_mark_in_doubt(next)),
        );
    }
    matches!(
        packet.0,
        TextInputCommand::CommitComposition(_)
            | TextInputCommand::CommitCurrentComposition { .. }
            | TextInputCommand::CommitCompositionReplacing { .. }
            | TextInputCommand::CancelComposition
    )
}

// An attempted commit at a masked boundary may have left the old mark alive.
// Preserve the replacement range and route the next callback to that mark.
fn resume_mark(packet: &NativeTextEvent) -> Option<NativeTextEvent> {
    use TextInputCommand::*;
    let command = match &packet.0 {
        BeginComposition(text) => UpdateComposition(text.clone()),
        BeginCompositionReplacing {
            text,
            replacement_range,
        } => UpdateCompositionReplacing {
            text: text.clone(),
            replacement_range: *replacement_range,
        },
        InsertText(text) => CommitComposition(text.clone()),
        InsertTextReplacing {
            text,
            replacement_range,
        } => CommitCompositionReplacing {
            text: text.clone(),
            replacement_range: *replacement_range,
        },
        _ => return None,
    };
    Some((command, packet.1.clone()))
}

pub(crate) fn dispatch_text_input_event<E: Element>(
    presenter: &mut Presenter<E>,
    window: &MacWindow,
    ime_state: &mut NativeImeState,
    packet: &NativeTextEvent,
    pending: &[OrderedInputEvent],
) -> (bool, bool) {
    // A multiline password edit did not change AppKit's projected text.
    // Its owner may still have ended the mark before this callback arrived.
    let projected = !matches!(packet.1, Some(NativeTextCoordinates::Unprojected(_)));
    let event = &packet.0;
    if projected && (!masked_mark_in_doubt(packet) || ime_state.composition_owner.is_none()) {
        window.content_view.capture_preedit_snapshot(event, || {
            presenter
                .root()
                .text_input_snapshot(presenter.focused_element()?)
        });
    }
    let (handled, mut redraw_requested, discard_marked_text) =
        dispatch_native_text_for_owner(presenter, ime_state, packet);
    if should_discard_marked_text(discard_marked_text, pending) {
        window.discard_marked_text();
    }
    if projected && !handled && should_restore_marked_text(packet, pending) {
        // AppKit callbacks optimistically end marked text. Restore the accepted editor
        // state before another callback, even when the rejected event requested no frame.
        let (sync_result, sync_redraw) = sync_text_input_snapshot(presenter, window, ime_state);
        redraw_requested |= sync_redraw;
        if let Err(err) = sync_result {
            log::error!("failed to restore macOS composition after a rejected command: {err}");
        } else if ime_state.composition_owner.is_some() {
            window.content_view.restore_marked_text_from_snapshot();
        }
    }
    (handled, redraw_requested)
}

#[cfg(test)]
pub(crate) fn dispatch_text_input_event_for_owner<E: Element>(
    presenter: &mut Presenter<E>,
    ime_state: &mut NativeImeState,
    event: &TextInputCommand,
) -> (bool, bool, bool) {
    dispatch_native_text_for_owner(presenter, ime_state, &(event.clone(), None))
}

// After a lock the old mark can still have queued updates. Drop through
// its terminal callback, then use the restored spans for the next keystroke.
fn discard_cancelled_callback(
    batch: &mut crate::elements::element::NativeTextRanges,
    packet: &NativeTextEvent,
) {
    use TextInputCommand::*;
    batch.discarding_mark = matches!(packet.1, Some(NativeTextCoordinates::Unprojected(_)))
        || !matches!(
            packet.0,
            InsertText(_)
                | InsertTextReplacing { .. }
                | CommitComposition(_)
                | CommitCompositionReplacing { .. }
                | CommitCurrentComposition { .. }
                | CancelComposition
        );
    if !batch.discarding_mark {
        batch.spans = batch.before_mark.take().unwrap_or_default();
    }
}

/// Dispatches to the logical owner, returning `(handled, redraw_requested, discard_marked_text)`.
/// Native session synchronization stays in the window wrapper.
pub(crate) fn dispatch_native_text_for_owner<E>(
    presenter: &mut Presenter<E>,
    ime_state: &mut NativeImeState,
    packet: &NativeTextEvent,
) -> (bool, bool, bool)
where
    E: Element,
{
    // A mark can span snapshots. Bind its new batch before the first edit
    // can be rejected, even if no range in this batch has been accepted yet.
    let receipt = match &packet.1 {
        Some(
            NativeTextCoordinates::Masked { accepted, .. }
            | NativeTextCoordinates::Unprojected(accepted),
        ) => Some(accepted),
        _ => None,
    };
    if let Some(accepted) = receipt {
        let mut batch = accepted.borrow_mut();
        if batch.before_mark.is_some() && batch.owner.is_none() {
            let Some(owner) = ime_state.composition_owner else {
                return (false, false, false);
            };
            batch.owner = Some(owner);
        }
        if batch.owner.is_some() && batch.owner != presenter.focused_element() {
            return (false, false, false);
        }
        if batch.discarding_mark {
            discard_cancelled_callback(&mut batch, packet);
            return (true, false, true);
        }
        if batch.before_mark.is_some() && ime_state.composition_owner.is_none() {
            // Even a provisional Begin can be an update to a lost owner.
            return (false, false, false);
        }
    }
    let resumed;
    // An unprojected update can follow a tentative commit before sync.
    // If the accepted mark survived, keep routing updates to its owner.
    let packet = if masked_mark_in_doubt(packet)
        || matches!(packet.1, Some(NativeTextCoordinates::Unprojected(_)))
    {
        if ime_state.composition_owner.is_some()
            && ime_state.composition_owner == presenter.focused_element()
        {
            resumed = resume_mark(packet);
            resumed.as_ref().unwrap_or(packet)
        } else if matches!(
            packet.0,
            TextInputCommand::CommitCurrentComposition { .. } | TextInputCommand::CancelComposition
        ) {
            return (true, false, false);
        } else {
            packet
        }
    } else {
        packet
    };
    let event = &packet.0;
    let Some(target) = ime_state.target_for_event(event, presenter.focused_element()) else {
        log::error!("discarded macOS text input event without a focused composition owner");
        return (false, false, false);
    };
    let root = presenter.root();
    let check_mark = matches!(
        event,
        TextInputCommand::UpdateComposition(_)
            | TextInputCommand::UpdateCompositionReplacing { .. }
            | TextInputCommand::SetCompositionSelection(_)
            | TextInputCommand::CommitComposition(_)
            | TextInputCommand::CommitCurrentComposition { .. }
            | TextInputCommand::CommitCompositionReplacing { .. }
            | TextInputCommand::CancelComposition
    );
    let editor = check_mark.then(|| element_by_id(root, target)).flatten();
    if editor.is_none() && !root.contains_id(target) {
        ime_state.discard_owner();
        log::error!("discarded macOS text input event for a removed element");
        return (false, false, false);
    }
    // Virtual owners can forward the editor's snapshot through the root.
    if check_mark && mark_ended_in_editor(editor.unwrap_or(root), target) {
        // A lock and unlock can both precede the next native sync.
        if let Some(accepted) = receipt {
            discard_cancelled_callback(&mut accepted.borrow_mut(), packet);
        }
        ime_state.discard_owner();
        return (true, false, true);
    }
    let commit;
    let event = if let TextInputCommand::CommitCurrentComposition { legacy_text } = event
        && let Some(accepted) = &ime_state.accepted_mark
        && accepted != legacy_text
    {
        commit = TextInputCommand::CommitCurrentComposition {
            legacy_text: accepted.clone(),
        };
        &commit
    } else {
        event
    };
    let (handled, mut redraw_requested) =
        dispatch_text_input_batch(presenter, target, event, None, Some(packet));
    if handled {
        match event {
            TextInputCommand::BeginComposition(text)
            | TextInputCommand::BeginCompositionReplacing { text, .. }
            | TextInputCommand::UpdateComposition(text)
            | TextInputCommand::UpdateCompositionReplacing { text, .. } => {
                ime_state.accepted_mark = Some(text.clone());
            }
            _ if ime_state.composition_owner.is_none() => ime_state.accepted_mark = None,
            _ => {}
        }
    } else if matches!(
        event,
        TextInputCommand::CommitComposition(_)
            | TextInputCommand::CommitCurrentComposition { .. }
            | TextInputCommand::CommitCompositionReplacing { .. }
            | TextInputCommand::CancelComposition
    ) {
        // target_for_event took the owner for this terminal command. Rejection must
        // leave later updates and focus-loss cancellation routed to the same editor.
        ime_state.composition_owner = Some(target);
    }
    // AppKit has already marked the text. On rejection, drop both the mark
    // and the owner so the next callback can begin a new composition.
    let discard_marked_text = clear_owner_after_rejected_begin(ime_state, handled, event, target);
    if discard_marked_text
        && presenter
            .root()
            .text_input_snapshot(target)
            .is_some_and(|snapshot| snapshot.composition().is_some())
    {
        // A begin queued after a rejected commit can encounter the old composition.
        // Cancel that editor state as well as discarding the native marked text.
        let (cancelled, cancel_redraw) =
            dispatch_text_input_event_to(presenter, target, &TextInputCommand::CancelComposition);
        redraw_requested |= cancelled || cancel_redraw;
        if !cancelled {
            log::error!("failed to cancel macOS composition after a rejected begin");
        }
    }
    (handled, redraw_requested, discard_marked_text)
}

// Built-ins expose the mark without copying their buffer. A forwarding
// client can also report it by relaying the built-in editor's snapshot.
fn mark_ended_in_editor(editor: &dyn Element, target: ElementId) -> bool {
    let any: &dyn std::any::Any = editor;
    if let Some(input) = any.downcast_ref::<Input>() {
        return !input.has_composition();
    }
    if let Some(area) = any.downcast_ref::<TextArea>() {
        return area.composition_range().is_none();
    }
    editor
        .text_input_snapshot(target)
        .is_some_and(|s| s.editable.is_some() && s.composition().is_none())
}

/// Clears `composition_owner` after a rejected begin. Returns true when the caller must also
/// discard native marked text so AppKit leaves update-composition mode.
pub(crate) fn clear_owner_after_rejected_begin(
    ime_state: &mut NativeImeState,
    handled: bool,
    event: &TextInputCommand,
    target: ElementId,
) -> bool {
    if handled
        || !matches!(
            event,
            TextInputCommand::BeginComposition(_)
                | TextInputCommand::BeginCompositionReplacing { .. }
        )
        || ime_state.composition_owner != Some(target)
    {
        return false;
    }
    ime_state.discard_owner();
    true
}

pub(crate) fn cancel_composition_if_owner_lost<E>(
    presenter: &mut Presenter<E>,
    window: &MacWindow,
    ime_state: &mut NativeImeState,
) -> bool
where
    E: Element,
{
    let Some(owner) = take_lost_composition_owner(presenter, ime_state) else {
        return false;
    };
    let redraw = cancel_previous_owner(presenter, owner);
    window.discard_text_input_state();
    redraw
}

fn cancel_previous_owner<E: Element>(presenter: &mut Presenter<E>, owner: ElementId) -> bool {
    let (handled, redraw_requested) =
        dispatch_text_input_event_to(presenter, owner, &TextInputCommand::CancelComposition);
    if !handled {
        log::error!("failed to cancel macOS composition for its previous focused owner");
    }
    handled || redraw_requested
}

fn take_lost_composition_owner<E>(
    presenter: &mut Presenter<E>,
    ime_state: &mut NativeImeState,
) -> Option<ElementId>
where
    E: Element,
{
    if presenter
        .focused_element()
        .is_some_and(|focused| !presenter.root().contains_id(focused))
    {
        presenter.set_focused_element(None);
    }
    let owner_exists = ime_state
        .composition_owner
        .is_none_or(|owner| presenter.root().contains_id(owner));
    ime_state.cancel_owner_after_focus_change(presenter.focused_element(), owner_exists)
}

// Paint can move focus into a modal after the last input event. An editor
// can also stop accepting input without losing its place in the tree.
fn snapshot_for_sync<E: Element>(
    presenter: &mut Presenter<E>,
    ime_state: &mut NativeImeState,
    discard: impl FnOnce(),
) -> (Option<TextInputSnapshot>, bool) {
    let focused = presenter.focused_element();
    let snapshot = focused.and_then(|id| presenter.root().text_input_snapshot(id));
    let visible = snapshot.is_some();
    let snapshot = snapshot.filter(|s| s.editable != Some(false));
    let Some(owner) = ime_state.cancel_owner_after_focus_change(focused, snapshot.is_some()) else {
        return (snapshot, false);
    };
    // A visible editor that kept focus already cancelled its mark on lock.
    let redraw = (Some(owner) != focused || !visible) && cancel_previous_owner(presenter, owner);
    discard();
    (snapshot, redraw)
}

/// Sync the current snapshot and return any redraw needed by a post-paint cancellation.
pub(crate) fn sync_text_input_snapshot<E>(
    presenter: &mut Presenter<E>,
    window: &MacWindow,
    ime_state: &mut NativeImeState,
) -> (Result<(), TextEditError>, bool)
where
    E: Element,
{
    let (snapshot, focus_redraw) =
        snapshot_for_sync(presenter, ime_state, || window.discard_text_input_state());
    let Some(snapshot) = snapshot else {
        window
            .content_view
            .update_text_input_state(None, None, None, None, None);
        return (Ok(()), focus_redraw);
    };
    let (selected_range, marked_range, caret_range) = match text_input_ranges(&snapshot) {
        Ok(ranges) => ranges,
        Err(err) => {
            // Invalid selection/composition ranges must not leave AppKit reporting a
            // previous snapshot (possibly from another input) for later IME callbacks.
            // Also cancel logical composition ownership so the next setMarkedText can
            // BeginComposition instead of failing with CompositionActive.
            window.discard_text_input_state();
            let redraw_requested =
                cancel_logical_composition_after_native_discard(presenter, ime_state);
            return (Err(err), focus_redraw || redraw_requested);
        }
    };
    if snapshot.composition().is_none() && ime_state.discard_owner().is_some() {
        window.discard_marked_text();
    }
    let caret_bounds = snapshot.caret_bounds();
    window.content_view.update_text_input_state(
        Some(snapshot),
        Some(selected_range),
        marked_range,
        Some(caret_range),
        caret_bounds,
    );
    (Ok(()), focus_redraw)
}

fn cancel_logical_composition_after_native_discard<E>(
    presenter: &mut Presenter<E>,
    ime_state: &mut NativeImeState,
) -> bool
where
    E: Element,
{
    let Some(owner) = ime_state.discard_owner() else {
        return false;
    };
    if !presenter.root().contains_id(owner) {
        return false;
    }
    cancel_previous_owner(presenter, owner)
}

pub(super) fn text_input_ranges(
    snapshot: &TextInputSnapshot,
) -> Result<(Utf16TextRange, Option<Utf16TextRange>, Utf16TextRange), TextEditError> {
    let selected_range =
        Utf16TextRange::from_text_range(snapshot.text(), snapshot.selection().normalized_range())?;
    let marked_range = snapshot
        .composition()
        .map(|range| Utf16TextRange::from_text_range(snapshot.text(), range))
        .transpose()?;
    let caret_range = Utf16TextRange::from_text_range(
        snapshot.text(),
        crate::core::text_editing::TextRange::collapsed(snapshot.selection().head()),
    )?;
    Ok((selected_range, marked_range, caret_range))
}

#[cfg(test)]
#[path = "ime_state_read_only_tests.rs"]
mod read_only_tests;

#[cfg(test)]
mod tests;
