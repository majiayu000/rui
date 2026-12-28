use super::clipboard::Clipboard;
use super::error::TextEditError;
use super::types::{
    TextComposition, TextEditOutcome, TextInputCommand, TextInputEvent, TextRange, TextSelection,
    Utf16TextRange,
};
use crate::core::event::{KeyCode, KeyEvent};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEditBuffer {
    text: String,
    selection: TextSelection,
    composition: Option<TextComposition>,
    multiline: bool,
    undo: Vec<(EditSnapshot, EditSnapshot)>,
    redo: Vec<(EditSnapshot, EditSnapshot)>,
    composition_before: Option<EditSnapshot>,
    edit_depth: usize,
}

mod composition;
mod history;
use history::EditSnapshot;

impl TextEditBuffer {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            selection: TextSelection::collapsed(0),
            composition: None,
            multiline: false,
            undo: Vec::new(),
            redo: Vec::new(),
            composition_before: None,
            edit_depth: 0,
        }
    }

    pub fn with_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.len();
        Self {
            text,
            selection: TextSelection::collapsed(cursor),
            composition: None,
            multiline: false,
            undo: Vec::new(),
            redo: Vec::new(),
            composition_before: None,
            edit_depth: 0,
        }
    }

    pub fn multiline() -> Self {
        Self {
            multiline: true,
            ..Self::new()
        }
    }

    pub fn multiline_with_text(text: impl Into<String>) -> Self {
        let mut buffer = Self::with_text(text);
        buffer.multiline = true;
        buffer
    }

    pub fn allow_multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.selection.head()
    }

    pub fn selection(&self) -> TextSelection {
        self.selection
    }

    pub fn selected_range(&self) -> TextRange {
        self.selection.normalized_range()
    }

    pub fn selected_text(&self) -> &str {
        let range = self.selected_range();
        &self.text[range.start()..range.end()]
    }

    pub fn composition(&self) -> Option<&TextComposition> {
        self.composition.as_ref()
    }

    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    pub fn set_cursor(&mut self, index: usize) -> Result<(), TextEditError> {
        self.ensure_offset_boundary(index)?;
        if let Some(composition) = &self.composition {
            let range = composition.replacement_range();
            if index < range.start() || index > range.end() {
                return Err(TextEditError::CompositionActive);
            }
        }
        self.selection = TextSelection::collapsed(index);
        Ok(())
    }

    pub fn set_selection(&mut self, selection: TextSelection) -> Result<(), TextEditError> {
        let selected_range = selection.normalized_range();
        self.ensure_valid_range(selected_range)?;
        if let Some(composition) = &self.composition {
            let range = composition.replacement_range();
            if selected_range.start() < range.start() || selected_range.end() > range.end() {
                return Err(TextEditError::CompositionActive);
            }
        }
        self.selection = selection;
        Ok(())
    }

    pub fn insert_text(&mut self, text: &str) -> Result<TextEditOutcome, TextEditError> {
        self.edit(|this| {
            this.ensure_text_allowed(text)?;
            if this.composition.is_some() {
                this.commit_current_composition()?;
            }
            let range = this.selected_range();
            this.replace_range_internal(range, text)?;
            this.selection = TextSelection::collapsed(range.start() + text.len());
            Ok(TextEditOutcome {
                changed: !text.is_empty() || !range.is_empty(),
                submitted: false,
            })
        })
    }

    pub fn insert_text_replacing_utf16(
        &mut self,
        text: &str,
        replacement_range: Utf16TextRange,
    ) -> Result<TextEditOutcome, TextEditError> {
        self.edit(|this| {
            this.ensure_text_allowed(text)?;
            let range = replacement_range.to_text_range(&this.text)?;
            this.replace_range_internal(range, text)?;
            this.composition = None;
            this.selection = TextSelection::collapsed(range.start() + text.len());
            Ok(TextEditOutcome {
                changed: !text.is_empty() || !range.is_empty(),
                submitted: false,
            })
        })
    }

    pub fn delete_backward(&mut self) -> Result<TextEditOutcome, TextEditError> {
        self.edit(|this| {
            if this.composition.is_some() {
                return Err(TextEditError::CompositionActive);
            }
            if !this.selection.is_collapsed() {
                return this.insert_text("");
            }
            let cursor = this.cursor();
            if cursor == 0 {
                return Ok(TextEditOutcome::default());
            }
            let start = this.previous_boundary(cursor);
            this.replace_range_internal(TextRange::ordered(start, cursor), "")?;
            this.selection = TextSelection::collapsed(start);
            Ok(TextEditOutcome {
                changed: true,
                submitted: false,
            })
        })
    }

    pub fn delete_forward(&mut self) -> Result<TextEditOutcome, TextEditError> {
        self.edit(|this| {
            if this.composition.is_some() {
                return Err(TextEditError::CompositionActive);
            }
            if !this.selection.is_collapsed() {
                return this.insert_text("");
            }
            let cursor = this.cursor();
            if cursor == this.text.len() {
                return Ok(TextEditOutcome::default());
            }
            let end = this.next_boundary(cursor);
            this.replace_range_internal(TextRange::ordered(cursor, end), "")?;
            this.selection = TextSelection::collapsed(cursor);
            Ok(TextEditOutcome {
                changed: true,
                submitted: false,
            })
        })
    }

    pub fn delete_word_backward(&mut self) -> Result<TextEditOutcome, TextEditError> {
        self.edit(|this| {
            if this.composition.is_some() {
                return Err(TextEditError::CompositionActive);
            }
            if !this.selection.is_collapsed() {
                return this.insert_text("");
            }
            let cursor = this.cursor();
            if cursor == 0 {
                return Ok(TextEditOutcome::default());
            }
            let start = this.word_left_boundary(cursor);
            this.replace_range_internal(TextRange::ordered(start, cursor), "")?;
            this.selection = TextSelection::collapsed(start);
            Ok(TextEditOutcome {
                changed: start != cursor,
                submitted: false,
            })
        })
    }

    pub fn delete_word_forward(&mut self) -> Result<TextEditOutcome, TextEditError> {
        self.edit(|this| {
            if this.composition.is_some() {
                return Err(TextEditError::CompositionActive);
            }
            if !this.selection.is_collapsed() {
                return this.insert_text("");
            }
            let cursor = this.cursor();
            if cursor == this.text.len() {
                return Ok(TextEditOutcome::default());
            }
            let end = this.word_right_boundary(cursor);
            this.replace_range_internal(TextRange::ordered(cursor, end), "")?;
            this.selection = TextSelection::collapsed(cursor);
            Ok(TextEditOutcome {
                changed: end != cursor,
                submitted: false,
            })
        })
    }

    pub fn move_left(&mut self, extend: bool) -> Result<(), TextEditError> {
        let target = if !extend && !self.selection.is_collapsed() {
            self.selected_range().start()
        } else {
            self.previous_boundary(self.cursor())
        };
        self.move_to(target, extend)
    }

    pub fn move_right(&mut self, extend: bool) -> Result<(), TextEditError> {
        let target = if !extend && !self.selection.is_collapsed() {
            self.selected_range().end()
        } else {
            self.next_boundary(self.cursor())
        };
        self.move_to(target, extend)
    }

    pub fn move_word_left(&mut self, extend: bool) -> Result<(), TextEditError> {
        self.move_to(self.word_left_boundary(self.cursor()), extend)
    }

    pub fn move_word_right(&mut self, extend: bool) -> Result<(), TextEditError> {
        self.move_to(self.word_right_boundary(self.cursor()), extend)
    }

    pub fn move_line_start(&mut self, extend: bool) -> Result<(), TextEditError> {
        self.move_to(self.line_start(self.cursor()), extend)
    }

    pub fn move_line_end(&mut self, extend: bool) -> Result<(), TextEditError> {
        self.move_to(self.line_end(self.cursor()), extend)
    }

    pub fn move_document_start(&mut self, extend: bool) -> Result<(), TextEditError> {
        self.move_to(0, extend)
    }

    pub fn move_document_end(&mut self, extend: bool) -> Result<(), TextEditError> {
        self.move_to(self.text.len(), extend)
    }

    /// Returns the byte range of the word (or punctuation/whitespace run)
    /// containing `index`, suitable for double-click selection.
    pub fn word_range_at(&self, index: usize) -> Result<TextRange, TextEditError> {
        self.ensure_offset_boundary(index)?;
        if self.text.is_empty() {
            return Ok(TextRange::ordered(0, 0));
        }

        let probe_right = self.char_at(index).filter(|ch| *ch != '\n');
        let probe_left = self.grapheme_base_before(index).filter(|ch| *ch != '\n');
        let (target_class, mut start, mut end) = match (probe_right, probe_left) {
            (Some(r), Some(l))
                if CharClass::of(r) != CharClass::Word && CharClass::of(l) == CharClass::Word =>
            {
                (CharClass::Word, index, index)
            }
            (Some(r), _) => (CharClass::of(r), index, self.next_boundary(index)),
            (None, Some(l)) => (CharClass::of(l), self.previous_boundary(index), index),
            (None, None) => return Ok(TextRange::ordered(index, index)),
        };

        while let Some(ch) = self.grapheme_base_before(start) {
            if ch == '\n' || CharClass::of(ch) != target_class {
                break;
            }
            start = self.previous_boundary(start);
        }
        while let Some(ch) = self.char_at(end) {
            if ch == '\n' || CharClass::of(ch) != target_class {
                break;
            }
            end = self.next_boundary(end);
        }

        Ok(TextRange::ordered(start, end))
    }

    /// Returns the byte range of the line containing `index`, excluding the
    /// trailing newline, suitable for triple-click selection.
    pub fn line_range_at(&self, index: usize) -> Result<TextRange, TextEditError> {
        self.ensure_offset_boundary(index)?;
        let start = self.line_start(index);
        let end = self.line_end(index);
        Ok(TextRange::ordered(start, end))
    }

    pub fn move_up(&mut self, extend: bool) -> Result<(), TextEditError> {
        let cursor = self.cursor();
        let current_start = self.line_start(cursor);
        if current_start == 0 {
            return self.move_to(0, extend);
        }
        let column = self.char_column(current_start, cursor);
        let previous_end = current_start - 1;
        let previous_start = self.line_start(previous_end);
        let target = self.index_at_char_column(previous_start, previous_end, column);
        self.move_to(target, extend)
    }

    pub fn move_down(&mut self, extend: bool) -> Result<(), TextEditError> {
        let cursor = self.cursor();
        let current_start = self.line_start(cursor);
        let current_end = self.line_end(cursor);
        if current_end == self.text.len() {
            return self.move_to(self.text.len(), extend);
        }
        let column = self.char_column(current_start, cursor);
        let next_start = current_end + 1;
        let next_end = self.line_end(next_start);
        let target = self.index_at_char_column(next_start, next_end, column);
        self.move_to(target, extend)
    }

    pub fn set_composition_selection_utf16(
        &mut self,
        selection: Utf16TextRange,
    ) -> Result<(), TextEditError> {
        let composition = self
            .composition
            .as_ref()
            .ok_or(TextEditError::CompositionMissing)?;
        let relative = selection.to_text_range(composition.text())?;
        let composition_start = composition.replacement_range().start();
        self.selection = TextSelection::new(
            composition_start + relative.start(),
            composition_start + relative.end(),
        );
        Ok(())
    }

    pub fn cancel_composition(&mut self) -> Result<(), TextEditError> {
        if self.composition.is_none() {
            return Err(TextEditError::CompositionMissing);
        }
        let before = self
            .composition_before
            .take()
            .expect("composition has an original snapshot");
        self.restore(before);
        Ok(())
    }

    pub fn apply_text_input_event(
        &mut self,
        event: TextInputEvent,
    ) -> Result<TextEditOutcome, TextEditError> {
        self.apply_text_input_command(event.into())
    }

    #[doc(hidden)]
    pub fn apply_text_input_command(
        &mut self,
        command: TextInputCommand,
    ) -> Result<TextEditOutcome, TextEditError> {
        match command {
            TextInputCommand::Undo => self.undo(),
            TextInputCommand::Redo => self.redo(),
            TextInputCommand::InsertText(text) => self.insert_text(&text),
            TextInputCommand::InsertTextReplacing {
                text,
                replacement_range,
            } => self.insert_text_replacing_utf16(&text, replacement_range),
            TextInputCommand::BeginComposition(text) => {
                self.begin_composition(&text)?;
                Ok(changed())
            }
            TextInputCommand::BeginCompositionReplacing {
                text,
                replacement_range,
            } => {
                self.begin_composition_replacing_utf16(&text, replacement_range)?;
                Ok(changed())
            }
            TextInputCommand::UpdateComposition(text) => {
                self.update_composition(&text)?;
                Ok(changed())
            }
            TextInputCommand::UpdateCompositionReplacing {
                text,
                replacement_range,
            } => {
                self.update_composition_replacing_utf16(&text, replacement_range)?;
                Ok(changed())
            }
            TextInputCommand::CommitComposition(text) => {
                self.commit_composition(&text)?;
                Ok(changed())
            }
            TextInputCommand::CommitCurrentComposition { .. } => {
                self.commit_current_composition()?;
                Ok(changed())
            }
            TextInputCommand::CommitCompositionReplacing {
                text,
                replacement_range,
            } => {
                self.commit_composition_replacing_utf16(&text, replacement_range)?;
                Ok(changed())
            }
            TextInputCommand::SetCompositionSelection(selection) => {
                self.set_composition_selection_utf16(selection)?;
                Ok(TextEditOutcome::default())
            }
            TextInputCommand::SetAccessibilitySelection(selection) => {
                self.set_selection(selection)?;
                Ok(TextEditOutcome::default())
            }
            TextInputCommand::CancelComposition => {
                self.cancel_composition()?;
                Ok(changed())
            }
        }
    }

    pub fn apply_key_event(&mut self, event: &KeyEvent) -> Result<TextEditOutcome, TextEditError> {
        match event.key {
            KeyCode::Backspace => {
                if Self::event_has_word_delete_modifiers(event) {
                    self.delete_word_backward()
                } else {
                    self.delete_backward()
                }
            }
            KeyCode::Delete => {
                if Self::event_has_word_delete_modifiers(event) {
                    self.delete_word_forward()
                } else {
                    self.delete_forward()
                }
            }
            KeyCode::ArrowLeft => {
                if event.modifiers.meta {
                    self.move_line_start(event.modifiers.shift)?;
                } else if event.modifiers.alt || event.modifiers.ctrl {
                    self.move_word_left(event.modifiers.shift)?;
                } else {
                    self.move_left(event.modifiers.shift)?;
                }
                Ok(TextEditOutcome::default())
            }
            KeyCode::ArrowRight => {
                if event.modifiers.meta {
                    self.move_line_end(event.modifiers.shift)?;
                } else if event.modifiers.alt || event.modifiers.ctrl {
                    self.move_word_right(event.modifiers.shift)?;
                } else {
                    self.move_right(event.modifiers.shift)?;
                }
                Ok(TextEditOutcome::default())
            }
            KeyCode::ArrowUp => {
                if event.modifiers.meta {
                    self.move_document_start(event.modifiers.shift)?;
                } else {
                    self.move_up(event.modifiers.shift)?;
                }
                Ok(TextEditOutcome::default())
            }
            KeyCode::ArrowDown => {
                if event.modifiers.meta {
                    self.move_document_end(event.modifiers.shift)?;
                } else {
                    self.move_down(event.modifiers.shift)?;
                }
                Ok(TextEditOutcome::default())
            }
            KeyCode::Home => {
                if event.modifiers.ctrl || event.modifiers.meta {
                    self.move_document_start(event.modifiers.shift)?;
                } else {
                    self.move_line_start(event.modifiers.shift)?;
                }
                Ok(TextEditOutcome::default())
            }
            KeyCode::End => {
                if event.modifiers.ctrl || event.modifiers.meta {
                    self.move_document_end(event.modifiers.shift)?;
                } else {
                    self.move_line_end(event.modifiers.shift)?;
                }
                Ok(TextEditOutcome::default())
            }
            KeyCode::Enter => {
                if self.multiline {
                    self.insert_text("\n")
                } else {
                    Ok(TextEditOutcome {
                        changed: false,
                        submitted: true,
                    })
                }
            }
            _ => self.insert_char_from_event(event),
        }
    }

    fn event_has_word_delete_modifiers(event: &KeyEvent) -> bool {
        event.modifiers.ctrl || event.modifiers.alt || event.modifiers.meta
    }

    pub fn copy_selection_to<C: Clipboard + ?Sized>(
        &self,
        clipboard: &mut C,
    ) -> Result<bool, TextEditError> {
        if self.selection.is_collapsed() {
            return Ok(false);
        }
        clipboard.write_text(self.selected_text())?;
        Ok(true)
    }

    pub fn cut_selection_to<C: Clipboard + ?Sized>(
        &mut self,
        clipboard: &mut C,
    ) -> Result<TextEditOutcome, TextEditError> {
        if !self.copy_selection_to(clipboard)? {
            return Ok(TextEditOutcome::default());
        }
        self.insert_text("")
    }

    pub fn paste_from<C: Clipboard + ?Sized>(
        &mut self,
        clipboard: &mut C,
    ) -> Result<TextEditOutcome, TextEditError> {
        match clipboard.read_text()? {
            Some(text) => self.insert_text(&text),
            None => Ok(TextEditOutcome::default()),
        }
    }

    fn insert_char_from_event(
        &mut self,
        event: &KeyEvent,
    ) -> Result<TextEditOutcome, TextEditError> {
        let is_alt_gr = event.modifiers.ctrl && event.modifiers.alt && !event.modifiers.meta;
        if event.modifiers.meta || (event.modifiers.ctrl && !is_alt_gr) {
            return Ok(TextEditOutcome::default());
        }
        if let Some(ch) = event.char
            && !ch.is_control()
        {
            return self.insert_text(&ch.to_string());
        }
        Ok(TextEditOutcome::default())
    }

    fn move_to(&mut self, index: usize, extend: bool) -> Result<(), TextEditError> {
        let selection = if extend {
            TextSelection::new(self.selection.anchor(), index)
        } else {
            TextSelection::collapsed(index)
        };
        self.set_selection(selection)
    }

    fn replace_range_internal(
        &mut self,
        range: TextRange,
        text: &str,
    ) -> Result<(), TextEditError> {
        // Marked text can form a grapheme with its neighbors. Only its exact
        // byte span remains replaceable inside the newly joined grapheme.
        if self
            .composition
            .as_ref()
            .map(TextComposition::replacement_range)
            != Some(range)
        {
            self.ensure_valid_range(range)?;
        }
        self.ensure_text_allowed(text)?;
        self.text.replace_range(range.start()..range.end(), text);
        Ok(())
    }

    pub(crate) fn is_single_line(text: &str) -> bool {
        !text.contains(['\n', '\r'])
    }

    fn ensure_text_allowed(&self, text: &str) -> Result<(), TextEditError> {
        (self.multiline || Self::is_single_line(text))
            .then_some(())
            .ok_or(TextEditError::MultilineDisabled)
    }

    fn ensure_valid_range(&self, range: TextRange) -> Result<(), TextEditError> {
        if range.end() > self.text.len() {
            return Err(TextEditError::InvalidRange {
                start: range.start(),
                end: range.end(),
            });
        }
        self.ensure_offset_boundary(range.start())?;
        self.ensure_offset_boundary(range.end())
    }

    fn ensure_offset_boundary(&self, index: usize) -> Result<(), TextEditError> {
        if index <= self.text.len()
            && self.text.is_char_boundary(index)
            && self.is_grapheme_boundary(index)
        {
            Ok(())
        } else {
            Err(TextEditError::InvalidBoundary { index })
        }
    }

    fn is_grapheme_boundary(&self, index: usize) -> bool {
        index == 0
            || index == self.text.len()
            || self
                .text
                .grapheme_indices(true)
                .any(|(byte_index, _)| byte_index == index)
    }

    fn previous_boundary(&self, index: usize) -> usize {
        if index == 0 {
            return 0;
        }
        self.text
            .grapheme_indices(true)
            .take_while(|(byte_index, _)| *byte_index < index)
            .last()
            .map(|(byte_index, _)| byte_index)
            .unwrap_or(0)
    }

    fn next_boundary(&self, index: usize) -> usize {
        if index >= self.text.len() {
            return self.text.len();
        }
        self.text
            .grapheme_indices(true)
            .find(|(byte_index, _)| *byte_index > index)
            .map(|(byte_index, _)| byte_index)
            .unwrap_or(self.text.len())
    }

    fn grapheme_base_before(&self, index: usize) -> Option<char> {
        if index == 0 {
            return None;
        }
        let prev = self.previous_boundary(index);
        self.text[prev..index].chars().next()
    }

    fn char_at(&self, index: usize) -> Option<char> {
        self.text[index..].chars().next()
    }

    fn word_left_boundary(&self, mut index: usize) -> usize {
        while let Some(ch) = self.grapheme_base_before(index) {
            if !ch.is_whitespace() {
                break;
            }
            index = self.previous_boundary(index);
        }
        let Some(ch) = self.grapheme_base_before(index) else {
            return 0;
        };
        let class = CharClass::of(ch);
        while let Some(ch) = self.grapheme_base_before(index) {
            if CharClass::of(ch) != class || ch.is_whitespace() {
                break;
            }
            index = self.previous_boundary(index);
        }
        index
    }

    fn word_right_boundary(&self, mut index: usize) -> usize {
        while let Some(ch) = self.char_at(index) {
            if !ch.is_whitespace() {
                break;
            }
            index = self.next_boundary(index);
        }
        let Some(ch) = self.char_at(index) else {
            return self.text.len();
        };
        let class = CharClass::of(ch);
        while let Some(ch) = self.char_at(index) {
            if CharClass::of(ch) != class || ch.is_whitespace() {
                break;
            }
            index = self.next_boundary(index);
        }
        index
    }

    fn line_start(&self, index: usize) -> usize {
        self.text[..index]
            .rfind('\n')
            .map(|line| line + 1)
            .unwrap_or(0)
    }

    fn line_end(&self, index: usize) -> usize {
        self.text[index..]
            .find('\n')
            .map(|line| index + line)
            .unwrap_or(self.text.len())
    }

    fn char_column(&self, start: usize, index: usize) -> usize {
        self.text[start..index].graphemes(true).count()
    }

    fn index_at_char_column(&self, start: usize, end: usize, column: usize) -> usize {
        self.text[start..end]
            .grapheme_indices(true)
            .nth(column)
            .map(|(offset, _)| start + offset)
            .unwrap_or(end)
    }
}

impl Default for TextEditBuffer {
    fn default() -> Self {
        Self::new()
    }
}

fn changed() -> TextEditOutcome {
    TextEditOutcome {
        changed: true,
        submitted: false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Word,
    Whitespace,
    Punctuation,
}

impl CharClass {
    fn of(ch: char) -> Self {
        if ch.is_whitespace() {
            Self::Whitespace
        } else if ch.is_alphanumeric() || ch == '_' {
            Self::Word
        } else {
            Self::Punctuation
        }
    }
}
