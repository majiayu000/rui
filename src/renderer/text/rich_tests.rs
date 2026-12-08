use super::*;

fn style(len: usize, font_size: f32, font_weight: u16) -> RichSpan {
    RichSpan {
        len,
        font_size,
        font_weight,
        font_family: None,
        line_height: 1.4,
    }
}

/// Each line's text, put back together from its pieces.
fn texts(content: &str, wrapped: &RichWrapped) -> Vec<String> {
    wrapped
        .lines
        .iter()
        .map(|line| {
            line.pieces
                .iter()
                .map(|piece| match &piece.text {
                    RichPieceText::Content(bytes) => &content[bytes.clone()],
                    RichPieceText::Ellipsis => ELLIPSIS,
                })
                .collect()
        })
        .collect()
}

fn width_of(cache: &mut TextMeasureCache, content: &str, size: f32, weight: u16) -> f32 {
    cache
        .measure_single_line(TextRequest::new(content, size, weight, None, 1.4))
        .expect("measure")
        .advance_width
}

#[test]
fn one_span_wraps_like_plain_text() {
    let mut cache = TextMeasureCache::new();
    let content = "The quick brown fox jumps over the lazy dog,\nthen 中文换行 again.";
    let spans = [style(content.len(), 14.0, 400)];
    for width in [0.0, 40.0, 90.0, 133.5, 200.0, 400.0, f32::INFINITY] {
        let rich = cache.wrap_rich(content, &spans, width, None).expect("rich");
        let plain = cache
            .wrap(TextRequest::new(content, 14.0, 400, None, 1.4), width, None)
            .expect("plain");
        let plain_lines: Vec<String> = plain
            .lines
            .iter()
            .map(|line| line.content.to_string())
            .collect();
        assert_eq!(texts(content, &rich), plain_lines, "width {width}");
        assert_eq!(rich.size.width, plain.size.width, "width {width}");
        assert!(
            (rich.size.height - plain.size.height).abs() < 1e-2,
            "width {width}"
        );
    }
}

#[test]
fn a_word_split_across_spans_stays_whole() {
    let mut cache = TextMeasureCache::new();
    let content = "hello world";
    let spans = [style(3, 14.0, 700), style(8, 14.0, 400)];
    let hello = width_of(&mut cache, "hel", 14.0, 700) + width_of(&mut cache, "lo", 14.0, 400);
    let world = width_of(&mut cache, "world", 14.0, 400);
    let wrapped = cache
        .wrap_rich(content, &spans, hello.max(world) + 2.0, None)
        .expect("rich");

    assert_eq!(texts(content, &wrapped), ["hello", "world"]);
    let first = &wrapped.lines[0].pieces;
    assert_eq!(first.len(), 2);
    assert_eq!((first[0].span, first[1].span), (0, 1));
    assert_eq!(first[0].x, 0.0);
    assert!((first[1].x - first[0].width).abs() < 1e-3);
    assert_eq!(wrapped.lines[1].pieces[0].x, 0.0);
}

#[test]
fn mixed_sizes_share_a_baseline_and_the_tallest_sets_the_line() {
    let mut cache = TextMeasureCache::new();
    let content = "small BIG small";
    let spans = [
        style(6, 14.0, 400),
        style(3, 28.0, 400),
        style(6, 14.0, 400),
    ];
    let wrapped = cache
        .wrap_rich(content, &spans, f32::INFINITY, None)
        .expect("rich");
    let line = &wrapped.lines[0];

    assert_eq!(line.pieces.len(), 3);
    assert_eq!(line.height, 28.0 * 1.4);
    assert_eq!(line.pieces[1].top, 0.0, "the tallest span starts the line");
    let baselines: Vec<f32> = line
        .pieces
        .iter()
        .map(|piece| piece.top + cache.own_baseline(&spans[piece.span], 0).0)
        .collect();
    assert!(
        baselines
            .windows(2)
            .all(|pair| (pair[0] - pair[1]).abs() < 1e-3),
        "{baselines:?}"
    );
    assert_eq!(wrapped.size.height, line.height);
}

#[test]
fn max_lines_ends_in_an_ellipsis_that_fits() {
    let mut cache = TextMeasureCache::new();
    // Too long for two lines at these widths in any system font: Windows'
    // fonts fit "one" to "ten" in two lines at one of them.
    let content = "one two three four five six seven eight nine ten \
                   eleven twelve thirteen fourteen fifteen sixteen";
    let spans = [style(8, 14.0, 700), style(content.len() - 8, 14.0, 400)];
    for width in [60.0, 80.0, 120.5] {
        let wrapped = cache
            .wrap_rich(content, &spans, width, Some(2))
            .expect("rich");
        assert_eq!(wrapped.lines.len(), 2, "width {width}");
        let last = wrapped.lines[1].pieces.last().expect("pieces");
        assert_eq!(last.text, RichPieceText::Ellipsis);
        assert!(wrapped.lines[1].width <= width.ceil(), "width {width}");
    }
}

#[test]
fn a_kept_result_answers_every_width_in_its_range_without_shaping() {
    let mut cache = TextMeasureCache::new();
    let content = "Rich text keeps its wraps across frames like plain text does.";
    let spans = [style(10, 14.0, 700), style(content.len() - 10, 18.0, 400)];
    let mut reference = TextMeasureCache::new();
    cache.wrap_rich(content, &spans, 100.0, None).expect("rich");
    let shapes = cache.stats().shapes;
    for step in 0..400 {
        let width = 100.0 + step as f32 * 0.5;
        let kept = cache
            .wrap_rich(content, &spans, width, Some(3))
            .expect("rich");
        reference.rich_wraps.clear();
        let fresh = reference
            .wrap_rich(content, &spans, width, Some(3))
            .expect("rich");
        assert_eq!(kept, fresh, "width {width}");
    }
    let after = cache.stats();
    assert!(after.wrap_hits > after.wrap_misses, "{after:?}");
    assert!(
        after.shapes - shapes <= after.wrap_misses * 3,
        "only ellipsis and piece measurements shape again: {after:?}"
    );
}

#[test]
fn spans_that_do_not_tile_the_content_are_an_error() {
    let mut cache = TextMeasureCache::new();
    let short = cache.wrap_rich("abc", &[style(2, 14.0, 400)], 100.0, None);
    assert!(matches!(short, Err(TextError::InvalidSpans(_))));
    let split = cache.wrap_rich(
        "é",
        &[style(1, 14.0, 400), style(1, 14.0, 400)],
        100.0,
        None,
    );
    assert!(matches!(split, Err(TextError::InvalidSpans(_))));
    let empty = cache.wrap_rich("", &[], 100.0, None).expect("empty");
    assert!(empty.lines.is_empty());
}
