//! Display order of bidirectional text (UAX #9).
//!
//! Text is kept, edited and shaped in logical order. Each piece shaped on its
//! own has one embedding level, and the pieces of a line are placed in the
//! order rule L2 gives their levels; a piece at an odd level is shaped right to
//! left. Lines that need no directional resolution skip this work.

use crate::renderer::text::TextRequest;
use crate::renderer::text_face_size::face_size;
use crate::renderer::text_glyph_box::InkBounds;
use crate::renderer::text_shaping::{ClusterDraft, GlyphDraft, ShapedRun, TextShapingFont};
use glam::Vec2;
use unicode_bidi::{BidiClass, BidiInfo, Direction, Level, bidi_class, get_base_direction};

/// The base direction of the paragraph a piece of text belongs to (UAX #9
/// rules P2 and P3).
///
/// A line wrapped out of a paragraph is laid out at its paragraph's level, not
/// at a level found from the line's own first strong character.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum BaseDirection {
    /// From the text's own first strong character; left to right without one.
    #[default]
    Auto,
    LeftToRight,
    RightToLeft,
}

impl BaseDirection {
    /// `Auto` resolved for `text` as a paragraph of its own.
    pub fn resolve(self, text: &str) -> Self {
        match self {
            Self::Auto if needs_bidi(text) && get_base_direction(text) == Direction::Rtl => {
                Self::RightToLeft
            }
            Self::Auto => Self::LeftToRight,
            resolved => resolved,
        }
    }

    fn level(self) -> Option<Level> {
        match self {
            Self::Auto => None,
            Self::LeftToRight => Some(Level::ltr()),
            Self::RightToLeft => Some(Level::rtl()),
        }
    }
}

/// Digits in right-to-left scripts also need resolved levels: their script's
/// direction alone would shape them backwards, even in a left-to-right line.
fn needs_bidi(text: &str) -> bool {
    // Nothing below U+0590 is right to left or starts a right-to-left run.
    !text.is_ascii()
        && text.chars().any(|ch| {
            ch >= '\u{590}'
                && matches!(
                    bidi_class(ch),
                    BidiClass::R
                        | BidiClass::AL
                        | BidiClass::RLE
                        | BidiClass::RLO
                        | BidiClass::RLI
                        | BidiClass::AN
                        | BidiClass::EN
                )
        })
}

/// The resolved level of each byte of `text` laid out as one line (rule L1
/// applied) at the paragraph level `base` gives, or `None` when every level
/// would be left to right.
pub(crate) fn line_levels(text: &str, base: BaseDirection) -> Option<Vec<Level>> {
    if base != BaseDirection::RightToLeft && !needs_bidi(text) {
        return None;
    }
    let bidi = BidiInfo::new(text, base.level());
    let mut levels = bidi.levels.clone();
    for paragraph in &bidi.paragraphs {
        let range = paragraph.range.clone();
        levels[range.clone()]
            .copy_from_slice(&bidi.reordered_levels(paragraph, range.clone())[range]);
    }
    Some(levels)
}

/// Indices of pieces at `levels`, left to right on screen (rule L2).
pub(crate) fn visual_order(levels: &[u8]) -> Vec<usize> {
    let levels: Vec<Level> = levels
        .iter()
        .map(|&level| Level::new(level).expect("levels come from unicode-bidi"))
        .collect();
    BidiInfo::reorder_visual(&levels)
}

/// Move `runs`, shaped one after another in logical order, to their places
/// left to right on screen, with their clusters and glyphs.
pub(crate) fn place_visually(
    runs: &mut [ShapedRun],
    clusters: &mut [ClusterDraft],
    glyphs: &mut [GlyphDraft],
) {
    let levels: Vec<u8> = runs.iter().map(|run| run.bidi_level).collect();
    let mut x = 0.0;
    for index in visual_order(&levels) {
        let run = &mut runs[index];
        let shift = x - run.x_offset;
        for cluster in &mut clusters[run.clusters.clone()] {
            cluster.x_offset += shift;
        }
        for glyph in &mut glyphs[run.glyphs.clone()] {
            glyph.x_offset += shift;
        }
        run.x_offset = x;
        x += run.advance_width;
    }
}

/// The ink of `glyphs` where they are now, as shaping measures it.
pub(crate) fn ink_of(
    fonts: &[TextShapingFont],
    primary_index: usize,
    request: TextRequest<'_>,
    glyphs: &[GlyphDraft],
) -> InkBounds {
    let baseline = fonts[primary_index]
        .ascent_descent(face_size(fonts, primary_index, request.font_size))
        .0;
    let mut ink = InkBounds::empty();
    for glyph in glyphs {
        let font = &fonts[glyph.font_index];
        let size = face_size(fonts, glyph.font_index, request.font_size);
        let position = Vec2::new(glyph.x_offset, baseline + glyph.y_offset);
        if let Some(bounds) = font.pixel_bounds(glyph.glyph_id, size, position) {
            ink.include(bounds);
        }
    }
    ink
}

#[cfg(test)]
#[test]
fn arabic_script_digits_follow_unicode_display_order() {
    use crate::renderer::text::TextMeasureCache;

    let mut cache = TextMeasureCache::new();
    for text in ["Order ١٢٣", "١٢٣", "۱۲۳", "١٢ ٣٤", "مرحبا ١٢٣", "Order 123"]
    {
        let plan = cache
            .shape_single_line(TextRequest::new(text, 20.0, 400, None, 1.2))
            .expect("shape digits");
        let mut clusters: Vec<_> = plan.clusters().iter().collect();
        clusters.sort_by(|a, b| a.x_offset.total_cmp(&b.x_offset));
        let actual: String = clusters.iter().map(|c| c.text.as_str()).collect();
        let bidi = BidiInfo::new(text, None);
        let expected = bidi.reorder_line(&bidi.paragraphs[0], 0..text.len());
        assert_eq!(actual, expected, "display order for {text:?}");
    }
}
