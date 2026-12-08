//! Loaded font faces and weight matching for text shaping.

use super::*;

/// The bytes of one font file, shared by every face in it.
#[derive(Debug)]
pub(crate) enum FontBytes {
    /// Mapped from disk: only the pages that are read become resident, and they
    /// are clean file pages, not part of the process footprint.
    Mapped(crate::renderer::system_fonts::MappedFile),
    Owned(Vec<u8>),
    /// Bytes an app registered from its binary.
    Static(&'static [u8]),
}

impl FontBytes {
    pub(crate) fn as_slice(&self) -> &[u8] {
        match self {
            Self::Mapped(map) => map.as_slice(),
            Self::Owned(bytes) => bytes,
            Self::Static(bytes) => bytes,
        }
    }
}

/// Faces of `family`, best first for `weight`: upright before italic, then the
/// closest weight, then load order.
pub(crate) fn faces_for_weight(fonts: &[TextShapingFont], family: &str, weight: u16) -> Vec<usize> {
    let mut faces: Vec<usize> = (0..fonts.len())
        .filter(|&index| fonts[index].family.eq_ignore_ascii_case(family))
        .collect();
    faces.sort_by_key(|&index| (fonts[index].italic, fonts[index].weight.abs_diff(weight)));
    faces
}

#[derive(Clone)]
pub(crate) struct TextShapingFont {
    pub family: String,
    pub index: u32,
    /// OS/2 weight class: 400 regular, 700 bold.
    pub(crate) weight: u16,
    pub(crate) italic: bool,
    /// Descent to ascent, in ems: what rusttype's font size measures.
    height_em: f32,
    // Both borrow from `data`. Declared first so they are dropped first, and private
    // so no `Font<'static>`, `Face<'static>` or glyph outlives the bytes it reads.
    font: Font<'static>,
    /// Parsed once: building a face reads the font's layout tables, far more
    /// work than shaping a short string with it.
    pub(super) face: Face<'static>,
    /// Recently used plans, keyed by the buffer properties and feature settings.
    pub(super) plans: Arc<Mutex<VecDeque<CachedPlan>>>,
    boxes: Arc<GlyphBoxes>,
    ascii: AsciiCoverage,
    /// Owns the bytes `font` and `face` read; never read directly.
    #[allow(dead_code)]
    data: Arc<FontBytes>,
}

impl std::fmt::Debug for TextShapingFont {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextShapingFont")
            .field("family", &self.family)
            .field("index", &self.index)
            .finish_non_exhaustive()
    }
}

impl TextShapingFont {
    /// `None` when face `index` of `data` cannot be parsed by both rusttype and
    /// rustybuzz.
    pub(crate) fn new(family: impl Into<String>, index: u32, data: Arc<FontBytes>) -> Option<Self> {
        // SAFETY: the slice points into `data`, whose heap or mapping does not move
        // while the `Arc` lives. The font and face are stored next to that `Arc`,
        // dropped before it, and only handed out with their lifetime shortened to
        // `&self`.
        let bytes: &'static [u8] = unsafe { std::mem::transmute(data.as_slice()) };
        let font = Font::try_from_bytes_and_index(bytes, index)?;
        let face = default_instance_face(bytes, index)?;
        let unscaled = font.v_metrics_unscaled();
        let height_em = (unscaled.ascent - unscaled.descent) / f32::from(font.units_per_em());
        Some(Self {
            family: family.into(),
            index,
            weight: face.weight().to_number(),
            italic: face.is_italic() || face.is_oblique(),
            height_em,
            font,
            face,
            plans: Arc::default(),
            boxes: Arc::default(),
            ascii: AsciiCoverage::default(),
            data,
        })
    }

    pub(crate) fn font(&self) -> &Font<'_> {
        &self.font
    }

    pub(crate) fn height_em(&self) -> f32 {
        self.height_em
    }

    /// The pixel box of glyph `id` at `font_size` drawn at `position`, as
    /// rusttype's `pixel_bounding_box` gives it, without decoding the outline.
    pub(crate) fn pixel_bounds(
        &self,
        id: u16,
        font_size: f32,
        position: rusttype::Point<f32>,
    ) -> Option<rusttype::Rect<i32>> {
        self.boxes
            .pixel_bounds(&self.font, &self.face, id, font_size, position)
    }

    /// The glyph's bitmap from the strike closest above `pixels_per_em`, for
    /// bitmap color fonts such as Apple Color Emoji (`sbix`).
    pub(crate) fn raster_image(
        &self,
        glyph_id: u16,
        pixels_per_em: u16,
    ) -> Option<rustybuzz::ttf_parser::RasterGlyphImage<'_>> {
        self.face
            .glyph_raster_image(rustybuzz::ttf_parser::GlyphId(glyph_id), pixels_per_em)
    }

    pub(super) fn face(&self) -> &Face<'_> {
        &self.face
    }

    pub(crate) fn supports_cluster(&self, cluster: &str) -> bool {
        let face = self.face();
        if let &[byte] = cluster.as_bytes()
            && byte.is_ascii()
        {
            return char::from(byte).is_control() || self.ascii.covers(face, byte);
        }
        cluster
            .chars()
            .all(|ch| ch.is_control() || is_default_ignorable(ch) || face.glyph_index(ch).is_some())
    }
}

