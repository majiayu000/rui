//! Native input snapshots and replacement ranges for plain and masked text.

use super::{Input, InputType, PASSWORD_MASK};
use crate::core::ElementId;
use crate::core::geometry::Point;
use crate::core::text_editing::{
    TextEditError, TextEditOutcome, TextInputCommand, TextInputGeometry, TextInputSnapshot,
    TextRange, TextSelection, Utf16TextRange,
};
use crate::elements::element::{
    EventContext, NativeTextCoordinates, NativeTextRanges, NativeTextSpan,
};
use unicode_segmentation::UnicodeSegmentation;

// Outside the accepted spans each displayed mask represents one grapheme.
// Inside them AppKit still uses the original UTF-16 width until the next sync.
fn masked_value_offset(
    text: &str,
    spans: &[NativeTextSpan],
    range: Utf16TextRange,
    at: usize,
) -> Result<(usize, bool), TextEditError> {
    let invalid = TextEditError::InvalidBoundary { index: at };
    let mut units = at;
    let mut from = 0;
    for pending in spans {
        let span = pending.range;
        let prefix = text
            .get(from..span.start())
            .ok_or_else(|| invalid.clone())?;
        let raw = text
            .get(span.start()..span.end())
            .ok_or_else(|| invalid.clone())?;
        if pending.after_join {
            // AppKit places the skipped masks after the echoed input. In the
            // editor they are part of the preceding grapheme.
            let start = at - units;
            let raw_end = start + raw.encode_utf16().count();
            if range.location() >= start && range.end() <= raw_end {
                let relative = Utf16TextRange::new(units, 0)?.to_text_range(raw)?;
                return Ok((span.start() + relative.start(), true));
            }
            let end = raw_end + prefix.graphemes(true).count();
            if range.location() < end && (range.location() >= start || range.end() < end) {
                return Err(invalid);
            }
        }
        for (offset, _) in prefix.grapheme_indices(true) {
            if units == 0 {
                return Ok((from + offset, false));
            }
            units -= 1;
        }
        let width = raw.encode_utf16().count();
        if units < width {
            let relative = Utf16TextRange::new(units, 0)?.to_text_range(raw)?;
            return Ok((span.start() + relative.start(), false));
        }
        units -= width;
        from = span.end();
    }
    text[from..]
        .grapheme_indices(true)
        .map(|(at, _)| from + at)
        .chain([text.len()])
        .nth(units)
        .map(|byte| (byte, false))
        .ok_or(invalid)
}

impl NativeTextRanges {
    fn caret_crossed_join(&self, text: &str, at: usize) -> bool {
        let Some(previous) = self.spans.iter().rev().find(|s| s.range.end() <= at) else {
            return false;
        };
        let end = previous.range.end();
        if end == at {
            return previous.after_join;
        }
        text.get(..at)
            .and_then(|prefix| prefix.grapheme_indices(true).next_back())
            .is_some_and(|(start, _)| start < end)
    }

    // Adjacent value ranges may still have a joined mask between them in AppKit.
    // Coalesce only when the ranges touch in both coordinate systems.
    fn replace(&mut self, target: TextRange, bytes: usize, mut after_join: bool) {
        let first = self.spans.partition_point(|span| {
            let end = span.range.end();
            end < target.start() || (end == target.start() && span.after_join && !after_join)
        });
        if let Some(left) = self.spans.get(first)
            && left.range.start() <= target.start()
        {
            after_join = left.after_join;
        }
        let last = self.spans.partition_point(|span| {
            let start = span.range.start();
            start < target.end() || (start == target.end() && (!after_join || span.after_join))
        });
        let mut start = target.start();
        let mut end = start + bytes;
        if first < last {
            start = start.min(self.spans[first].range.start());
            end += self.spans[last - 1]
                .range
                .end()
                .saturating_sub(target.end());
            self.spans.drain(first..last);
        }
        for span in &mut self.spans[first..] {
            span.range = TextRange::ordered(
                span.range.start() - target.len() + bytes,
                span.range.end() - target.len() + bytes,
            );
        }
        // A deletion can join the neighbouring graphemes, but their masks
        // remain separate in AppKit until the next snapshot.
        self.spans.insert(
            first,
            NativeTextSpan {
                range: TextRange::ordered(start, end),
                after_join,
            },
        );
    }
}

impl Input {
    pub(super) fn native_text_input_snapshot(
        &self,
        focused: ElementId,
    ) -> Option<TextInputSnapshot> {
        (self.id.get() == focused).then(|| {
            let mut snapshot = if self.input_type == InputType::Password {
                let display = self.display_text();
                let selection = self.state_selection();
                let anchor = self
                    .display_offset_for_value_offset(selection.anchor())
                    .unwrap_or(display.len());
                let head = self
                    .display_offset_for_value_offset(selection.head())
                    .unwrap_or(display.len());
                let composition = self
                    .state
                    .composition_range
                    .and_then(|range| self.display_range_for_value_range(range));
                let mut snapshot =
                    TextInputSnapshot::new(display, TextSelection::new(anchor, head), composition)
                        .with_caret_bounds(self.caret_bounds);
                snapshot.mask = PASSWORD_MASK.chars().next();
                snapshot
            } else {
                TextInputSnapshot::new(
                    self.state.value.clone(),
                    self.state_selection(),
                    self.state.composition_range,
                )
                .with_caret_bounds(self.caret_bounds)
                .with_geometry(self.native_text_input_geometry())
            };
            snapshot.rollback = self.editor.composition_rollback(snapshot.mask.is_some());
            snapshot.with_editable(self.can_edit())
        })
    }

    pub(super) fn native_text_input_geometry(&self) -> Option<TextInputGeometry> {
        if self.input_type == InputType::Password {
            return None;
        }
        let layout = self.current_text_layout()?;
        let display_head = self.display_offset_for_value_offset(self.state_selection().head())?;
        let caret = match self
            .visual_caret
            .filter(|caret| caret.offset() == display_head)
        {
            Some(caret) => layout.caret_geometry_for_visual_caret(caret).ok()?,
            None => layout.caret_for_offset(display_head).ok()?,
        };
        let bounds = self.caret_bounds?;
        Some(
            TextInputGeometry::new(
                layout.clone(),
                Point::new(bounds.x() - caret.position.x, bounds.y() - caret.position.y),
            )
            .with_visual_caret(self.visual_caret),
        )
    }

    // Keep native display coordinates outside public command values. A wrapper
    // can reconstruct an equivalent range and forward it with the same context.
    pub(super) fn apply_native_text_input_command(
        &mut self,
        cx: &EventContext,
        mut command: TextInputCommand,
    ) -> Result<TextEditOutcome, TextEditError> {
        let (raw, receipt) = match cx.native_text {
            None | Some((_, Some(NativeTextCoordinates::Value))) => {
                return self.apply_text_input_command(command);
            }
            Some((original, Some(NativeTextCoordinates::Masked { raw, accepted, .. }))) => {
                (raw.filter(|_| *original == command), Some(accepted))
            }
            _ if self.input_type == InputType::Password => (None, None),
            _ => return self.apply_text_input_command(command),
        };
        let owner = self.id.get();
        let mut target = self
            .state
            .composition_range
            .unwrap_or_else(|| self.state_selection().normalized_range());
        // An echoed caret after a joined grapheme follows the editor's
        // adjusted position. Otherwise an explicit position still applies
        // when a rejected edit or cancellation rolled the selection back.
        let mut after_join = target.is_empty()
            && receipt.is_some_and(|slot| {
                let batch = slot.borrow();
                batch.owner == Some(owner)
                    && batch.caret_crossed_join(&self.state.value, target.start())
            });
        if let Some(replacement_range) = raw
            && (!after_join || replacement_range.length() != 0)
        {
            command = match command {
                TextInputCommand::InsertText(text) => TextInputCommand::InsertTextReplacing {
                    text,
                    replacement_range,
                },
                TextInputCommand::BeginComposition(text) => {
                    TextInputCommand::BeginCompositionReplacing {
                        text,
                        replacement_range,
                    }
                }
                command => command,
            };
        }
        if let TextInputCommand::InsertTextReplacing {
            replacement_range, ..
        }
        | TextInputCommand::BeginCompositionReplacing {
            replacement_range, ..
        }
        | TextInputCommand::UpdateCompositionReplacing {
            replacement_range, ..
        }
        | TextInputCommand::CommitCompositionReplacing {
            replacement_range, ..
        } = &mut command
        {
            let pending = receipt.map(|slot| slot.borrow());
            // Until any edit succeeds, the callback still addresses the
            // original masks. A rejected candidate cannot change their width.
            let accepted = pending
                .as_ref()
                .filter(|p| p.owner.is_none_or(|id| id == owner));
            let (range, spans) = match (raw, accepted) {
                (Some(native), Some(p)) => (native, p.spans.as_slice()),
                _ => (*replacement_range, &[][..]),
            };
            let offset = |at| masked_value_offset(&self.state.value, spans, range, at);
            let (start, joined) = offset(range.location())?;
            after_join = joined;
            target = TextRange::new(start, offset(range.end())?.0)?;
            *replacement_range = Utf16TextRange::from_text_range(&self.state.value, target)?;
        }
        // The post-edit caret can skip a newly joined grapheme. Keep the actual
        // replacement point instead, and only advance it on successful edits.
        let bytes = match &command {
            TextInputCommand::InsertText(text)
            | TextInputCommand::InsertTextReplacing { text, .. }
            | TextInputCommand::CommitComposition(text)
            | TextInputCommand::CommitCompositionReplacing { text, .. }
            | TextInputCommand::BeginComposition(text)
            | TextInputCommand::BeginCompositionReplacing { text, .. }
            | TextInputCommand::UpdateComposition(text)
            | TextInputCommand::UpdateCompositionReplacing { text, .. } => Some(text.len()),
            _ => None,
        };
        let begin = matches!(
            command,
            TextInputCommand::BeginComposition(_)
                | TextInputCommand::BeginCompositionReplacing { .. }
        );
        let cancel = matches!(command, TextInputCommand::CancelComposition);
        let outcome = self.apply_text_input_command(command)?;
        if outcome.changed
            && let Some(receipt) = receipt
        {
            let mut pending = receipt.borrow_mut();
            if pending.owner != Some(owner) {
                *pending = NativeTextRanges {
                    owner: Some(owner),
                    ..Default::default()
                };
            }
            if cancel {
                pending.spans = pending.before_mark.take().unwrap_or_default();
            } else if let Some(bytes) = bytes {
                if begin {
                    pending.before_mark = Some(pending.spans.clone());
                }
                pending.replace(target, bytes, after_join);
            }
            if self.state.composition_range.is_none() {
                pending.before_mark = None;
            }
        }
        Ok(outcome)
    }
}
