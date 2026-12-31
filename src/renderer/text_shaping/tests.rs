use super::*;

fn fixture_font() -> TextShapingFont {
    let bytes = include_bytes!("../../../tests/fonts/JetBrainsMono-subset.ttf");
    TextShapingFont::new("JetBrains Mono", 0, Arc::new(FontBytes::Static(bytes)))
        .expect("fixture face")
}

#[test]
fn ordinary_lines_reuse_drafts_and_an_oversized_line_releases_them() {
    let fonts = [fixture_font()];
    let mut scratch = ShapingScratch::default();
    let content = "x".repeat(MAX_RETAINED_SHAPING_ITEMS + 1);
    let request = |n| TextRequest::new(&content[..n], 16.0, 400, None, 1.2);

    let first = shape_parts(&fonts, 0, request(32), &mut scratch);
    let buffers = (first.clusters.as_ptr(), first.glyphs.as_ptr());
    let second = shape_parts(&fonts, 0, request(1), &mut scratch);
    assert_eq!((second.clusters.len(), second.glyphs.len()), (1, 1));
    assert_eq!((second.clusters.as_ptr(), second.glyphs.as_ptr()), buffers);

    let long = shape_parts(&fonts, 0, request(content.len()), &mut scratch);
    assert_eq!(long.clusters.len(), content.len());
    assert_eq!(long.glyphs.len(), content.len());
    assert_eq!(scratch.clusters.capacity(), 0);
    assert_eq!(scratch.glyphs.capacity(), 0);
}

#[test]
fn a_ligature_splits_only_its_own_positioned_advance() {
    let font = fixture_font();
    let request = TextRequest::new("0000", 16.0, 400, None, 1.2);
    let glyph = |byte_start, byte_end, x_offset, advance_width| GlyphDraft {
        byte_start,
        byte_end,
        glyph_id: 0,
        x_offset,
        y_offset: 0.0,
        advance_width,
        font_index: 0,
    };

    // The middle two zeros share a glyph. The first glyph advances by 9,
    // but the next glyph starts 8 pixels later, so the shared range gets 12.
    for rtl in [false, true] {
        let (left, right) = if rtl { (3, 0) } else { (0, 3) };
        let mut glyphs = vec![
            glyph(left, left + 1, 5.0, 9.0),
            glyph(1, 3, 13.0, 11.0),
            glyph(right, right + 1, 25.0, 10.0),
        ];
        for mark in [false, true] {
            // A second glyph at the ligature's start makes the glyph and
            // grapheme counts equal without giving each grapheme a glyph.
            if mark {
                glyphs.insert(2, glyph(1, 3, 15.0, 0.0));
            }
            let mut clusters = Vec::new();
            build_cluster_drafts(0, request, &mut clusters);
            let width = distribute_cluster_advances(
                &font,
                16.0,
                &mut clusters,
                rtl,
                5.0,
                &glyphs,
                request.content,
            );
            assert_eq!(width, 30.0);
            if rtl {
                clusters.reverse();
            }
            let positions: Vec<_> = clusters
                .iter()
                .map(|c| (c.x_offset, c.advance_width))
                .collect();
            assert_eq!(
                positions,
                [(5.0, 8.0), (13.0, 6.0), (19.0, 6.0), (25.0, 10.0)]
            );
        }
    }
}
