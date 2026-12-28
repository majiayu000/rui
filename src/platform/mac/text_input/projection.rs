use super::{
    MacImeSession, NSRange, TextEditError, TextInputCommand, Utf16TextRange,
    appkit_replacement_range, collapsed_at_end, not_found_range,
};
use crate::core::text_editing::{TextEditBuffer, TextInputSnapshot, TextSelection};
use crate::elements::element::{NativeTextCoordinates, NativeTextRanges};
use std::{cell::RefCell, rc::Rc};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

pub(super) type MaskedBatch = Rc<RefCell<NativeTextRanges>>;

// A masked edit can change the projected width before the editor has
// accepted it. Keep the context needed to interpret the next callback.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PendingMask {
    Edit,
    // A begin or a commit could have failed in the projected document.
    UncertainMark,
    // A rollback may have restored a different selection than we projected.
    Cancelled,
}

impl MacImeSession {
    pub(super) fn continuing_mark(&self) -> bool {
        self.marked_text.is_some() && self.pending_mask != Some(PendingMask::UncertainMark)
    }

    pub(super) fn callback_coordinates(
        &mut self,
        explicit: Option<Utf16TextRange>,
        native_range: NSRange,
        text: &str,
        uncertain: bool,
        begin: bool,
    ) -> Result<Option<NativeTextCoordinates>, TextEditError> {
        let Some(snapshot) = &self.snapshot else {
            return Ok(None);
        };
        if snapshot.mask.is_none() {
            return Ok(Some(NativeTextCoordinates::Value));
        }
        let accepted = self
            .masked_batch
            .get_or_insert_with(|| {
                // The first callback after sync can still belong to the old mark.
                Rc::new(RefCell::new(NativeTextRanges {
                    before_mark: self.marked_text.as_ref().map(|_| Vec::new()),
                    ..Default::default()
                }))
            })
            .clone();
        // Only single-line Input supplies masks. Don't let a rejected candidate
        // cover valid offsets with an apparent surrogate pair before dispatch.
        if !TextEditBuffer::is_single_line(text) {
            return Ok(Some(NativeTextCoordinates::Unprojected(accepted)));
        }
        // A projected mark may have ended and a projected selection may
        // have rolled back. Keep their reported coordinates until dispatch.
        let tentative_echo = matches!(
            self.pending_mask,
            Some(PendingMask::UncertainMark | PendingMask::Cancelled)
        );
        let raw = if (explicit.is_some() || tentative_echo) && self.pending_text.is_some() {
            appkit_replacement_range(native_range)?
        } else {
            None
        };
        if uncertain || self.pending_mask.is_some() {
            self.pending_mask = Some(if begin && (explicit.is_some() || raw.is_some()) {
                PendingMask::UncertainMark
            } else if !begin && self.pending_mask == Some(PendingMask::Cancelled) {
                PendingMask::Cancelled
            } else {
                PendingMask::Edit
            });
        }
        Ok(Some(NativeTextCoordinates::Masked {
            raw,
            accepted,
            check_mark: self.pending_mask.is_some(),
        }))
    }

    pub(super) fn current_masked_batch(&self) -> Option<NativeTextCoordinates> {
        // Ending a mark does not confirm the width of earlier tentative edits.
        // Keep using accepted spans until the next snapshot.
        self.masked_batch
            .as_ref()
            .map(|accepted| NativeTextCoordinates::Masked {
                raw: None,
                accepted: accepted.clone(),
                check_mark: self.pending_mask.is_some(),
            })
    }

    pub(super) fn callback_replacement(
        &self,
        range: NSRange,
        use_mark: bool,
    ) -> Result<(Option<Utf16TextRange>, NSRange, bool), TextEditError> {
        // A marked range in the display snapshot may be masked. Projected
        // offsets can also outlive a drain until the next editor snapshot.
        let echoed = if self.marked_text.is_some() {
            self.snapshot.is_some() && range == self.marked_range
        } else {
            self.pending_text.is_some() && range == self.selected_range
        };
        let Some(mut explicit) = appkit_replacement_range(range)?.filter(|_| !echoed) else {
            let target = if use_mark && self.marked_range != not_found_range() {
                self.marked_range
            } else {
                self.selected_range
            };
            return Ok((None, target, false));
        };

        // A tentative edit may have changed the projected UTF-16 width
        // without changing the value. In that case keep the raw coordinates
        // until the editor can resolve them against its accepted spans.
        if self.pending_mask.is_none()
            && let Some(mask) = self.snapshot.as_ref().and_then(|snapshot| snapshot.mask)
            && let Some(pending) = &self.pending_text
        {
            let prefix = self.pending_prefix.map_or(0, |(_, units)| units);
            let mut uncertain = false;
            let mut displayed = |offset: usize| -> Result<Option<usize>, TextEditError> {
                if offset <= prefix {
                    uncertain |= prefix != 0 && offset == prefix;
                    return Ok(Some(offset));
                }
                let mut units = prefix;
                for (index, (byte, grapheme)) in pending.grapheme_indices(true).enumerate() {
                    let previous = units;
                    units += grapheme.encode_utf16().count();
                    if offset == units {
                        // Hidden context can change the boundary even across a run
                        // of raw input, for example in a sequence of regional indicators.
                        let end = byte + grapheme.len();
                        uncertain |= prefix != 0
                            || pending[..end].contains(mask)
                            || pending[end..].starts_with(mask);
                        return Ok(Some(prefix + index + 1));
                    }
                    if offset < units {
                        // A mask can join a combining mark that the hidden value
                        // would keep separate. Reject split surrogates here and
                        // leave grapheme boundaries to the actual editor.
                        return Utf16TextRange::new(offset - previous, 0)?
                            .to_text_range(grapheme)
                            .map(|_| None)
                            .map_err(|_| TextEditError::InvalidBoundary { index: offset });
                    }
                }
                // An earlier edit may be rejected. Leave out-of-bounds
                // positions to the editor that owns the accepted document.
                Ok(None)
            };
            if let (Some(start), Some(end)) =
                (displayed(explicit.location())?, displayed(explicit.end())?)
            {
                explicit = Utf16TextRange::new(start, end - start)?;
            } else {
                uncertain = true;
            }
            return Ok((Some(explicit), range, uncertain));
        }
        Ok((Some(explicit), range, false))
    }

    pub(super) fn restore_preedit_origin(&mut self, origin: super::PreeditOrigin) {
        self.selected_range = origin.selection;
        self.caret_range = origin.caret;
        self.pending_text = origin.pending_text;
        self.pending_prefix = origin.pending_prefix;
        if let Some(original) = origin.snapshot
            && let Some(current) = self.snapshot.take()
        {
            let mask = current.mask;
            let rollback = current.rollback;
            if let Some(before) = rollback {
                let (a, b) = (before.anchor_utf16, before.head_utf16);
                self.selected_range = NSRange::new(a.min(b), a.abs_diff(b));
                self.caret_range = NSRange::new(b, 0);
            }
            // An inserted joiner can change the number of masks without
            // occupying a displayed cell. Restore from the editor's count.
            let public = if let (Some(mask), Some(before)) = (mask, rollback) {
                let mut shown = current.into_text();
                let kept = shown.len() / mask.len_utf8();
                shown.truncate(before.mask_count * mask.len_utf8());
                shown.extend(std::iter::repeat_n(
                    mask,
                    before.mask_count.saturating_sub(kept),
                ));
                shown
            } else if let Some(mark) = current.composition()
                && rollback.map_or_else(
                    || current.text().get(..mark.start()) == Some(original.text()),
                    |before| before.insertion,
                )
            {
                let mut shown = current.into_text();
                shown.replace_range(mark.start()..mark.end(), "");
                shown
            } else {
                // Only project earlier text privately when it is still in the
                // same display mode. Wait for sync to publish a replacement.
                self.pending_text = Some(if original.mask == mask {
                    original.into_text()
                } else {
                    String::new()
                });
                self.pending_prefix = None;
                String::new()
            };
            let mut restored = TextInputSnapshot::new(public, TextSelection::collapsed(0), None);
            restored.mask = mask;
            self.snapshot = Some(restored);
        }
        // Cancel also has a pending selection, possibly in masked coordinates.
        if self.pending_text.is_none()
            && let Some(snapshot) = &self.snapshot
        {
            let bytes = snapshot.text().len();
            let units = if snapshot.selection().head() == bytes {
                self.caret_range.location
            } else {
                snapshot.text().encode_utf16().count()
            };
            self.pending_text = Some(String::new());
            self.pending_prefix = Some((bytes, units));
        }
    }

    // Multiple callbacks can arrive before the editor sees any of them. Apply
    // their actual spans in order, without rewriting the commands sent to it.
    pub(super) fn project_edit(&mut self, target: NSRange, text: &str) -> Option<(&str, usize)> {
        let snapshot = self.snapshot.as_ref()?;
        let mut replacement = appkit_replacement_range(target).ok()??;
        if self.pending_text.is_none() {
            let known = if target == self.marked_range {
                snapshot.composition()
            } else if target == self.selected_range {
                Some(snapshot.selection().normalized_range())
            } else {
                None
            };
            self.pending_prefix = known
                .filter(|range| range.end() == snapshot.text().len())
                .map(|range| (range.start(), target.location));
        }
        let document = self.pending_text.get_or_insert_with(|| {
            let start = self.pending_prefix.map_or(0, |(bytes, _)| bytes);
            snapshot.text()[start..].to_owned()
        });
        if let Some((bytes, units)) = self.pending_prefix {
            if target.location >= units
                && replacement.end() == units + document.encode_utf16().count()
            {
                replacement = Utf16TextRange::new(target.location - units, target.length).ok()?;
            } else {
                // A later callback now needs the earlier text for segmentation.
                document.insert_str(0, &snapshot.text()[..bytes]);
                self.pending_prefix = None;
            }
        }
        let range = replacement.to_text_range(document).ok()?;
        let bytes = range.start()..range.end();
        document.replace_range(bytes, text);
        Some((document, range.start() + text.len()))
    }

    pub(super) fn cancel_composition(&mut self) {
        let marked = self.marked_text.take().is_some();
        if marked || self.pending_mask.is_some() {
            let source = self.current_masked_batch();
            self.events
                .push_back((TextInputCommand::CancelComposition, source));
            if self.pending_mask.is_some() {
                self.pending_mask = Some(PendingMask::Cancelled);
            }
            if marked && let Some(origin) = self.preedit_origin.take() {
                self.restore_preedit_origin(origin);
            }
        }
        self.marked_range = not_found_range();
    }

    pub(super) fn commit_marked_text(&mut self) {
        let text = if let Some(text) = self.marked_text.take() {
            self.selected_range = self
                .committed_caret(
                    self.marked_range,
                    &text,
                    collapsed_at_end(self.marked_range),
                )
                .unwrap_or(self.selected_range);
            self.caret_range = self.selected_range;
            self.marked_range = not_found_range();
            text
        } else if self.pending_mask.is_some() {
            // Dispatch supplies the accepted legacy text only if the mark survived.
            String::new()
        } else {
            return;
        };
        // Unmark ends the accepted composition at the editor's caret.
        if self.pending_mask.is_some() {
            self.pending_mask = Some(PendingMask::Edit);
        }
        let source = self.current_masked_batch();
        self.events.push_back((
            TextInputCommand::CommitCurrentComposition { legacy_text: text },
            source,
        ));
    }

    pub(super) fn committed_caret(
        &mut self,
        target: NSRange,
        text: &str,
        mut caret: NSRange,
    ) -> Option<NSRange> {
        // A commit can join the following text into the same grapheme. Match
        // TextEditBuffer's caret adjustment, but never expand a preedit span.
        if let Some((document, end)) = self.project_edit(target, text) {
            let mut cursor = GraphemeCursor::new(end, document.len(), true);
            if cursor.is_boundary(document, 0) == Ok(false)
                && let Ok(Some(next)) = cursor.next_boundary(document, 0)
            {
                caret.location += document[end..next].encode_utf16().count();
            }
        } else if self.pending_mask.is_some() {
            // A rejected range cannot end the projected mark or move its
            // caret. Resolve the next callback against the surviving owner.
            if self.marked_text.is_some() {
                self.pending_mask = Some(PendingMask::UncertainMark);
            }
            return None;
        }
        Some(caret)
    }
}
