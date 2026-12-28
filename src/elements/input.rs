//! Text input element

mod native;
mod presentation;
mod state;

mod element;
pub use state::{InputState, InputType};

use crate::advanced_ui::{ControlSize, ControlState, Theme};
use crate::core::ElementId;
use crate::core::accessibility::{
    AccessibilityAction, AccessibilityContext, AccessibilityError, AccessibilityNode,
    AccessibilityRole, AccessibilityTextRange,
};
use crate::core::action::{ActionId, ActionOutcome, StandardAction};
use crate::core::color::Color;
use crate::core::event::{KeyCode, KeyEvent};
use crate::core::geometry::{Bounds, Edges};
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

const INPUT_HORIZONTAL_PADDING: f32 = 12.0;
const INPUT_CARET_WIDTH: f32 = 1.5;
const INPUT_MARKED_UNDERLINE_HEIGHT: f32 = 2.0;
const PASSWORD_MASK: &str = "\u{2022}";

#[derive(Debug, Clone, Copy)]
struct InputPaintTokens {
    pub background: Color,
    pub text: Color,
    pub placeholder: Color,
    pub border: Color,
    pub focus_ring: Color,
    pub font_size: f32,
}

/// Text input component
pub struct Input {
    id: StableId,
    placeholder: String,
    accessibility_label: Option<String>,
    input_type: InputType,
    style: Style,
    state: InputState,
    editor: TextEditBuffer,
    pub(super) value_supplied: bool,
    width: Option<f32>,
    height: Option<f32>,
    on_change: Option<TextCallback>,
    on_submit: Option<TextCallback>,
    on_cancel: Option<Box<dyn Fn()>>,
    on_focus: Option<Box<dyn Fn()>>,
    on_blur: Option<Box<dyn Fn()>>,
    /// Set by [`Input::theme`] or [`Input::size`]; paints with theme tokens.
    theme: Option<Theme>,
    size: ControlSize,
    caret_bounds: Option<Bounds>,
    text_layout: Option<crate::core::text_editing::TextEditLayout>,
    /// Font size and line height used to build `text_layout`.
    /// Retained across soft-fail reshape so `current_text_layout` can reject
    /// last-good layouts whose metrics no longer match the live Input.
    text_layout_shape: Option<(f32, f32)>,
    visual_caret: Option<VisualCaret>,
    scroll_x: f32,
    pointer_selection: PointerSelectionState,
}

impl Input {
    pub fn new() -> Self {
        let mut style = Style::new();
        style.border.radius = Corners::all(6.0);
        style.border.color = Color::hex(0xd1d5db);
        style.border.width = Edges::all(1.0);

        Self {
            id: StableId::new(),
            placeholder: String::new(),
            accessibility_label: None,
            input_type: InputType::default(),
            style,
            state: InputState::default(),
            value_supplied: false,
            editor: TextEditBuffer::new(),
            width: None,
            height: None,
            on_change: None,
            on_submit: None,
            on_cancel: None,
            on_focus: None,
            on_blur: None,
            theme: None,
            size: ControlSize::default(),
            caret_bounds: None,
            text_layout: None,
            text_layout_shape: None,
            visual_caret: None,
            scroll_x: 0.0,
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
        self.editor = TextEditBuffer::with_text(value.into());
        self.pointer_selection = PointerSelectionState::default();
        self.visual_caret = None;
        self.sync_state_from_editor();
        self
    }

    pub fn input_type(mut self, input_type: InputType) -> Self {
        self.input_type = input_type;
        self
    }

    pub fn password(mut self) -> Self {
        self.input_type = InputType::Password;
        self
    }

    pub fn email(mut self) -> Self {
        self.input_type = InputType::Email;
        self
    }

    pub fn number(mut self) -> Self {
        self.input_type = InputType::Number;
        self
    }

    pub fn search(mut self) -> Self {
        self.input_type = InputType::Search;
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

    pub fn w(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.height = Some(height);
        self
    }

    pub fn rounded(mut self, radius: f32) -> Self {
        self.style.border.radius = Corners::all(radius);
        self
    }

    pub fn border_color(mut self, color: impl Into<Color>) -> Self {
        self.style.border.color = color.into();
        self
    }

    /// Paints with `theme` tokens and takes its control height and radius.
    pub fn theme(mut self, theme: Theme) -> Self {
        self.style.border.radius = Corners::all(theme.control_radius());
        self.theme = Some(theme);
        self
    }

    /// Sizes the input like other themed controls (default theme unless
    /// [`Input::theme`] sets one).
    pub fn size(mut self, size: ControlSize) -> Self {
        self.size = size;
        if self.theme.is_none() {
            self = self.theme(Theme::default());
        }
        self
    }

    fn height(&self) -> f32 {
        self.height
            .or_else(|| {
                self.theme
                    .as_ref()
                    .map(|theme| theme.control_height(self.size))
            })
            .unwrap_or(40.0)
    }

    fn paint_tokens(&self) -> Option<InputPaintTokens> {
        let theme = self.theme.as_ref()?;
        let state = ControlState {
            hovered: self.state.hovered,
            disabled: self.state.disabled,
            read_only: self.state.read_only,
            invalid: self.state.invalid,
            focused: self.state.focused,
            ..ControlState::default()
        };
        let text = if self.state.disabled {
            theme.colors.text.with_alpha(theme.state.disabled_opacity)
        } else if self.state.read_only {
            theme.colors.text.with_alpha(theme.state.read_only_opacity)
        } else {
            theme.colors.text
        };
        Some(InputPaintTokens {
            background: theme.surface_color_for_state(state),
            text,
            placeholder: text.with_alpha(0.62),
            border: theme.state_border_color(state, theme.colors.border),
            focus_ring: theme.state.focus_ring,
            font_size: theme.text_size(self.size),
        })
    }

    pub fn on_change(mut self, handler: impl Fn(&str) + 'static) -> Self {
        self.on_change = Some(Box::new(handler));
        self
    }

    pub fn on_submit(mut self, handler: impl Fn(&str) + 'static) -> Self {
        self.on_submit = Some(Box::new(handler));
        self
    }

    pub fn on_cancel(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_cancel = Some(Box::new(handler));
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

    pub fn get_value(&self) -> &str {
        &self.state.value
    }

    pub(crate) fn has_composition(&self) -> bool {
        self.editor.composition().is_some()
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
        let outcome = if event.key == KeyCode::Escape {
            TextEditOutcome {
                changed: false,
                submitted: false,
            }
        } else if matches!(event.char, Some('\n' | '\r')) {
            TextEditOutcome {
                changed: false,
                submitted: true,
            }
        } else {
            self.editor.apply_key_event(event)?
        };
        self.sync_state_from_editor();
        self.emit_change_if_needed(outcome.changed);
        if event.key == KeyCode::Escape {
            self.emit_cancel();
        }
        if outcome.submitted {
            self.emit_submit();
        }
        Ok(outcome)
    }

    pub fn copy_selection_to<C: Clipboard + ?Sized>(
        &mut self,
        clipboard: &mut C,
    ) -> Result<bool, TextEditError> {
        if self.state.disabled || self.input_type == InputType::Password {
            return Ok(false);
        }
        self.sync_editor_from_public_state_if_needed()?;
        self.editor.copy_selection_to(clipboard)
    }

    pub fn cut_selection_to<C: Clipboard + ?Sized>(
        &mut self,
        clipboard: &mut C,
    ) -> Result<TextEditOutcome, TextEditError> {
        if !self.can_edit() || self.input_type == InputType::Password {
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
        let normalized = normalize_single_line_paste(&raw);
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
            log::error!("input {action:?} ran without a clipboard in its event context");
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
                ActionOutcome::handled("input")
            }
            Ok(false) => ActionOutcome::Ignored,
            Err(err) => {
                log::error!("input {action:?} failed: {err}");
                ActionOutcome::Ignored
            }
        }
    }

    fn normalize_cursor_position(&self) -> usize {
        let mut cursor = self.state.cursor_position.min(self.state.value.len());
        while cursor > 0 && !self.state.value.is_char_boundary(cursor) {
            cursor -= 1;
        }
        cursor
    }

    // A selection action can commit the mark before the next IME sync.
    fn cancel_composition_if_locked(&mut self) {
        if !self.can_edit() && self.has_composition() {
            self.apply_text_input_command(TextInputCommand::CancelComposition)
                .expect("editor has an active composition");
        }
    }

    fn can_edit(&self) -> bool {
        !self.state.disabled && !self.state.read_only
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

    fn public_state_matches_editor(&self) -> bool {
        if self.state.value != self.editor.text() {
            return false;
        }

        let selection = self.editor.selection();
        if self.normalize_cursor_position() != selection.head() {
            return false;
        }

        let range = selection.normalized_range();
        let (selection_start, selection_end) = if range.is_empty() {
            (None, None)
        } else {
            (Some(range.start()), Some(range.end()))
        };
        if self.state.selection_start != selection_start
            || self.state.selection_end != selection_end
        {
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

    fn emit_submit(&self) {
        if let Some(handler) = &self.on_submit {
            handler(&self.state.value);
        }
    }

    fn emit_cancel(&self) {
        if let Some(handler) = &self.on_cancel {
            handler();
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
                | KeyCode::Escape
        ) || event
            .char
            .is_some_and(|ch| !ch.is_control() || matches!(ch, '\n' | '\r'))
    }

    pub(crate) fn key_event_would_mutate(event: &KeyEvent) -> bool {
        matches!(
            event.key,
            KeyCode::Backspace | KeyCode::Delete | KeyCode::Enter
        ) || event
            .char
            .is_some_and(|ch| !ch.is_control() || matches!(ch, '\n' | '\r'))
    }
}

impl Default for Input {
    fn default() -> Self {
        Self::new()
    }
}

/// Create a new Input
pub fn input() -> Input {
    Input::new()
}

/// Normalize clipboard text for single-line inputs: strip trailing line breaks
/// and collapse internal `\r\n`, `\r`, or `\n` sequences into a single space.
fn normalize_single_line_paste(raw: &str) -> String {
    let trimmed = raw.trim_end_matches(['\r', '\n']);
    let mut out = String::with_capacity(trimmed.len());
    let mut chars = trimmed.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' || ch == '\n' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

pub(super) fn clamp_caret_to_viewport(caret: Bounds, viewport: Bounds) -> Bounds {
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

#[cfg(test)]
mod tests;
