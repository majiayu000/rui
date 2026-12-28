use crate::core::geometry::{Bounds, Point};
use crate::core::text_editing::{
    TextEditError, TextInputCommand, TextInputSnapshot, Utf16TextRange,
};
use crate::elements::element::{NativeTextCoordinates, NativeTextEvent};
use crate::platform::mac::events::{MAC_REDRAW_EVENT_DATA, MacWindowEvent, post_application_event};
use crate::platform::mac::file_drop::{self, FileDropTarget};
use crate::platform::window::{PlatformInputEvent, PlatformWindowEvent};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSTextInputClient, NSView};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSAttributedString, NSAttributedStringKey, NSNotFound,
    NSObjectProtocol, NSPoint, NSRange, NSRangePointer, NSRect, NSSize, NSString, NSUInteger,
};
use std::cell::RefCell;
use std::collections::VecDeque;
mod projection;
use projection::PendingMask;

/// Log target for the NSTextInputClient calls AppKit makes, at trace level.
const IME_LOG_TARGET: &str = "rui::ime";

fn drag_operation(accepted: bool) -> NSUInteger {
    if accepted {
        file_drop::DRAG_OPERATION_COPY
    } else {
        file_drop::DRAG_OPERATION_NONE
    }
}

fn not_found_range() -> NSRange {
    NSRange::new(NSNotFound as NSUInteger, 0)
}

fn appkit_replacement_range(range: NSRange) -> Result<Option<Utf16TextRange>, TextEditError> {
    if range.location == NSNotFound as NSUInteger {
        return Ok(None);
    }
    Utf16TextRange::new(range.location, range.length)
        .map(Some)
        .map_err(Into::into)
}

fn ns_range(range: Option<Utf16TextRange>) -> NSRange {
    range.map_or_else(not_found_range, |range| {
        NSRange::new(range.location(), range.length())
    })
}

fn collapsed_at_end(range: NSRange) -> NSRange {
    if range.location == NSNotFound as NSUInteger {
        not_found_range()
    } else {
        NSRange::new(range.location + range.length, 0)
    }
}

fn appkit_view_caret_rect(caret_bounds: Bounds, view_height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(
            caret_bounds.x() as f64,
            view_height - caret_bounds.max_y() as f64,
        ),
        NSSize::new(0.0, caret_bounds.height() as f64),
    )
}

fn appkit_view_rect(bounds: Bounds, view_height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(bounds.x() as f64, view_height - bounds.max_y() as f64),
        NSSize::new(bounds.width() as f64, bounds.height() as f64),
    )
}

#[derive(Debug)]
struct PreeditOrigin {
    selection: NSRange,
    caret: NSRange,
    // Move the last confirmed snapshot here on the first sync, without its layout.
    snapshot: Option<TextInputSnapshot>,
    pending_text: Option<String>,
    pending_prefix: Option<(usize, usize)>,
}

#[derive(Debug)]
struct MacImeSession {
    events: VecDeque<NativeTextEvent>,
    masked_batch: Option<projection::MaskedBatch>,
    pending_mask: Option<PendingMask>,
    marked_text: Option<String>,
    selected_range: NSRange,
    marked_range: NSRange,
    caret_range: NSRange,
    caret_bounds: Option<Bounds>,
    snapshot: Option<TextInputSnapshot>,
    // Text after callbacks still awaiting an editor snapshot. Geometry and
    // attributed substrings always come from the accepted snapshot.
    pending_text: Option<String>,
    // For edits at the end, leave the unchanged prefix in the snapshot.
    // Its lengths in bytes and UTF-16 units locate the pending suffix.
    pending_prefix: Option<(usize, usize)>,
    preedit_origin: Option<PreeditOrigin>,
    /// Set while the view hands a key event to the input context. The window
    /// drains the commands right after that event.
    in_key_event: bool,
    /// A wake is queued for commands that arrived outside a key event.
    wake_posted: bool,
}

impl Default for MacImeSession {
    fn default() -> Self {
        Self {
            events: VecDeque::new(),
            masked_batch: None,
            pending_mask: None,
            marked_text: None,
            selected_range: not_found_range(),
            marked_range: not_found_range(),
            caret_range: not_found_range(),
            caret_bounds: None,
            snapshot: None,
            pending_text: None,
            pending_prefix: None,
            preedit_origin: None,
            in_key_event: false,
            wake_posted: false,
        }
    }
}

impl MacImeSession {
    /// Whether the window must be woken to drain queued commands: an input
    /// method committed outside a key event, as when a candidate is clicked in
    /// its window. Nothing else would make the event loop look at them.
    fn wants_wake(&mut self) -> bool {
        let wants = !self.in_key_event && !self.wake_posted && !self.events.is_empty();
        self.wake_posted |= wants;
        wants
    }

    fn insert_text(&mut self, text: &str, native_range: NSRange) -> Result<(), TextEditError> {
        let had_marked_text = self.continuing_mark();
        let (replacement_range, target, uncertain) =
            self.callback_replacement(native_range, self.marked_text.is_some())?;
        let coordinates =
            self.callback_coordinates(replacement_range, native_range, text, uncertain, false)?;
        let event = if had_marked_text {
            replacement_range.map_or_else(
                || TextInputCommand::CommitComposition(text.to_string()),
                |replacement_range| TextInputCommand::CommitCompositionReplacing {
                    text: text.to_string(),
                    replacement_range,
                },
            )
        } else {
            replacement_range.map_or_else(
                || TextInputCommand::InsertText(text.to_string()),
                |replacement_range| TextInputCommand::InsertTextReplacing {
                    text: text.to_string(),
                    replacement_range,
                },
            )
        };
        if matches!(coordinates, Some(NativeTextCoordinates::Unprojected(_))) {
            self.events.push_back((event, coordinates));
            return Ok(());
        }
        let selected_range = if target == not_found_range() {
            Some(not_found_range())
        } else {
            let end = Utf16TextRange::new(target.location, text.encode_utf16().count())?.end();
            self.committed_caret(target, text, NSRange::new(end, 0))
        };
        self.events.push_back((event, coordinates));
        let Some(selected_range) = selected_range else {
            return Ok(());
        };
        self.marked_text = None;
        self.marked_range = not_found_range();
        self.selected_range = selected_range;
        self.caret_range = selected_range;
        Ok(())
    }

    fn set_marked_text(
        &mut self,
        text: &str,
        selected_range: NSRange,
        native_range: NSRange,
    ) -> Result<(), TextEditError> {
        let update = self.continuing_mark();
        let (replacement_range, target, uncertain) =
            self.callback_replacement(native_range, true)?;
        let marked_selection = Utf16TextRange::new(selected_range.location, selected_range.length)?;
        marked_selection.to_text_range(text)?;
        let document_ranges = if target == not_found_range() {
            (not_found_range(), not_found_range())
        } else {
            let marked_start = target.location;
            let marked_range = Utf16TextRange::new(marked_start, text.encode_utf16().count())?;
            let selected_location =
                Utf16TextRange::new(marked_start, marked_selection.location())?.end();
            let selected_range = Utf16TextRange::new(selected_location, marked_selection.length())?;
            (ns_range(Some(selected_range)), ns_range(Some(marked_range)))
        };
        let coordinates =
            self.callback_coordinates(replacement_range, native_range, text, uncertain, !update)?;
        let allowed = !matches!(coordinates, Some(NativeTextCoordinates::Unprojected(_)));
        if allowed && self.marked_text.is_none() {
            self.preedit_origin = Some(PreeditOrigin {
                selection: self.selected_range,
                caret: self.caret_range,
                snapshot: None,
                pending_text: self.pending_text.clone(),
                pending_prefix: self.pending_prefix,
            });
        }
        let projected = allowed && self.project_edit(target, text).is_some();
        let event = if update {
            replacement_range.map_or_else(
                || TextInputCommand::UpdateComposition(text.to_string()),
                |replacement_range| TextInputCommand::UpdateCompositionReplacing {
                    text: text.to_string(),
                    replacement_range,
                },
            )
        } else {
            replacement_range.map_or_else(
                || TextInputCommand::BeginComposition(text.to_string()),
                |replacement_range| TextInputCommand::BeginCompositionReplacing {
                    text: text.to_string(),
                    replacement_range,
                },
            )
        };
        self.events.push_back((event, coordinates));
        self.events.push_back((
            TextInputCommand::SetCompositionSelection(marked_selection),
            None,
        ));
        // Forward even an invalid replacement to the editor, but keep the
        // previous mark for callbacks that arrive before dispatch.
        if !allowed || (!projected && self.snapshot.is_some() && self.marked_text.is_some()) {
            return Ok(());
        }
        self.marked_text = Some(text.to_string());
        self.selected_range = document_ranges.0;
        self.marked_range = document_ranges.1;
        self.caret_range = collapsed_at_end(self.selected_range);
        Ok(())
    }

    fn needs_preedit_snapshot(&self, event: &TextInputCommand) -> bool {
        matches!(
            event,
            TextInputCommand::BeginComposition(_)
                | TextInputCommand::BeginCompositionReplacing { .. }
        ) && self.marked_text.is_some()
    }

    fn save_preedit_snapshot(&mut self, snapshot: Option<TextInputSnapshot>) {
        // The focused field and its contents may have changed since the callback.
        // Replace the old public snapshot; the first sync moves it to the origin.
        let Some(origin) = &mut self.preedit_origin else {
            return;
        };
        if origin.pending_text.is_none() && self.snapshot == snapshot {
            return;
        }
        self.snapshot = snapshot.and_then(|snapshot| {
            let (selection, None, caret) = super::ime_state::text_input_ranges(&snapshot).ok()?
            else {
                return None;
            };
            origin.selection = ns_range(Some(selection));
            origin.caret = ns_range(Some(caret));
            Some(snapshot.with_geometry(None))
        });
        self.pending_text = None;
        self.pending_prefix = None;
        origin.pending_text = None;
        origin.pending_prefix = None;
        if self.snapshot.is_none() {
            self.preedit_origin = None;
        }
    }

    fn discard_marked_text(&mut self) -> bool {
        let had_marked_text = self.marked_text.take().is_some();
        self.pending_text = None;
        self.masked_batch = None;
        self.pending_mask = None;
        self.preedit_origin = None;
        self.marked_range = not_found_range();
        had_marked_text
    }

    fn has_marked_text(&self) -> bool {
        self.marked_text.is_some()
    }

    fn marked_range(&self) -> NSRange {
        self.marked_range
    }

    fn selected_range(&self) -> NSRange {
        self.selected_range
    }

    fn update_text_input_state(
        &mut self,
        snapshot: Option<TextInputSnapshot>,
        selected_range: Option<Utf16TextRange>,
        marked_range: Option<Utf16TextRange>,
        caret_range: Option<Utf16TextRange>,
        caret_bounds: Option<Bounds>,
    ) -> bool {
        let selected_range = ns_range(selected_range);
        let marked_range = ns_range(marked_range);
        let caret_range = ns_range(caret_range);
        let changed = self.selected_range != selected_range
            || self.marked_range != marked_range
            || self.caret_range != caret_range
            || self.caret_bounds != caret_bounds
            || self.snapshot != snapshot;
        self.selected_range = selected_range;
        self.marked_range = marked_range;
        self.caret_range = caret_range;
        self.caret_bounds = caret_bounds;
        if marked_range == not_found_range() {
            self.preedit_origin = None;
        } else if let Some(origin) = &mut self.preedit_origin
            && origin.snapshot.is_none()
        {
            origin.snapshot = self.snapshot.take().map(|old| old.with_geometry(None));
        }
        self.snapshot = snapshot;
        // Refresh only an active native mark. A rejected update can leave the
        // last callback text different from the accepted (possibly masked) text.
        if (self.marked_text.is_some() || self.pending_mask.is_some())
            && marked_range != not_found_range()
        {
            self.restore_marked_text_from_snapshot();
        }
        self.pending_text = None;
        self.pending_prefix = None;
        self.masked_batch = None;
        self.pending_mask = None;
        changed
    }

    fn restore_marked_text_from_snapshot(&mut self) {
        // Only the rejected-terminal path may re-arm a cleared native mark.
        let accepted = self.snapshot.as_ref().and_then(|snapshot| {
            snapshot
                .composition()
                .map(|range| &snapshot.text()[range.start()..range.end()])
        });
        if self.marked_text.as_deref() != accepted {
            self.marked_text = accepted.map(str::to_owned);
        }
    }

    fn attributed_substring(&self, range: NSRange) -> Option<(NSRange, String)> {
        let snapshot = self.snapshot.as_ref()?;
        let utf16 = appkit_replacement_range(range).ok()??;
        let range = utf16.to_text_range(snapshot.text()).ok()?;
        Some((
            ns_range(Some(utf16)),
            snapshot.text()[range.start()..range.end()].to_string(),
        ))
    }

    fn range_geometry(&self, range: NSRange) -> Option<(NSRange, Bounds)> {
        let snapshot = self.snapshot.as_ref()?;
        let geometry = snapshot.geometry()?;
        let requested = appkit_replacement_range(range).ok()??;
        let requested = requested.to_text_range(snapshot.text()).ok()?;
        let (actual, bounds) = geometry.first_bounds_for_range(requested).ok()??;
        let actual = Utf16TextRange::from_text_range(snapshot.text(), actual).ok()?;
        Some((ns_range(Some(actual)), bounds))
    }

    fn character_index_for_point(&self, point: Point) -> Option<NSUInteger> {
        let snapshot = self.snapshot.as_ref()?;
        let offset = snapshot.geometry()?.text_offset_for_point(point)?;
        Utf16TextRange::from_text_range(
            snapshot.text(),
            crate::core::text_editing::TextRange::collapsed(offset),
        )
        .ok()
        .map(Utf16TextRange::location)
    }

    fn caret_geometry(&self) -> (NSRange, Option<Bounds>) {
        (self.caret_range, self.caret_bounds)
    }

    fn drain_native_events(&mut self) -> Vec<NativeTextEvent> {
        self.wake_posted = false;
        self.events.drain(..).collect()
    }
}

pub(crate) struct RuiContentViewIvars {
    ime: RefCell<MacImeSession>,
    file_drop: RefCell<FileDropTarget>,
}

define_class!(
    // SAFETY: NSView supports subclassing, the ivars are main-thread-only,
    // and this class does not implement Drop.
    #[unsafe(super = NSView)]
    #[thread_kind = MainThreadOnly]
    #[name = "RuiContentView"]
    #[ivars = RuiContentViewIvars]
    pub(crate) struct RuiContentView;

    impl RuiContentView {
        #[unsafe(method_id(accessibilityFocusedUIElement))]
        fn accessibility_focused_ui_element(&self) -> Option<Retained<AnyObject>> {
            super::accessibility::focused_native_descendant(self)
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        #[unsafe(method(keyDown:))]
        fn key_down(&self, event: &NSEvent) {
            // Non-text controls need the raw key-down (for example Space on a
            // button), not an InsertText command that suppresses that event.
            if self.ivars().ime.borrow().snapshot.is_none() {
                return;
            }
            // The raw event reaches the application keymap. Do not let the IME
            // commit marked text first or suppress an explicit app Cmd-Z binding.
            if event.modifierFlags().contains(NSEventModifierFlags::Command)
                && event.charactersIgnoringModifiers().is_some_and(|s| s.to_string().eq_ignore_ascii_case("z"))
            {
                return;
            }
            let events = NSArray::from_slice(&[event]);
            self.ivars().ime.borrow_mut().in_key_event = true;
            self.interpretKeyEvents(&events);
            self.ivars().ime.borrow_mut().in_key_event = false;
        }

        // Modifier-only keys reach the input method only through its context:
        // Pinyin and other input methods switch modes on Shift alone.
        #[unsafe(method(flagsChanged:))]
        fn flags_changed(&self, event: &NSEvent) {
            if self.ivars().ime.borrow().snapshot.is_some()
                && let Some(context) = self.inputContext()
            {
                self.ivars().ime.borrow_mut().in_key_event = true;
                let handled = context.handleEvent(event);
                self.ivars().ime.borrow_mut().in_key_event = false;
                if handled {
                    return;
                }
            }
            unsafe { msg_send![super(self), flagsChanged: event] }
        }

        // NSDraggingDestination, for files dragged in from other apps.
        #[unsafe(method(draggingEntered:))]
        fn dragging_entered(&self, info: &AnyObject) -> NSUInteger {
            let position = file_drop::drag_position(self, info);
            let paths = file_drop::dragged_paths(info);
            let accepted = self.ivars().file_drop.borrow_mut().enter(position, paths);
            file_drop::wake_window_of(self);
            drag_operation(accepted)
        }

        #[unsafe(method(draggingUpdated:))]
        fn dragging_updated(&self, info: &AnyObject) -> NSUInteger {
            let position = file_drop::drag_position(self, info);
            let accepted = self.ivars().file_drop.borrow_mut().update(position);
            file_drop::wake_window_of(self);
            drag_operation(accepted)
        }

        #[unsafe(method(draggingExited:))]
        fn dragging_exited(&self, _info: Option<&AnyObject>) {
            self.ivars().file_drop.borrow_mut().exit();
            file_drop::wake_window_of(self);
        }

        #[unsafe(method(performDragOperation:))]
        fn perform_drag_operation(&self, info: &AnyObject) -> bool {
            let position = file_drop::drag_position(self, info);
            let accepted = self.ivars().file_drop.borrow_mut().drop_at(position);
            file_drop::wake_window_of(self);
            accepted
        }
    }

    unsafe impl NSObjectProtocol for RuiContentView {}

    #[allow(non_snake_case)]
    unsafe impl NSTextInputClient for RuiContentView {
        #[unsafe(method(insertText:replacementRange:))]
        unsafe fn insertText_replacementRange(
            &self,
            string: &AnyObject,
            replacement_range: NSRange,
        ) {
            match text_from_native_object(string) {
                Some(text) => {
                    log::trace!(target: IME_LOG_TARGET, "insertText {text:?} replacement={replacement_range:?}");
                    if let Err(err) = self
                        .ivars()
                        .ime
                        .borrow_mut()
                        .insert_text(&text, replacement_range)
                    {
                        log::error!("macOS insertText supplied an invalid replacement range: {err}");
                    }
                }
                None => log::error!("macOS text input supplied unsupported insertText payload"),
            }
            self.wake_for_input_method();
        }

        #[unsafe(method(doCommandBySelector:))]
        unsafe fn doCommandBySelector(&self, selector: Sel) {
            log::trace!(target: IME_LOG_TARGET, "doCommandBySelector {}", selector.name().to_string_lossy());
            if selector == sel!(cancelOperation:) {
                self.ivars().ime.borrow_mut().cancel_composition();
                self.wake_for_input_method();
            }
            // Non-text commands are already represented by the raw KeyDown
            // event collected before AppKit dispatches this callback.
        }

        #[unsafe(method(setMarkedText:selectedRange:replacementRange:))]
        unsafe fn setMarkedText_selectedRange_replacementRange(
            &self,
            string: &AnyObject,
            selected_range: NSRange,
            replacement_range: NSRange,
        ) {
            match text_from_native_object(string) {
                Some(text) => {
                    log::trace!(
                        target: IME_LOG_TARGET,
                        "setMarkedText {text:?} selected={selected_range:?} replacement={replacement_range:?}"
                    );
                    if let Err(err) = self.ivars().ime.borrow_mut().set_marked_text(
                        &text,
                        selected_range,
                        replacement_range,
                    ) {
                        log::error!(
                            "macOS setMarkedText supplied an invalid replacement range: {err}"
                        );
                    }
                }
                None => {
                    log::error!("macOS text input supplied unsupported setMarkedText payload")
                }
            }
            self.wake_for_input_method();
        }

        #[unsafe(method(unmarkText))]
        fn unmarkText(&self) {
            log::trace!(target: IME_LOG_TARGET, "unmarkText");
            self.ivars().ime.borrow_mut().commit_marked_text();
            self.wake_for_input_method();
        }

        #[unsafe(method(selectedRange))]
        fn selectedRange(&self) -> NSRange {
            self.ivars().ime.borrow().selected_range()
        }

        #[unsafe(method(markedRange))]
        fn markedRange(&self) -> NSRange {
            self.ivars().ime.borrow().marked_range()
        }

        #[unsafe(method(hasMarkedText))]
        fn hasMarkedText(&self) -> bool {
            self.ivars().ime.borrow().has_marked_text()
        }

        #[unsafe(method_id(attributedSubstringForProposedRange:actualRange:))]
        unsafe fn attributedSubstringForProposedRange_actualRange(
            &self,
            range: NSRange,
            actual_range: NSRangePointer,
        ) -> Option<Retained<NSAttributedString>> {
            match self.ivars().ime.borrow().attributed_substring(range) {
                Some((range, text)) => {
                    if let Some(actual_range) = unsafe { actual_range.as_mut() } {
                        *actual_range = range;
                    }
                    Some(NSAttributedString::from_nsstring(&NSString::from_str(
                        &text,
                    )))
                }
                None => {
                    if let Some(actual_range) = unsafe { actual_range.as_mut() } {
                        *actual_range = not_found_range();
                    }
                    None
                }
            }
        }

        #[unsafe(method_id(validAttributesForMarkedText))]
        fn validAttributesForMarkedText(&self) -> Retained<NSArray<NSAttributedStringKey>> {
            NSArray::new()
        }

        #[unsafe(method(firstRectForCharacterRange:actualRange:))]
        unsafe fn firstRectForCharacterRange_actualRange(
            &self,
            range: NSRange,
            actual_range: NSRangePointer,
        ) -> NSRect {
            let geometry = self.ivars().ime.borrow().range_geometry(range);
            let fallback = || {
                let (caret_range, bounds) = self.ivars().ime.borrow().caret_geometry();
                bounds.map(|bounds| (caret_range, bounds))
            };
            let Some((actual, bounds)) = geometry.or_else(fallback) else {
                if let Some(actual_range) = unsafe { actual_range.as_mut() } {
                    *actual_range = not_found_range();
                }
                return NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
            };
            let Some(window) = self.window() else {
                if let Some(actual_range) = unsafe { actual_range.as_mut() } {
                    *actual_range = not_found_range();
                }
                return NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0));
            };
            if let Some(actual_range) = unsafe { actual_range.as_mut() } {
                *actual_range = actual;
            }
            let bounds = if actual.length == 0 {
                appkit_view_caret_rect(bounds, self.bounds().size.height)
            } else {
                appkit_view_rect(bounds, self.bounds().size.height)
            };
            let window_bounds = self.convertRect_toView(bounds, None);
            let screen = window.convertRectToScreen(window_bounds);
            log::trace!(target: IME_LOG_TARGET, "firstRectForCharacterRange {range:?} -> {screen:?}");
            screen
        }

        #[unsafe(method(characterIndexForPoint:))]
        fn characterIndexForPoint(&self, point: NSPoint) -> NSUInteger {
            let Some(window) = self.window() else {
                return NSNotFound as NSUInteger;
            };
            let window_point = window.convertPointFromScreen(point);
            let view_point = self.convertPoint_fromView(window_point, None);
            let framework_point = Point::new(
                view_point.x as f32,
                (self.bounds().size.height - view_point.y) as f32,
            );
            self.ivars()
                .ime
                .borrow()
                .character_index_for_point(framework_point)
                .unwrap_or(NSNotFound as NSUInteger)
        }
    }
);

impl RuiContentView {
    pub(crate) fn new(frame: NSRect, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(RuiContentViewIvars {
            ime: RefCell::new(MacImeSession::default()),
            file_drop: RefCell::new(FileDropTarget::default()),
        });
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        file_drop::register_for_file_drags(&this);
        this
    }

    /// File drags and input method text that arrived while AppKit ran the
    /// poll rather than during a key event.
    pub(crate) fn drain_pending_events(&self) -> Vec<MacWindowEvent> {
        let drags = self.ivars().file_drop.borrow_mut().drain();
        let text = self.drain_ime_events();
        drags
            .into_iter()
            .map(MacWindowEvent::FileDrag)
            .chain(text.into_iter().map(MacWindowEvent::Text))
            .collect()
    }

    pub(crate) fn drain_ime_events(&self) -> Vec<NativeTextEvent> {
        self.ivars().ime.borrow_mut().drain_native_events()
    }

    /// Wake the window for commands an input method sent outside a key event;
    /// the window drains them with the wake.
    fn wake_for_input_method(&self) {
        if !self.ivars().ime.borrow_mut().wants_wake() {
            return;
        }
        let Some(window) = self.window() else {
            return;
        };
        if let Err(err) = post_application_event(window.windowNumber(), MAC_REDRAW_EVENT_DATA) {
            log::error!("failed to wake the window for input method text: {err}");
        }
    }

    pub(crate) fn capture_preedit_snapshot(
        &self,
        event: &TextInputCommand,
        snapshot: impl FnOnce() -> Option<TextInputSnapshot>,
    ) {
        let ime = &self.ivars().ime;
        let needed = ime.borrow().needs_preedit_snapshot(event);
        if needed {
            let snapshot = snapshot();
            ime.borrow_mut().save_preedit_snapshot(snapshot);
        }
    }

    pub(crate) fn restore_marked_text_from_snapshot(&self) {
        self.ivars()
            .ime
            .borrow_mut()
            .restore_marked_text_from_snapshot();
    }

    pub(crate) fn discard_marked_text(&self) {
        let had_marked_text = self.ivars().ime.borrow_mut().discard_marked_text();
        if had_marked_text && let Some(input_context) = self.inputContext() {
            input_context.discardMarkedText();
        }
    }

    pub(crate) fn update_text_input_state(
        &self,
        snapshot: Option<TextInputSnapshot>,
        selected_range: Option<Utf16TextRange>,
        marked_range: Option<Utf16TextRange>,
        caret_range: Option<Utf16TextRange>,
        caret_bounds: Option<Bounds>,
    ) {
        let changed = self.ivars().ime.borrow_mut().update_text_input_state(
            snapshot,
            selected_range,
            marked_range,
            caret_range,
            caret_bounds,
        );
        if changed && let Some(input_context) = self.inputContext() {
            input_context.invalidateCharacterCoordinates();
        }
    }
}

pub(crate) fn suppress_key_down_for_ime<T>(
    events: &mut Vec<PlatformWindowEvent>,
    ime_events: &[T],
) -> bool {
    if ime_events.is_empty() {
        return false;
    }

    if let Some(index) = events.iter().rposition(|event| {
        matches!(
            event,
            PlatformWindowEvent::Input(PlatformInputEvent::KeyDown(_))
        )
    }) {
        events.remove(index);
        true
    } else {
        false
    }
}

fn text_from_native_object(object: &AnyObject) -> Option<String> {
    if let Some(text) = object.downcast_ref::<NSString>() {
        return Some(text.to_string());
    }
    object
        .downcast_ref::<NSAttributedString>()
        .map(|text| text.string().to_string())
}

#[cfg(test)]
#[path = "text_input_tests.rs"]
mod tests;
