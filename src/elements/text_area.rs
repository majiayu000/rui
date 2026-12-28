//! Multiline text area element.

mod presentation;

mod element;
use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityError, AccessibilityNode,
    AccessibilityRole, AccessibilityTextRange,
};
use crate::core::action::{ActionId, ActionOutcome, StandardAction};
use crate::core::color::Color;
use crate::core::event::{Cursor, KeyCode, KeyEvent, Modifiers};
use crate::core::geometry::{Bounds, Edges, Point};
use crate::core::style::{Corners, Style};
use crate::core::text_editing::{
    Clipboard, PointerSelectionState, TextEditBuffer, TextEditError, TextEditOutcome,
    TextInputCommand, TextInputEvent, TextInputSnapshot, TextRange, TextSelection, VisualCaret,
};
use crate::elements::element::{
    Element, EventContext, LayoutContext, PaintContext, PointerEvent, PointerEventKind, StableId,
    style_to_taffy,
};
use crate::renderer::Primitive;
use crate::renderer::text::BaseDirection;
use crate::renderer::text::TextMeasureCache;
use taffy::prelude::*;

type TextCallback = Box<dyn Fn(&str)>;

const TEXT_AREA_HORIZONTAL_PADDING: f32 = 12.0;
const TEXT_AREA_VERTICAL_PADDING: f32 = 10.0;
const TEXT_AREA_LINE_HEIGHT: f32 = 20.0;
const TEXT_AREA_CARET_WIDTH: f32 = 1.5;
const TEXT_AREA_MARKED_UNDERLINE_HEIGHT: f32 = 2.0;

#[derive(Debug, Clone, Default)]
pub struct TextAreaState {
    pub value: String,
    pub cursor_position: usize,
    pub selection_start: Option<usize>,
    pub selection_end: Option<usize>,
    pub composition_range: Option<TextRange>,
    pub marked_text: Option<String>,
    pub focused: bool,
    pub hovered: bool,
    pub disabled: bool,
    pub read_only: bool,
    pub invalid: bool,
}

pub struct TextArea {
    id: StableId,
    placeholder: String,
    accessibility_label: Option<String>,
    style: Style,
    state: TextAreaState,
    editor: TextEditBuffer,
    pub(super) value_supplied: bool,
    width: Option<f32>,
    height: f32,
    on_change: Option<TextCallback>,
    on_focus: Option<Box<dyn Fn()>>,
    on_blur: Option<Box<dyn Fn()>>,
    // Clamped IME anchor and actual text origin, which can diverge after scrolling.
    painted_caret: Option<(Bounds, Point)>,
    text_layout: Option<crate::core::text_editing::TextEditLayout>,
    visual_caret: Option<VisualCaret>,
    scroll_x: f32,
    scroll_y: f32,
    wheel_scrolled: bool,
    pointer_selection: PointerSelectionState,
}

impl TextArea {
    pub fn new() -> Self {
        let mut style = Style::new();
        style.border.radius = Corners::all(6.0);
        style.border.color = Color::hex(0xd1d5db);
        style.border.width = Edges::all(1.0);

        Self {
            id: StableId::new(),
            placeholder: String::new(),
            accessibility_label: None,
            style,
            state: TextAreaState::default(),
            value_supplied: false,
            editor: TextEditBuffer::multiline(),
            width: None,
            height: 96.0,
            on_change: None,
            on_focus: None,
            on_blur: None,
            painted_caret: None,
            text_layout: None,
            visual_caret: None,
            scroll_x: 0.0,
            scroll_y: 0.0,
            wheel_scrolled: false,
            pointer_selection: PointerSelectionState::default(),
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<String>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value_supplied = true;
        self.editor = TextEditBuffer::multiline_with_text(value.into());
        self.pointer_selection = PointerSelectionState::default();
        self.visual_caret = None;
        self.sync_state_from_editor();
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.height = height.max(40.0);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.state.disabled = disabled;
        self.cancel_composition_if_locked();
        if disabled {
            self.state.focused = false;
            self.state.hovered = false;
            self.pointer_selection.end_drag();
        }
        self
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.state.read_only = read_only;
        self.cancel_composition_if_locked();
        self
    }

    pub fn invalid(mut self, invalid: bool) -> Self {
        self.state.invalid = invalid;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&str) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }

    pub fn on_focus(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_focus = Some(Box::new(handler));
        self
    }

    pub fn on_blur(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_blur = Some(Box::new(handler));
        self
    }

    pub fn value_text(&self) -> &str {
        &self.state.value
    }

    pub fn cursor_position(&self) -> usize {
        self.state.cursor_position
    }

    pub fn selection_range(&self) -> Option<TextRange> {
        match (self.state.selection_start, self.state.selection_end) {
            (Some(start), Some(end)) => TextRange::new(start, end).ok(),
            _ => None,
        }
    }

    pub fn composition_range(&self) -> Option<TextRange> {
        self.state.composition_range
    }

    pub fn marked_text(&self) -> Option<&str> {
        self.state.marked_text.as_deref()
    }

    pub fn cursor(&self) -> Cursor {
        if self.state.disabled {
            Cursor::NotAllowed
        } else if self.state.read_only {
            Cursor::Default
        } else {
            Cursor::Text
        }
    }

    fn sync_focus_from_context(&mut self, cx: &mut EventContext<'_>) -> bool {
        let focused = !self.state.disabled && cx.is_focused(Some(self.id.get()));
        if self.state.focused == focused {
            return false;
        }
        self.state.focused = focused;
        if !focused {
            self.pointer_selection.end_drag();
        }
        if focused {
            self.wheel_scrolled = false;
            if let Some(handler) = &self.on_focus {
                handler();
            }
        } else if let Some(handler) = &self.on_blur {
            handler();
        }
        cx.request_redraw();
        true
    }

    pub fn apply_text_input_event(
        &mut self,
        event: TextInputEvent,
    ) -> Result<TextEditOutcome, TextEditError> {
        self.apply_text_input_command(event.into())
    }

    pub fn apply_key_event(&mut self, event: &KeyEvent) -> Result<TextEditOutcome, TextEditError> {
        if self.state.disabled || (self.state.read_only && Self::key_event_would_mutate(event)) {
            return Ok(TextEditOutcome::default());
        }
        self.sync_editor_from_public_state_if_needed()?;
        self.visual_caret = None;
        let outcome = self.editor.apply_key_event(event)?;
        self.sync_state_from_editor();
        self.emit_change_if_needed(outcome.changed);
        Ok(outcome)
    }

    pub fn copy_selection_to<C: Clipboard + ?Sized>(
        &mut self,
        clipboard: &mut C,
    ) -> Result<bool, TextEditError> {
        if self.state.disabled {
            return Ok(false);
        }
        self.sync_editor_from_public_state_if_needed()?;
        self.editor.copy_selection_to(clipboard)
    }

    pub fn cut_selection_to<C: Clipboard + ?Sized>(
        &mut self,
        clipboard: &mut C,
    ) -> Result<TextEditOutcome, TextEditError> {
        if !self.can_edit() {
            return Ok(TextEditOutcome::default());
        }
        self.sync_editor_from_public_state_if_needed()?;
        self.visual_caret = None;
        let outcome = self.editor.cut_selection_to(clipboard)?;
        self.sync_state_from_editor();
        self.emit_change_if_needed(outcome.changed);
        Ok(outcome)
    }

    pub fn paste_from<C: Clipboard + ?Sized>(
        &mut self,
        clipboard: &mut C,
    ) -> Result<TextEditOutcome, TextEditError> {
        if !self.can_edit() {
            return Ok(TextEditOutcome::default());
        }
        self.sync_editor_from_public_state_if_needed()?;
        self.visual_caret = None;
        let Some(raw) = clipboard.read_text()? else {
            return Ok(TextEditOutcome::default());
        };
        let normalized = normalize_multiline_line_endings(&raw);
        let outcome = self.editor.insert_text(&normalized)?;
        self.sync_state_from_editor();
        self.emit_change_if_needed(outcome.changed);
        Ok(outcome)
    }

    /// Copy, cut or paste through the clipboard that key dispatch attached to `cx`.
    fn run_clipboard_action(
        &mut self,
        cx: &mut EventContext,
        action: StandardAction,
    ) -> ActionOutcome {
        let Some(mut clipboard) = cx.clipboard() else {
            log::error!("text_area {action:?} ran without a clipboard in its event context");
            return ActionOutcome::Ignored;
        };
        let result = match action {
            StandardAction::Copy => self.copy_selection_to(&mut *clipboard),
            StandardAction::Cut => self
                .cut_selection_to(&mut *clipboard)
                .map(|outcome| outcome.changed),
            _ => self
                .paste_from(&mut *clipboard)
                .map(|outcome| outcome.changed),
        };
        drop(clipboard);
        match result {
            Ok(true) => {
                cx.request_redraw();
                ActionOutcome::handled("text_area")
            }
            Ok(false) => ActionOutcome::Ignored,
            Err(err) => {
                log::error!("text_area {action:?} failed: {err}");
                ActionOutcome::Ignored
            }
        }
    }

    // A selection action can commit the mark before the next IME sync.
    fn cancel_composition_if_locked(&mut self) {
        if !self.can_edit() && self.editor.composition().is_some() {
            self.apply_text_input_command(TextInputCommand::CancelComposition)
                .expect("editor has an active composition");
        }
    }

    fn can_edit(&self) -> bool {
        !self.state.disabled && !self.state.read_only
    }

    fn colors(&self) -> (Color, Color, Color) {
        let bg = if self.state.disabled {
            Color::hex(0xf3f4f6)
        } else {
            Color::WHITE
        };
        let text = if self.state.value.is_empty() {
            Color::hex(0x9ca3af)
        } else if self.state.disabled {
            Color::hex(0x6b7280)
        } else {
            Color::hex(0x111827)
        };
        let border = if self.state.invalid {
            Color::hex(0xdc2626)
        } else if self.state.focused {
            Color::hex(0x6366f1)
        } else if self.state.hovered {
            Color::hex(0x9ca3af)
        } else {
            Color::hex(0xd1d5db)
        };
        (bg, text, border)
    }

    fn normalize_cursor_position(&self) -> usize {
        let mut cursor = self.state.cursor_position.min(self.state.value.len());
        while cursor > 0 && !self.state.value.is_char_boundary(cursor) {
            cursor -= 1;
        }
        cursor
    }

    fn state_selection(&self) -> TextSelection {
        let cursor = self.normalize_cursor_position();
        match (self.state.selection_start, self.state.selection_end) {
            (Some(start), Some(end)) if start != end => {
                let head = if cursor == start || cursor == end {
                    cursor
                } else {
                    end
                };
                let anchor = if head == start { end } else { start };
                TextSelection::new(anchor, head)
            }
            _ => TextSelection::collapsed(cursor),
        }
    }

    fn sync_editor_from_public_state_if_needed(&mut self) -> Result<(), TextEditError> {
        if self.public_state_matches_editor() {
            return Ok(());
        }
        if self.state.value == self.editor.text() {
            self.editor.set_selection(self.state_selection())?;
            self.visual_caret = None;
            self.sync_state_from_editor();
            return Ok(());
        }
        let mut editor = TextEditBuffer::multiline_with_text(self.state.value.clone());
        editor.set_selection(self.state_selection())?;
        self.editor = editor;
        self.visual_caret = None;
        self.sync_state_from_editor();
        Ok(())
    }

    fn public_state_matches_editor(&self) -> bool {
        if self.state.value != self.editor.text() {
            return false;
        }
        if self.normalize_cursor_position() != self.editor.selection().head() {
            return false;
        }
        let range = self.editor.selection().normalized_range();
        let expected = if range.is_empty() {
            (None, None)
        } else {
            (Some(range.start()), Some(range.end()))
        };
        if (self.state.selection_start, self.state.selection_end) != expected {
            return false;
        }
        match self.editor.composition() {
            Some(composition) => {
                self.state.composition_range == Some(composition.replacement_range())
                    && self.state.marked_text.as_deref() == Some(composition.text())
            }
            None => self.state.composition_range.is_none() && self.state.marked_text.is_none(),
        }
    }

    // The backing item has already changed. Roll back the old editor without
    // delivering a write to the callback that referred to that item.
    pub(super) fn discard_composition(&mut self) {
        if self.editor.composition().is_some() {
            self.editor
                .cancel_composition()
                .expect("active composition");
            self.sync_state_from_editor();
        }
    }

    fn sync_state_from_editor(&mut self) {
        self.state.value = self.editor.text().to_string();
        self.sync_selection_and_mark();
    }

    fn sync_selection_and_mark(&mut self) {
        self.wheel_scrolled = false;
        self.state.cursor_position = self.editor.selection().head();
        let range = self.editor.selection().normalized_range();
        if range.is_empty() {
            self.state.selection_start = None;
            self.state.selection_end = None;
        } else {
            self.state.selection_start = Some(range.start());
            self.state.selection_end = Some(range.end());
        }
        if let Some(composition) = self.editor.composition() {
            self.state.composition_range = Some(composition.replacement_range());
            self.state.marked_text = Some(composition.text().to_string());
        } else {
            self.state.composition_range = None;
            self.state.marked_text = None;
        }
    }

    fn emit_change_if_needed(&self, changed: bool) {
        if changed && let Some(handler) = &self.on_change {
            handler(&self.state.value);
        }
    }

    fn key_event_is_text_editing(event: &KeyEvent) -> bool {
        matches!(
            event.key,
            KeyCode::Backspace
                | KeyCode::Delete
                | KeyCode::ArrowLeft
                | KeyCode::ArrowRight
                | KeyCode::ArrowUp
                | KeyCode::ArrowDown
                | KeyCode::Home
                | KeyCode::End
                | KeyCode::Enter
        ) || event
            .char
            .is_some_and(|ch| !ch.is_control() || matches!(ch, '\n' | '\r'))
    }

    fn key_event_would_mutate(event: &KeyEvent) -> bool {
        matches!(
            event.key,
            KeyCode::Backspace | KeyCode::Delete | KeyCode::Enter
        ) || event
            .char
            .is_some_and(|ch| !ch.is_control() || matches!(ch, '\n' | '\r'))
    }
}

impl Default for TextArea {
    fn default() -> Self {
        Self::new()
    }
}

pub fn text_area() -> TextArea {
    TextArea::new()
}

fn normalize_multiline_line_endings(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(ch);
        }
    }
    out
}

fn clamp_caret_to_viewport(caret: Bounds, viewport: Bounds) -> Bounds {
    let min_x = viewport.x();
    let max_x = (viewport.max_x() - caret.width()).max(min_x);
    let min_y = viewport.y();
    let max_y = (viewport.max_y() - caret.height()).max(min_y);
    Bounds::from_xywh(
        caret.x().clamp(min_x, max_x),
        caret.y().clamp(min_y, max_y),
        caret.width(),
        caret.height(),
    )
}
