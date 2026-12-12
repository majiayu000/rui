use super::{TextEditBuffer, TextRange, TextSelection};
use crate::core::geometry::Point;
use std::time::{Duration, Instant};

const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(500);
const MULTI_CLICK_DISTANCE_SQ: f32 = 25.0; // 5.0 logical px radius

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SelectionGranularity {
    Character,
    Word,
    Line,
    All,
}

#[derive(Debug, Clone, Copy)]
struct LastClick {
    at: Instant,
    position: Point,
    count: u32,
}

/// Shared pointer-selection tracker for editable text controls (`Input` and
/// `TextArea`): tracks multi-click counts (double-click word, triple-click
/// line/all) and active drag granularity across pointer Move/Up and rebuilds.
#[derive(Debug, Clone, Default)]
pub(crate) struct PointerSelectionState {
    dragging: bool,
    granularity: Option<SelectionGranularity>,
    anchor_range: Option<TextRange>,
    last_click: Option<LastClick>,
}

impl PointerSelectionState {
    pub(crate) fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub(crate) fn end_drag(&mut self) {
        self.dragging = false;
        self.granularity = None;
        self.anchor_range = None;
    }

    /// Reconcile transient click/drag state across view rebuilds.
    pub(crate) fn reconcile_from(&mut self, previous: &Self) {
        self.dragging = previous.dragging;
        self.granularity = previous.granularity;
        self.anchor_range = previous.anchor_range;
        self.last_click = previous.last_click;
    }

    /// Register a primary pointer down at `position` resolving to `offset` in
    /// `buffer`. Returns the resulting [`TextSelection`] and whether the click
    /// was a multi-click (so callers know whether to keep a visual caret).
    pub(crate) fn begin_pointer_down(
        &mut self,
        buffer: &TextEditBuffer,
        offset: usize,
        position: Point,
        shift: bool,
        multiline: bool,
        mask_word_boundaries: bool,
    ) -> (TextSelection, bool) {
        let now = Instant::now();
        let count = if shift {
            1
        } else {
            self.next_click_count(now, position)
        };
        self.last_click = Some(LastClick {
            at: now,
            position,
            count,
        });

        let (granularity, anchor_range, selection) = if shift {
            let existing_anchor = buffer.selection().anchor();
            (
                SelectionGranularity::Character,
                TextRange::ordered(existing_anchor, existing_anchor),
                TextSelection::new(existing_anchor, offset),
            )
        } else {
            match count {
                1 => (
                    SelectionGranularity::Character,
                    TextRange::ordered(offset, offset),
                    TextSelection::collapsed(offset),
                ),
                2 => {
                    if mask_word_boundaries {
                        let range = TextRange::ordered(0, buffer.text().len());
                        (
                            SelectionGranularity::All,
                            range,
                            TextSelection::new(range.start(), range.end()),
                        )
                    } else {
                        let range = buffer
                            .word_range_at(offset)
                            .unwrap_or_else(|_| TextRange::ordered(offset, offset));
                        (
                            SelectionGranularity::Word,
                            range,
                            TextSelection::new(range.start(), range.end()),
                        )
                    }
                }
                _ => {
                    let (granularity, range) = if multiline {
                        (
                            SelectionGranularity::Line,
                            buffer
                                .line_range_at(offset)
                                .unwrap_or_else(|_| TextRange::ordered(offset, offset)),
                        )
                    } else {
                        (
                            SelectionGranularity::All,
                            TextRange::ordered(0, buffer.text().len()),
                        )
                    };
                    (
                        granularity,
                        range,
                        TextSelection::new(range.start(), range.end()),
                    )
                }
            }
        };

        self.dragging = true;
        self.granularity = Some(granularity);
        self.anchor_range = Some(anchor_range);
        (selection, count > 1)
    }

    /// Compute the extended [`TextSelection`] while dragging to `offset`.
    pub(crate) fn extend_drag(
        &mut self,
        buffer: &TextEditBuffer,
        offset: usize,
    ) -> Option<TextSelection> {
        if !self.dragging {
            return None;
        }
        let granularity = self.granularity?;
        let anchor_range = self.anchor_range?;
        let selection = match granularity {
            SelectionGranularity::Character => TextSelection::new(anchor_range.start(), offset),
            SelectionGranularity::Word => {
                let target = buffer
                    .word_range_at(offset)
                    .unwrap_or_else(|_| TextRange::ordered(offset, offset));
                if target.start() < anchor_range.start() {
                    TextSelection::new(anchor_range.end(), target.start())
                } else {
                    TextSelection::new(anchor_range.start(), target.end())
                }
            }
            SelectionGranularity::Line => {
                let target = buffer
                    .line_range_at(offset)
                    .unwrap_or_else(|_| TextRange::ordered(offset, offset));
                if target.start() < anchor_range.start() {
                    TextSelection::new(anchor_range.end(), target.start())
                } else {
                    TextSelection::new(anchor_range.start(), target.end())
                }
            }
            SelectionGranularity::All => TextSelection::new(0, buffer.text().len()),
        };
        if TextRange::ordered(selection.anchor(), selection.head()) != anchor_range {
            // Once a gesture drags past its initial anchor, it is no longer a
            // stationary click and must not chain into a double/triple click.
            self.last_click = None;
        }
        Some(selection)
    }

    fn next_click_count(&self, now: Instant, position: Point) -> u32 {
        let Some(prev) = self.last_click else {
            return 1;
        };
        let dx = position.x - prev.position.x;
        let dy = position.y - prev.position.y;
        let within_time = now.saturating_duration_since(prev.at) <= MULTI_CLICK_INTERVAL;
        let within_distance = dx * dx + dy * dy <= MULTI_CLICK_DISTANCE_SQ;
        if within_time && within_distance {
            (prev.count % 3) + 1
        } else {
            1
        }
    }
}
