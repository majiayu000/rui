use super::*;

impl TextEditBuffer {
    pub fn commit_composition(&mut self, text: &str) -> Result<(), TextEditError> {
        self.edit(|this| {
            let range = this
                .composition
                .as_ref()
                .map_or_else(|| this.selected_range(), TextComposition::replacement_range);
            this.replace_range_internal(range, text)?;
            this.composition = None;
            this.selection = TextSelection::collapsed(range.start() + text.len());
            Ok(())
        })
    }

    pub fn commit_composition_replacing_utf16(
        &mut self,
        text: &str,
        replacement_range: Utf16TextRange,
    ) -> Result<(), TextEditError> {
        self.edit(|this| {
            this.ensure_text_allowed(text)?;
            let replacement_range = replacement_range.to_text_range(&this.text)?;
            this.replace_range_internal(replacement_range, text)?;
            this.composition = None;
            this.selection = TextSelection::collapsed(replacement_range.start() + text.len());
            Ok(())
        })
    }

    pub fn commit_current_composition(&mut self) -> Result<(), TextEditError> {
        self.edit(|this| {
            let composition = this
                .composition
                .take()
                .ok_or(TextEditError::CompositionMissing)?;
            this.selection = TextSelection::collapsed(composition.replacement_range().end());
            Ok(())
        })
    }
}

impl TextEditBuffer {
    pub fn begin_composition(&mut self, text: &str) -> Result<(), TextEditError> {
        if self.composition.is_some() {
            return Err(TextEditError::CompositionActive);
        }
        self.ensure_text_allowed(text)?;
        self.begin_composition_in_range(text, self.selected_range())
    }

    pub fn begin_composition_replacing_utf16(
        &mut self,
        text: &str,
        replacement_range: Utf16TextRange,
    ) -> Result<(), TextEditError> {
        if self.composition.is_some() {
            return Err(TextEditError::CompositionActive);
        }
        self.ensure_text_allowed(text)?;
        let replacement_range = replacement_range.to_text_range(&self.text)?;
        self.begin_composition_in_range(text, replacement_range)
    }

    fn begin_composition_in_range(
        &mut self,
        text: &str,
        original_range: TextRange,
    ) -> Result<(), TextEditError> {
        let before = self.snapshot();
        let original_text = self.text[original_range.start()..original_range.end()].to_string();
        self.replace_range_internal(original_range, text)?;
        self.composition_before = Some(before);
        let range = TextRange::ordered(original_range.start(), original_range.start() + text.len());
        self.selection = TextSelection::collapsed(range.end());
        self.composition = Some(TextComposition::new(
            range,
            text.to_string(),
            original_range,
            original_text,
        ));
        Ok(())
    }

    pub fn update_composition(&mut self, text: &str) -> Result<(), TextEditError> {
        self.ensure_text_allowed(text)?;
        let composition = self
            .composition
            .clone()
            .ok_or(TextEditError::CompositionMissing)?;
        self.replace_range_internal(composition.replacement_range(), text)?;
        let range = TextRange::ordered(
            composition.replacement_range().start(),
            composition.replacement_range().start() + text.len(),
        );
        self.selection = TextSelection::collapsed(range.end());
        self.composition = Some(TextComposition::new(
            range,
            text.to_string(),
            composition.original_replacement_range(),
            composition.original_text().to_string(),
        ));
        Ok(())
    }

    pub fn update_composition_replacing_utf16(
        &mut self,
        text: &str,
        replacement_range: Utf16TextRange,
    ) -> Result<(), TextEditError> {
        self.ensure_text_allowed(text)?;
        let replacement_range = replacement_range.to_text_range(&self.text)?;
        let composition = self
            .composition
            .clone()
            .ok_or(TextEditError::CompositionMissing)?;
        let (original_range, original_text) =
            if replacement_range == composition.replacement_range() {
                (
                    composition.original_replacement_range(),
                    composition.original_text().to_string(),
                )
            } else {
                (
                    replacement_range,
                    self.text[replacement_range.start()..replacement_range.end()].to_string(),
                )
            };
        self.replace_range_internal(replacement_range, text)?;
        let range = TextRange::ordered(
            replacement_range.start(),
            replacement_range.start() + text.len(),
        );
        self.selection = TextSelection::collapsed(range.end());
        self.composition = Some(TextComposition::new(
            range,
            text.to_string(),
            original_range,
            original_text,
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updating_and_committing_a_mark_joined_to_the_previous_letter_is_one_edit() {
        let mut buffer = TextEditBuffer::with_text("e😀!");
        let selection = TextSelection::new("e😀".len(), 1);
        buffer.set_selection(selection).unwrap();
        buffer.begin_composition("\u{301}").unwrap();
        buffer.update_composition("\u{308}").unwrap();
        assert_eq!(buffer.text(), "e\u{308}!");
        buffer.commit_composition("\u{300}").unwrap();
        assert_eq!(buffer.text(), "e\u{300}!");
        assert_eq!(buffer.cursor(), "e\u{300}".len());
        assert!(buffer.composition().is_none());

        buffer.undo().unwrap();
        assert_eq!(buffer.text(), "e😀!");
        assert_eq!(buffer.selection(), selection);
        assert!(!buffer.undo().unwrap().changed);
        buffer.redo().unwrap();
        assert_eq!(buffer.text(), "e\u{300}!");
        assert_eq!(buffer.cursor(), "e\u{300}".len());
    }

    #[test]
    fn a_joined_mark_survives_a_rejected_commit_and_can_be_retried() {
        let mut buffer = TextEditBuffer::with_text("e");
        buffer.begin_composition("\u{301}").unwrap();
        let before = buffer.clone();
        assert_eq!(
            buffer.commit_composition("\n"),
            Err(TextEditError::MultilineDisabled)
        );
        assert_eq!(buffer, before);
        buffer.commit_composition("!").unwrap();
        assert_eq!(buffer.text(), "e!");
        assert!(buffer.composition().is_none());
    }

    #[test]
    fn only_the_exact_joined_mark_can_be_replaced_inside_a_grapheme() {
        let mut buffer = TextEditBuffer::with_text("A👩💻B");
        buffer.set_cursor("A👩".len()).unwrap();
        buffer.begin_composition("\u{200d}").unwrap();
        let before = buffer.clone();
        let partial = Utf16TextRange::new(1, 2).unwrap();
        assert_eq!(
            buffer.commit_composition_replacing_utf16("X", partial),
            Err(TextEditError::InvalidBoundary {
                index: "A👩".len()
            })
        );
        assert_eq!(buffer, before);

        let marked = Utf16TextRange::new(3, 1).unwrap();
        buffer
            .update_composition_replacing_utf16("\u{200d}", marked)
            .unwrap();
        buffer
            .commit_composition_replacing_utf16("\u{200d}", marked)
            .unwrap();
        assert_eq!(buffer.text(), "A👩‍💻B");
        assert_eq!(buffer.cursor(), "A👩‍💻".len());
        buffer.undo().unwrap();
        assert_eq!(buffer.text(), "A👩💻B");
        assert_eq!(buffer.cursor(), "A👩".len());
    }

    #[test]
    fn inserting_after_a_joined_mark_commits_at_the_next_grapheme_boundary() {
        let mut buffer = TextEditBuffer::with_text("\u{301}x");
        buffer.set_cursor(0).unwrap();
        buffer.begin_composition("e").unwrap();
        buffer.insert_text("!").unwrap();
        assert_eq!(buffer.text(), "e\u{301}!x");
        assert_eq!(buffer.cursor(), "e\u{301}!".len());
        buffer.undo().unwrap();
        assert_eq!(buffer.text(), "\u{301}x");
        assert_eq!(buffer.cursor(), 0);
    }
}
