//! Wrapping one paragraph whose runs have different styles.
//!
//! Each run is shaped in its own font and size, and the clusters of all runs are
//! broken into lines together, so a word split across two runs stays whole and a
//! line breaks between runs like anywhere else. Results are kept by width range
//! exactly like single-style wraps.

use super::hash::FastHasher;
use super::lru::FrameLru;
use super::wrap::{
    BreakCluster, BreakParagraph, ELLIPSIS, KEPT_RESULTS, LineSpan, WidthRange, WrapResult,
    break_paragraph,
};
use super::{
    BaseDirection, MAX_RETAINED_METRIC_BYTES, MAX_RETAINED_METRICS, RETAINED_METRIC_BYTES_TARGET,
    RETAINED_METRICS_TARGET, TextError, TextMeasureCache, TextRequest, str_eq_fast,
};
use crate::core::geometry::Size;
use crate::renderer::text_bidi::{line_levels, visual_order};
use crate::renderer::text_face_size::face_size;
use rusttype::Scale;
use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::Arc;

/// The style of `len` bytes of a rich paragraph, as far as shaping cares.
#[derive(Debug, Clone, PartialEq)]
pub struct RichSpan {
    pub len: usize,
    pub font_size: f32,
    pub font_weight: u16,
    /// Shared, so the spans of one paragraph do not each copy it.
    pub font_family: Option<Arc<str>>,
    pub line_height: f32,
}

impl RichSpan {
    fn request<'a>(&'a self, content: &'a str) -> TextRequest<'a> {
        TextRequest::new(
            content,
            self.font_size,
            self.font_weight,
            self.font_family.as_deref(),
            self.line_height,
        )
    }

    fn hash(&self, hasher: &mut FastHasher) {
        self.len.hash(hasher);
        self.font_size.to_bits().hash(hasher);
        self.font_weight.hash(hasher);
        self.font_family.hash(hasher);
        self.line_height.to_bits().hash(hasher);
    }
}

/// What a piece of a line draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RichPieceText {
    /// These bytes of the paragraph.
    Content(Range<usize>),
    /// An ellipsis ending a cut off paragraph.
    Ellipsis,
}

/// Consecutive clusters of one line in one span.
#[derive(Debug, Clone, PartialEq)]
pub struct RichPiece {
    /// Index of the span the piece is styled by.
    pub span: usize,
    pub text: RichPieceText,
    /// Pen position from the start of the line.
    pub x: f32,
    /// Ink left edge relative to the pen, which is where a text primitive puts
    /// its bounds' left edge.
    pub ink_x: f32,
    pub width: f32,
    /// Top of the piece's own line box below the top of the line; every piece's
    /// box puts its baseline on the line's baseline.
    pub top: f32,
    /// Height of the piece's own line box: its font size times its line height.
    pub height: f32,
    /// Baseline below the top of the piece's own line box, where a text
    /// primitive of that box draws it.
    pub baseline: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RichLine {
    pub pieces: Vec<RichPiece>,
    pub width: f32,
    pub height: f32,
}

/// A rich paragraph broken into lines.
#[derive(Debug, Clone, PartialEq)]
pub struct RichWrapped {
    pub lines: Vec<RichLine>,
    /// Widest line by the height of all lines.
    pub size: Size,
}

#[derive(Debug, Clone, PartialEq)]
struct RichKey {
    content: Arc<str>,
    spans: Vec<RichSpan>,
    max_lines: Option<usize>,
}

/// A `\n`-separated paragraph's clusters, each with the span it came from.
struct RichParagraph {
    /// Byte offset of the paragraph in the content.
    offset: usize,
    layout: BreakParagraph,
    spans: Vec<usize>,
    /// Each cluster's embedding level, when any is right to left.
    levels: Option<Vec<u8>>,
}

struct RichEntry {
    paragraphs: Vec<RichParagraph>,
    results: Vec<WrapResult<RichWrapped>>,
}

pub(super) struct RichCache {
    entries: FrameLru<RichKey, RichEntry>,
}

impl RichCache {
    pub(super) fn new() -> Self {
        Self {
            entries: FrameLru::new(
                RETAINED_METRICS_TARGET,
                RETAINED_METRIC_BYTES_TARGET,
                MAX_RETAINED_METRICS,
                MAX_RETAINED_METRIC_BYTES,
            ),
        }
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(super) fn begin_frame(&mut self) {
        self.entries.begin_frame();
    }
}

/// Where a line's baseline sits and how tall it is, from its pieces' styles.
struct LineBox {
    baseline: f32,
    height: f32,
}

impl TextMeasureCache {
    /// Break `content`, styled by `spans` in order, into lines no wider than
    /// `max_width`, as [`Self::wrap`] does for one style. The spans' lengths must
    /// add up to the content's and fall on character boundaries.
    pub fn wrap_rich(
        &mut self,
        content: &str,
        spans: &[RichSpan],
        max_width: f32,
        max_lines: Option<usize>,
    ) -> Result<Arc<RichWrapped>, TextError> {
        self.with_rich(content, None, spans, max_width, max_lines, None, Arc::clone)
    }

    /// The size [`Self::wrap_rich`] would report.
    pub fn wrapped_rich_size(
        &mut self,
        content: &str,
        spans: &[RichSpan],
        max_width: f32,
        max_lines: Option<usize>,
    ) -> Result<Size, TextError> {
        self.with_rich(content, None, spans, max_width, max_lines, None, |wrapped| {
            wrapped.size
        })
    }

    pub(crate) fn wrap_rich_cached(
        &mut self,
        content: &Arc<str>,
        spans: &[RichSpan],
        max_width: f32,
        max_lines: Option<usize>,
        cache: &Cell<Option<u64>>,
    ) -> Result<Arc<RichWrapped>, TextError> {
        self.with_rich(
            content,
            Some(content),
            spans,
            max_width,
            max_lines,
            Some(cache),
            Arc::clone,
        )
    }

    pub(crate) fn wrapped_rich_size_cached(
        &mut self,
        content: &Arc<str>,
        spans: &[RichSpan],
        max_width: f32,
        max_lines: Option<usize>,
        cache: &Cell<Option<u64>>,
    ) -> Result<Size, TextError> {
        self.with_rich(
            content,
            Some(content),
            spans,
            max_width,
            max_lines,
            Some(cache),
            |wrapped| wrapped.size,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn with_rich<R>(
        &mut self,
        content: &str,
        shared_content: Option<&Arc<str>>,
        spans: &[RichSpan],
        max_width: f32,
        max_lines: Option<usize>,
        cached_hash: Option<&Cell<Option<u64>>>,
        read: impl FnOnce(&Arc<RichWrapped>) -> R,
    ) -> Result<R, TextError> {
        let hash = if let Some(slot) = cached_hash
            && let Some(hash) = slot.get()
        {
            // Already validated when the cached hash was computed.
            hash
        } else {
            validate_spans(content, spans)?;
            if content.is_empty() {
                return Ok(read(&Arc::new(RichWrapped {
                    lines: Vec::new(),
                    size: Size::ZERO,
                })));
            }
            let mut hasher = FastHasher::default();
            content.hash(&mut hasher);
            spans.iter().for_each(|span| span.hash(&mut hasher));
            max_lines.hash(&mut hasher);
            let hash = hasher.finish();
            if let Some(slot) = cached_hash {
                slot.set(Some(hash));
            }
            hash
        };
        if content.is_empty() {
            return Ok(read(&Arc::new(RichWrapped {
                lines: Vec::new(),
                size: Size::ZERO,
            })));
        }
        let matches = |key: &RichKey| {
            key.max_lines == max_lines && str_eq_fast(&key.content, content) && key.spans == spans
        };

        if let Some(entry) = self.rich_wraps.entries.get_mut(hash, matches)
            && let Some(index) = entry
                .results
                .iter()
                .position(|result| result.holds(max_width))
        {
            self.stats.wrap_hits += 1;
            entry.results[..=index].rotate_right(1);
            return Ok(read(&entry.results[0].wrapped));
        }

        self.stats.wrap_misses += 1;
        let primaries = spans
            .iter()
            .map(|span| self.primary_font_index(span.font_family.as_deref(), span.font_weight))
            .collect::<Result<Vec<_>, _>>()?;
        let (key, mut entry) = match self.rich_wraps.entries.remove_entry(hash, matches) {
            Some((key, entry)) => (key, entry),
            None => (
                RichKey {
                    content: match shared_content {
                        Some(shared) => Arc::clone(shared),
                        None => Arc::from(content),
                    },
                    spans: spans.to_vec(),
                    max_lines,
                },
                RichEntry {
                    paragraphs: self.shape_rich(content, spans, &primaries),
                    results: Vec::new(),
                },
            ),
        };
        let result = self.wrap_rich_uncached(
            content,
            spans,
            &primaries,
            &entry.paragraphs,
            max_width,
            max_lines,
        );
        let value = read(&result.wrapped);
        entry.results.truncate(KEPT_RESULTS - 1);
        entry.results.insert(0, result);
        let bytes = content.len()
            + entry
                .paragraphs
                .iter()
                .map(|paragraph| {
                    paragraph.layout.retained_bytes() + paragraph.spans.len() * size_of::<usize>()
                })
                .sum::<usize>()
            + entry
                .results
                .iter()
                .flat_map(|result| &result.wrapped.lines)
                .map(|line| size_of::<RichLine>() + line.pieces.len() * size_of::<RichPiece>())
                .sum::<usize>();
        self.rich_wraps.entries.insert(hash, key, entry, bytes);
        Ok(value)
    }

    /// Shape each span's part of each paragraph in the span's own style.
    fn shape_rich(
        &mut self,
        content: &str,
        spans: &[RichSpan],
        primaries: &[usize],
    ) -> Vec<RichParagraph> {
        let mut paragraphs = Vec::new();
        let mut offset = 0;
        for paragraph in content.split('\n') {
            let end = offset + paragraph.len();
            let mut clusters = Vec::new();
            let mut cluster_spans = Vec::new();
            let mut span_start = 0;
            for (index, span) in spans.iter().enumerate() {
                let span_end = span_start + span.len;
                let (from, to) = (span_start.max(offset), span_end.min(end));
                span_start = span_end;
                if from >= to {
                    continue;
                }
                let parts = self.shape_counted(span.request(&content[from..to]), primaries[index]);
                for cluster in &parts.clusters {
                    let mut cluster = BreakCluster::from(cluster);
                    cluster.byte_start += from - offset;
                    cluster.byte_end += from - offset;
                    clusters.push(cluster);
                    cluster_spans.push(index);
                }
            }
            let levels = line_levels(&content[offset..end], BaseDirection::Auto).map(|levels| {
                clusters
                    .iter()
                    .map(|cluster| levels[cluster.byte_start].number())
                    .collect()
            });
            paragraphs.push(RichParagraph {
                offset,
                layout: BreakParagraph::new(clusters, &content[offset..end]),
                spans: cluster_spans,
                levels,
            });
            offset = end + 1;
        }
        paragraphs
    }

    fn wrap_rich_uncached(
        &mut self,
        content: &str,
        spans: &[RichSpan],
        primaries: &[usize],
        paragraphs: &[RichParagraph],
        max_width: f32,
        max_lines: Option<usize>,
    ) -> WrapResult<RichWrapped> {
        let line_limit = max_lines.unwrap_or(usize::MAX);
        let mut fits = WidthRange::ANY;
        let mut line_spans = Vec::new();
        for (index, paragraph) in paragraphs.iter().enumerate() {
            if line_spans.len() > line_limit {
                break;
            }
            break_paragraph(
                index,
                &paragraph.layout,
                max_width,
                &mut fits,
                &mut line_spans,
            );
        }
        let truncated = line_spans.len() > line_limit;
        line_spans.truncate(line_limit);

        let last = line_spans.len().saturating_sub(1);
        let mut ellipsis = None;
        let mut lines = Vec::with_capacity(line_spans.len());
        for (index, line) in line_spans.iter().enumerate() {
            let paragraph = &paragraphs[line.paragraph];
            let (first, mut end) = cluster_range(paragraph, line);
            let mut trailing = None;
            if truncated && index == last {
                let cut = self.cut_for_ellipsis(spans, primaries, paragraph, first, end, max_width);
                end = cut.end;
                trailing = Some((cut.span, cut.ellipsis_width));
                ellipsis = Some((cut.room, cut.ellipsis_width));
            }
            lines.push(self.rich_line(
                content, spans, primaries, paragraph, line, first, end, trailing,
            ));
        }

        let width = lines.iter().map(|line| line.width).fold(0.0, f32::max);
        let height = lines.iter().map(|line| line.height).sum();
        WrapResult {
            fits,
            ellipsis,
            wrapped: Arc::new(RichWrapped {
                lines,
                size: Size::new(width, height),
            }),
        }
    }

    /// Where the last kept line is cut so an ellipsis in the style of its last
    /// cluster still fits.
    fn cut_for_ellipsis(
        &mut self,
        spans: &[RichSpan],
        primaries: &[usize],
        paragraph: &RichParagraph,
        first: usize,
        end: usize,
        max_width: f32,
    ) -> EllipsisCut {
        let span = paragraph
            .spans
            .get(end.saturating_sub(1).max(first))
            .copied()
            .unwrap_or_else(|| span_at(spans, paragraph.offset));
        let ellipsis_width = self
            .measure_prepared(spans[span].request(ELLIPSIS), primaries[span])
            .size
            .width;
        let room = max_width - ellipsis_width;
        let mut room_range = WidthRange::ANY;
        let mut cut = first;
        for cluster in first..end {
            if room_range.split(paragraph.layout.width(first, cluster + 1), room) {
                break;
            }
            cut = cluster + 1;
        }
        while cut > first
            && paragraph.layout.clusters[cut - 1].script
                == crate::renderer::text_shaping::TextScript::Whitespace
        {
            cut -= 1;
        }
        EllipsisCut {
            end: cut,
            span,
            ellipsis_width,
            room: room_range,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rich_line(
        &mut self,
        content: &str,
        spans: &[RichSpan],
        primaries: &[usize],
        paragraph: &RichParagraph,
        line: &LineSpan,
        first: usize,
        end: usize,
        ellipsis: Option<(usize, f32)>,
    ) -> RichLine {
        let layout = &paragraph.layout;
        let level = |cluster: usize| {
            paragraph
                .levels
                .as_ref()
                .map_or(0, |levels| levels[cluster])
        };
        let mut pieces = Vec::new();
        let mut piece_levels = Vec::new();
        let mut start = first;
        while start < end {
            let span = paragraph.spans[start];
            // A piece is one style at one embedding level.
            let stop = (start..end)
                .find(|&cluster| paragraph.spans[cluster] != span || level(cluster) != level(start))
                .unwrap_or(end);
            if paragraph.levels.is_some() {
                piece_levels.push(level(start));
            }
            let bytes = paragraph.offset + layout.clusters[start].byte_start
                ..paragraph.offset + layout.clusters[stop - 1].byte_end;
            let ink_x = self
                .measure_prepared(
                    spans[span].request(&content[bytes.clone()]),
                    primaries[span],
                )
                .ink_bounds
                .x();
            pieces.push(RichPiece {
                span,
                text: RichPieceText::Content(bytes),
                x: layout.width(first, start),
                ink_x,
                width: layout.width(start, stop),
                top: 0.0,
                height: 0.0,
                baseline: 0.0,
            });
            start = stop;
        }
        if paragraph.levels.is_some() {
            let mut x = 0.0;
            for index in visual_order(&piece_levels) {
                pieces[index].x = x;
                x += pieces[index].width;
            }
        }
        let mut width = layout.width(first, end);
        if let Some((span, ellipsis_width)) = ellipsis {
            let ink_x = self
                .measure_prepared(spans[span].request(ELLIPSIS), primaries[span])
                .ink_bounds
                .x();
            pieces.push(RichPiece {
                span,
                text: RichPieceText::Ellipsis,
                x: width,
                ink_x,
                width: ellipsis_width,
                top: 0.0,
                height: 0.0,
                baseline: 0.0,
            });
            width += ellipsis_width;
        }

        // An empty line is as tall as the style its position is in.
        let styles: Vec<usize> = if pieces.is_empty() {
            vec![span_at(spans, paragraph.offset + line.start)]
        } else {
            pieces.iter().map(|piece| piece.span).collect()
        };
        let line_box = self.line_box(spans, primaries, &styles);
        for piece in &mut pieces {
            let (own_baseline, own_height) =
                self.own_baseline(&spans[piece.span], primaries[piece.span]);
            piece.top = line_box.baseline - own_baseline;
            piece.height = own_height;
            piece.baseline = own_baseline;
        }
        RichLine {
            pieces,
            width: width.ceil(),
            height: line_box.height,
        }
    }

    /// A style's baseline below the top of its own line box, as a text
    /// primitive places it, and that box's height.
    fn own_baseline(&self, span: &RichSpan, primary: usize) -> (f32, f32) {
        let v_metrics = self.fonts[primary]
            .font()
            .v_metrics(Scale::uniform(face_size(
                &self.fonts,
                primary,
                span.font_size,
            )));
        let height = span.font_size * span.line_height;
        let font_height = v_metrics.ascent - v_metrics.descent;
        ((height - font_height) * 0.5 + v_metrics.ascent, height)
    }

    fn line_box(&self, spans: &[RichSpan], primaries: &[usize], styles: &[usize]) -> LineBox {
        let boxes: Vec<(f32, f32)> = styles
            .iter()
            .map(|&span| self.own_baseline(&spans[span], primaries[span]))
            .collect();
        let baseline = boxes
            .iter()
            .map(|&(baseline, _)| baseline)
            .fold(0.0, f32::max);
        let height = boxes
            .iter()
            .map(|&(own, height)| baseline - own + height)
            .fold(0.0, f32::max);
        LineBox { baseline, height }
    }
}

struct EllipsisCut {
    end: usize,
    span: usize,
    ellipsis_width: f32,
    room: WidthRange,
}

/// Clusters of `paragraph` inside `line`: the first, and one past the last.
fn cluster_range(paragraph: &RichParagraph, line: &LineSpan) -> (usize, usize) {
    let clusters = &paragraph.layout.clusters;
    let first = clusters.partition_point(|cluster| cluster.byte_start < line.start);
    let end = clusters.partition_point(|cluster| cluster.byte_end <= line.end);
    (first, end.max(first))
}

/// The span byte `offset` of the content falls in; the last span past the end.
fn span_at(spans: &[RichSpan], offset: usize) -> usize {
    let mut end = 0;
    for (index, span) in spans.iter().enumerate() {
        end += span.len;
        if offset < end {
            return index;
        }
    }
    spans.len().saturating_sub(1)
}

fn validate_spans(content: &str, spans: &[RichSpan]) -> Result<(), TextError> {
    let mut end = 0;
    for span in spans {
        if span.font_size <= 0.0 || span.line_height <= 0.0 {
            return Err(TextError::InvalidSpans(format!(
                "span at byte {end} has font size {} and line height {}",
                span.font_size, span.line_height
            )));
        }
        end += span.len;
        if !content.is_char_boundary(end.min(content.len())) {
            return Err(TextError::InvalidSpans(format!(
                "span ending at byte {end} splits a character"
            )));
        }
    }
    if end != content.len() || spans.is_empty() && !content.is_empty() {
        return Err(TextError::InvalidSpans(format!(
            "spans cover {end} bytes of {}",
            content.len()
        )));
    }
    Ok(())
}


#[cfg(test)]
#[path = "rich_tests.rs"]
mod tests;
