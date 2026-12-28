use super::*;
use crate::renderer::text::BaseDirection;

#[test]
fn atlas_packs_glyphs_into_one_page_without_overlap() {
    let mut atlas = GlyphAtlas::new(64, usize::MAX);
    let slots = (0..20)
        .map(|_| atlas.allocate(10, 12).expect("allocate"))
        .collect::<Vec<_>>();

    assert_eq!(atlas.page_count(), 1);
    for (index, a) in slots.iter().enumerate() {
        assert!(a.rect.x + a.rect.width <= 64 && a.rect.y + a.rect.height <= 64);
        for b in &slots[index + 1..] {
            let apart = a.rect.x + a.rect.width + ATLAS_PADDING <= b.rect.x
                || b.rect.x + b.rect.width + ATLAS_PADDING <= a.rect.x
                || a.rect.y + a.rect.height + ATLAS_PADDING <= b.rect.y
                || b.rect.y + b.rect.height + ATLAS_PADDING <= a.rect.y;
            assert!(apart, "{a:?} and {b:?} overlap");
        }
    }
}

#[test]
fn atlas_adds_a_page_when_full_and_sizes_oversized_glyphs_to_fit() {
    let mut atlas = GlyphAtlas::new(32, usize::MAX);
    for _ in 0..4 {
        assert_eq!(atlas.allocate(15, 15).expect("allocate").page, 0);
    }
    assert_eq!(atlas.allocate(15, 15).expect("allocate").page, 1);

    let big = atlas.allocate(100, 40).expect("allocate");
    assert_eq!(big.page, 2);
    assert_eq!(atlas.page_extent(2), Some((101, 41)));
}

#[test]
fn atlas_reports_pressure_instead_of_dropping_a_glyph() {
    let mut atlas = GlyphAtlas::new(32, 32 * 32);
    for _ in 0..4 {
        atlas.allocate(15, 15).expect("allocate");
    }
    let err = atlas
        .allocate(15, 15)
        .expect_err("second page is over budget");
    assert!(err.is_pressure());
    assert_eq!(atlas.page_count(), 1);
}

fn request(content: &str) -> TextRequest<'_> {
    TextRequest::new(content, 14.0, 400, None, 1.2)
}

#[test]
fn shaped_text_and_glyphs_are_reused_across_frames() {
    let mut cache = TextGlyphCache::new();
    let draw_frame = |cache: &mut TextGlyphCache| {
        cache.begin_frame();
        let shaped = cache
            .shape(request("Hello atlas"))
            .expect("shape")
            .expect("ink");
        for glyph in &shaped.glyphs {
            cache.glyph(glyph, 28.0, 1).expect("glyph");
        }
        shaped
    };

    let first = draw_frame(&mut cache);
    let uploads = cache.take_uploads();
    assert!(!uploads.is_empty());
    let rasterized = cache.resource_stats().cache_misses;
    assert_eq!(cache.shape_misses(), 1);

    let second = draw_frame(&mut cache);
    assert!(Arc::ptr_eq(&first, &second), "shaping is kept");
    assert_eq!(cache.shape_misses(), 1);
    assert_eq!(cache.resource_stats().cache_misses, rasterized);
    assert!(
        cache.take_uploads().is_empty(),
        "nothing is rasterized again"
    );
    assert!(
        uploads
            .iter()
            .all(|upload| upload.pixels.iter().any(|&p| p > 0))
    );
}

#[test]
fn glyph_variants_are_rasterized_separately() {
    let mut cache = TextGlyphCache::new();
    let shaped = cache.shape(request("l")).expect("shape").expect("ink");
    let glyph = shaped.glyphs[0];
    let a = cache.glyph(&glyph, 28.0, 0).expect("glyph").expect("ink");
    let b = cache.glyph(&glyph, 28.0, 2).expect("glyph").expect("ink");
    let c = cache.glyph(&glyph, 14.0, 0).expect("glyph").expect("ink");
    assert_ne!(a.slot, b.slot);
    assert_ne!(a.slot, c.slot);
    assert!(
        c.slot.rect.height < a.slot.rect.height,
        "device size is honoured"
    );
    assert_eq!(cache.glyph(&glyph, 28.0, 0).expect("glyph"), Some(a));
}

#[test]
fn strings_drawn_last_frame_survive_shape_eviction() {
    let mut cache = TextGlyphCache::new();
    cache.begin_frame();
    for index in 0..=MAX_RETAINED_SHAPES as u64 {
        let entry = ShapedEntry {
            content: format!("old {index}"),
            font_size: 14.0,
            font_weight: 400,
            font_family: None,
            line_height: 1.2,
            direction: BaseDirection::Auto,
            font_features: Vec::new(),
            text: None,
            last_used: cache.frame,
        };
        cache.shapes.insert(index, entry);
    }
    cache.begin_frame();
    let kept = cache.shape(request("kept")).expect("shape");
    let misses = cache.shape_misses();

    cache.begin_frame();
    cache.begin_frame();
    assert!(cache.shapes.len() <= MAX_RETAINED_SHAPES);
    let again = cache.shape(request("kept")).expect("shape");
    assert_eq!(
        cache.shape_misses(),
        misses,
        "string from the last frame is kept"
    );
    assert_eq!(kept, again);
}

#[test]
fn long_strings_that_change_each_frame_are_bounded_by_their_glyphs() {
    let mut cache = TextGlyphCache::new();
    let long = "glyphs ".repeat(80);
    let mut previous = None;
    for frame in 0..400 {
        cache.begin_frame();
        let content = format!("{long}{frame}");
        let shaped = cache.shape(request(&content)).expect("shape");
        if let Some(last) = previous.replace(content) {
            let misses = cache.shape_misses();
            cache.shape(request(&last)).expect("shape");
            assert_eq!(cache.shape_misses(), misses, "last frame's string is kept");
        }
        assert!(shaped.is_some());
    }
    assert!(cache.shapes.len() < 400, "old strings were dropped");
    assert!(cache.shape_glyphs <= MAX_RETAINED_SHAPE_GLYPHS + 2 * 600);
    let counted: usize = cache.shapes.values().map(ShapedEntry::glyphs).sum();
    assert_eq!(cache.shape_glyphs, counted);
}

/// A cache over an atlas of `pages` pages of 32 x 32, each holding four
/// 15 x 15 sprites.
fn small_cache(pages: usize) -> TextGlyphCache {
    TextGlyphCache::with_measurer(
        TextMeasureCache::new(),
        GlyphAtlas::new(32, pages * 32 * 32),
        usize::MAX,
    )
}

fn sprite(cache: &mut TextGlyphCache) -> Result<(AtlasSlot, u64), RendererResourceError> {
    cache.place_sprite(15, 15, CoverageMask::Pixels(vec![255; 15 * 15]))
}

#[test]
fn coverage_masks_are_built_as_the_backend_takes_each_upload() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut cache = small_cache(1);
    cache.begin_frame();
    let rendered = Arc::new(AtomicUsize::new(0));
    let slots = [11, 22].map(|value| {
        let rendered = Arc::clone(&rendered);
        let mask = CoverageMask::Deferred(Box::new(move || {
            rendered.fetch_add(1, Ordering::Relaxed);
            vec![value; 15 * 15]
        }));
        cache.place_sprite(15, 15, mask).unwrap().0
    });
    let mut uploads = cache.coverage_uploads();
    assert!(!cache.has_uploads());
    assert_eq!(rendered.load(Ordering::Relaxed), 0);
    for (index, slot) in slots.into_iter().enumerate() {
        let upload = uploads.next().unwrap();
        assert_eq!(rendered.load(Ordering::Relaxed), index + 1);
        assert_eq!(upload.slot, slot);
        assert_eq!(upload.pixels, vec![[11, 22][index]; 15 * 15]);
    }
    assert!(uploads.next().is_none());
}

#[test]
fn evicting_a_page_discards_its_pending_masks_without_rasterizing() {
    let mut cache = small_cache(1);
    cache.begin_frame();
    for _ in 0..4 {
        let mask = CoverageMask::Deferred(Box::new(|| panic!("stale mask")));
        cache.place_sprite(15, 15, mask).expect("room");
    }
    cache.begin_frame();
    cache.set_completed_frame(cache.frame() - 1);
    let (slot, _) = sprite(&mut cache).expect("reuse the page");
    let uploads = cache.take_uploads();
    assert_eq!(uploads.len(), 1);
    assert_eq!(uploads[0].slot, slot);
    assert_eq!(uploads[0].pixels, vec![255; 15 * 15]);
}

#[test]
fn pages_unfinished_frames_drew_from_are_kept_until_they_finish() {
    let mut cache = small_cache(1);
    cache.begin_frame();
    let first = sprite(&mut cache).expect("room");
    for _ in 0..3 {
        sprite(&mut cache).expect("room");
    }
    cache.take_cleared_pages();
    assert!(cache.use_sprite(first.0, first.1));

    // The next frame needs room while the GPU may still sample the page.
    cache.begin_frame();
    let err = sprite(&mut cache).expect_err("the only page is in flight");
    assert!(err.is_pressure());

    // Once that frame is done, its page is emptied and reused.
    cache.begin_frame();
    cache.set_completed_frame(cache.frame() - 1);
    let reused = sprite(&mut cache).expect("an idle page");
    assert_eq!(reused.0.page, 0);
    assert_ne!(reused.1, first.1, "the page's generation moved");
    assert_eq!(cache.take_cleared_pages(), [0]);
    assert!(!cache.use_sprite(first.0, first.1), "the old slot is gone");
    assert!(cache.use_sprite(reused.0, reused.1));
}

#[test]
fn a_sprite_placed_before_the_fonts_change_is_gone_from_the_emptied_atlas() {
    let mut cache = TextGlyphCache::new();
    cache.begin_frame();
    let first = sprite(&mut cache).expect("room");
    assert!(cache.use_sprite(first.0, first.1));
    let epoch = cache.epoch();

    // The fonts change: the next text shaped empties the atlas, and its glyphs
    // go into a new page where the sprite's page was.
    cache.fonts_changed();
    cache.begin_frame();
    let shaped = cache.shape(request("Hello")).expect("shape").expect("ink");
    for glyph in &shaped.glyphs {
        cache.glyph(glyph, 28.0, 0).expect("glyph");
    }
    assert_ne!(cache.epoch(), epoch, "the atlas was emptied");
    assert_eq!(cache.atlas().page_count(), 1);
    assert!(!cache.use_sprite(first.0, first.1), "the old slot is gone");

    let again = sprite(&mut cache).expect("room");
    assert_eq!(again.0.page, first.0.page);
    assert!(cache.use_sprite(again.0, again.1));
}

#[test]
fn the_frame_being_drawn_never_loses_a_page() {
    let mut cache = small_cache(1);
    cache.begin_frame();
    cache.begin_frame();
    cache.set_completed_frame(cache.frame() - 1);
    for _ in 0..4 {
        sprite(&mut cache).expect("room");
    }
    let err = sprite(&mut cache).expect_err("the page holds this frame's sprites");
    assert!(err.is_pressure());
    assert!(cache.take_cleared_pages().is_empty());
}

#[test]
fn glyphs_on_an_evicted_page_are_rasterized_again() {
    let mut cache = TextGlyphCache::with_measurer(
        TextMeasureCache::new(),
        GlyphAtlas::new(64, 64 * 64),
        usize::MAX,
    );
    let shaped = cache.shape(request("ab")).expect("shape").expect("ink");
    // One frame draws the glyph and fills the rest of the only page.
    cache.begin_frame();
    let a = cache
        .glyph(&shaped.glyphs[0], 28.0, 0)
        .expect("glyph")
        .expect("ink");
    while cache.place(false, 15, 15).is_ok() {}
    cache.take_uploads();
    cache.take_cleared_pages();

    // Once it is done, the next frame's sprite empties the page.
    cache.begin_frame();
    cache.set_completed_frame(cache.frame() - 1);
    sprite(&mut cache).expect("an idle page");
    assert_eq!(cache.take_cleared_pages(), [0]);
    assert_eq!(
        cache.resource_stats().evicted_entries,
        1,
        "the glyph was evicted"
    );

    cache.take_uploads();
    let again = cache
        .glyph(&shaped.glyphs[0], 28.0, 0)
        .expect("glyph")
        .expect("ink");
    assert_eq!((again.left, again.top), (a.left, a.top));
    assert_eq!(cache.take_uploads().len(), 1, "rasterized again");
}

#[test]
fn past_the_soft_page_count_idle_pages_are_reused_before_growing() {
    let mut cache = small_cache(usize::MAX / (32 * 32));
    cache.begin_frame();
    for _ in 0..SOFT_ATLAS_PAGES * 4 {
        sprite(&mut cache).expect("room");
    }
    assert_eq!(cache.atlas().page_count(), SOFT_ATLAS_PAGES);
    cache.take_cleared_pages();

    // The next frame reuses every idle page before adding one.
    cache.begin_frame();
    cache.set_completed_frame(cache.frame() - 1);
    for _ in 0..SOFT_ATLAS_PAGES * 4 {
        sprite(&mut cache).expect("an idle page");
    }
    assert_eq!(cache.atlas().page_count(), SOFT_ATLAS_PAGES, "no new page");
    assert_eq!(cache.take_cleared_pages().len(), SOFT_ATLAS_PAGES);
    // With none idle, the atlas grows.
    sprite(&mut cache).expect("a new page");
    assert_eq!(cache.atlas().page_count(), SOFT_ATLAS_PAGES + 1);
}

#[test]
fn bitmap_emoji_become_color_glyphs() {
    let mut cache = TextGlyphCache::new();
    let Some(shaped) = cache.shape(request("\u{1F600}")).expect("shape") else {
        return;
    };
    let glyph = shaped.glyphs[0];
    let family = &cache.measurer.fonts[glyph.font_index as usize].family;
    if !family.contains("Emoji") {
        // No color emoji font on this machine.
        return;
    }
    let emoji = cache
        .glyph(&glyph, 28.0, 2)
        .expect("glyph")
        .expect("an emoji has pixels");
    assert!(emoji.color, "{emoji:?}");
    let size = (emoji.slot.rect.width, emoji.slot.rect.height);
    // A fallback face is drawn at an em of the requested 28 px; its square
    // images match its advance.
    assert!(
        (size.1 as f32 - 28.0).abs() <= 1.0,
        "{size:?} for a 28 px em"
    );
    let advance = cache.measurer.fonts[glyph.font_index as usize]
        .glyph_advance(glyph.glyph_id, 28.0 * glyph.font_scale);
    assert!(
        (size.0 as f32 - advance).abs() <= 1.0 && size.0 == size.1,
        "{size:?} against an advance of {advance}"
    );
    assert!(emoji.top < 0, "drawn above the baseline: {emoji:?}");
    let uploads = cache.take_color_uploads();
    assert_eq!(uploads.len(), 1);
    let pixels = &uploads[0].pixels;
    assert_eq!(pixels.len() as u32, size.0 * size.1 * 4);
    // Not gray: an emoji has color.
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[3] > 200 && p[0].abs_diff(p[2]) > 60)
    );
    assert!(
        cache.take_uploads().is_empty(),
        "nothing in the coverage atlas"
    );
    for phase in 0..SUBPIXEL_VARIANTS {
        assert_eq!(
            cache.glyph(&glyph, 28.0, phase).expect("glyph"),
            Some(emoji)
        );
    }
    assert!(cache.take_color_uploads().is_empty());
    let small = cache.glyph(&glyph, 14.0, 2).expect("glyph").expect("ink");
    assert_ne!(small.slot, emoji.slot);

    // A color page must not make outline variants share their coverage.
    let letter = cache
        .shape(request("l"))
        .expect("shape")
        .expect("ink")
        .glyphs[0];
    let a = cache.glyph(&letter, 28.0, 0).expect("glyph").expect("ink");
    let b = cache.glyph(&letter, 28.0, 2).expect("glyph").expect("ink");
    assert_ne!(a.slot, b.slot);
}

#[test]
fn glyph_limit_is_a_pressure_error() {
    let mut cache =
        TextGlyphCache::with_measurer(TextMeasureCache::new(), GlyphAtlas::new(64, usize::MAX), 1);
    let shaped = cache.shape(request("ab")).expect("shape").expect("ink");
    cache
        .glyph(&shaped.glyphs[0], 14.0, 0)
        .expect("first glyph fits");
    let err = cache
        .glyph(&shaped.glyphs[1], 14.0, 0)
        .expect_err("second glyph is over the limit");
    assert!(matches!(err, TextError::Resource(err) if err.is_pressure()));
}

#[test]
fn placed_sprites_are_reused_until_their_page_is_evicted() {
    let mut cache = TextGlyphCache::with_measurer(
        TextMeasureCache::new(),
        GlyphAtlas::new(64, 64 * 64),
        usize::MAX,
    );
    let shaped = cache.shape(request("ab")).expect("shape").expect("ink");
    cache.begin_frame();
    let first = cache
        .sprites(&shaped, 3.0, 28.0, 2.0)
        .expect("sprites")
        .to_vec();
    assert_eq!(first.len(), 2);
    let misses = cache.resource_stats().cache_misses;

    cache.begin_frame();
    let again = cache.sprites(&shaped, 3.0, 28.0, 2.0).expect("sprites");
    assert_eq!(again, first);
    assert_eq!(
        cache.resource_stats().cache_misses,
        misses,
        "no glyph rasterized"
    );
    let moved = cache.sprites(&shaped, 4.0, 28.0, 2.0).expect("sprites");
    assert_eq!(moved[0].x, first[0].x + 1.0, "placed again at the new x");

    // Fill the page, then let a later frame empty it.
    while cache.place(false, 15, 15).is_ok() {}
    cache.take_uploads();
    cache.take_cleared_pages();
    cache.begin_frame();
    cache.set_completed_frame(cache.frame() - 1);
    sprite(&mut cache).expect("an idle page");
    assert_eq!(cache.take_cleared_pages(), [0]);

    cache.take_uploads();
    let after = cache.sprites(&shaped, 3.0, 28.0, 2.0).expect("sprites");
    assert_eq!(after.len(), 2);
    assert_eq!(cache.take_uploads().len(), 2, "rasterized again");
}

#[test]
fn a_shape_trim_recycles_only_discarded_placement_storage() {
    let mut cache = TextGlyphCache::new();
    if !cache.measurer.has_fonts() {
        return;
    }
    cache.begin_frame();
    let kept = cache.shape(request("12")).unwrap().unwrap();
    let live = cache.sprites(&kept, 0.0, 28.0, 2.0).unwrap().as_ptr();
    let old = cache.shape(request("34")).unwrap().unwrap();
    let spare = cache.sprites(&old, 0.0, 28.0, 2.0).unwrap().as_ptr();
    let old_glyphs = old.glyphs.as_ptr();
    drop(old);

    cache.begin_frame();
    cache.trim_shapes(0, 0);
    assert_eq!(cache.spare_placements.len(), 1);
    assert_eq!(cache.spare_placements[0].0.as_ptr(), spare);
    assert_eq!(cache.spare_placements[0].1.as_ptr(), old_glyphs);
    assert_eq!(cache.sprites(&kept, 0.0, 28.0, 2.0).unwrap().as_ptr(), live);

    let fresh = cache.shape(request("56")).unwrap().unwrap();
    assert_eq!(fresh.glyphs.as_ptr(), old_glyphs);
    let later = cache.shape(request("789")).unwrap().unwrap();
    let sprites = cache.sprites(&fresh, 1.25, 21.0, 1.5).unwrap();
    assert_eq!(sprites.as_ptr(), spare);
    let reused = sprites.to_vec();
    cache.placed.remove(&(Arc::as_ptr(&fresh) as usize));
    assert_eq!(cache.sprites(&fresh, 1.25, 21.0, 1.5).unwrap(), reused);
    assert_eq!(cache.sprites(&later, 0.0, 28.0, 2.0).unwrap().len(), 3);
}

#[test]
fn a_weak_reference_prevents_reclaiming_the_glyphs() {
    let mut cache = TextGlyphCache::new();
    if !cache.measurer.has_fonts() {
        return;
    }
    cache.begin_frame();
    let old = cache.shape(request("12")).unwrap().unwrap();
    let weak = Arc::downgrade(&old);
    let spare = cache.sprites(&old, 0.0, 28.0, 2.0).unwrap().as_ptr();
    drop(old);

    cache.begin_frame();
    cache.trim_shapes(0, 0);
    assert!(weak.upgrade().is_none());
    assert_eq!(cache.spare_placements[0].1.capacity(), 0);
    let fresh = cache.shape(request("34")).unwrap().unwrap();
    assert_eq!(
        cache.sprites(&fresh, 0.0, 28.0, 2.0).unwrap().as_ptr(),
        spare
    );
}

#[test]
fn spare_placement_storage_is_bounded_and_released_when_idle() {
    let mut cache = TextGlyphCache::new();
    if !cache.measurer.has_fonts() {
        return;
    }
    cache.begin_frame();
    for content in ["a", "b", "c"] {
        let text = cache.shape(request(content)).unwrap().unwrap();
        cache.sprites(&text, 0.0, 28.0, 2.0).unwrap();
    }
    // Model a single placement that would consume the entire reuse budget.
    let oversized = &mut cache.placed.values_mut().next().unwrap().sprites;
    oversized.reserve_exact(MAX_RETAINED_SHAPE_GLYPHS / 4 + 1);
    cache.begin_frame();
    cache.trim_shapes(0, 0);
    assert_eq!(cache.spare_placements.len(), 2);
    let different = cache.shape(request("12")).unwrap().unwrap();
    assert_eq!(cache.spare_placements.last().unwrap().1.capacity(), 1);
    assert_eq!(cache.sprites(&different, 0.0, 28.0, 2.0).unwrap().len(), 2);
    assert_eq!(cache.spare_placements.len(), 1);
    cache.begin_frame();
    assert!(cache.spare_placements.is_empty());
}

#[test]
fn a_sprite_only_page_cannot_free_a_glyph_entry() {
    let mut cache =
        TextGlyphCache::with_measurer(TextMeasureCache::new(), GlyphAtlas::new(32, 2 * 32 * 32), 1);
    let letters = cache.shape(request("ab")).unwrap().unwrap();
    cache.begin_frame();
    for _ in 0..4 {
        sprite(&mut cache).unwrap();
    }
    cache.begin_frame();
    let a = cache.glyph(&letters.glyphs[0], 14., 0).unwrap().unwrap();
    assert_eq!(a.slot.page, 1);
    cache.begin_frame();
    cache.set_completed_frame(1);
    let b = cache.glyph(&letters.glyphs[1], 14., 0);
    assert_eq!(cache.resource_stats().live_entries, 1, "{b:?}");
    assert!(matches!(b, Err(TextError::Resource(err)) if err.is_pressure()));
    cache.set_completed_frame(2);
    cache.glyph(&letters.glyphs[1], 14., 0).unwrap().unwrap();
    assert_eq!(cache.resource_stats().live_entries, 1);
    assert_eq!(cache.take_cleared_pages(), [1]);
}

/// Insert a one-pixel raster without requiring the host to have a color font.
fn insert_pixel(cache: &mut TextGlyphCache, color: bool) -> Result<(), TextError> {
    let key = GlyphKey {
        font_index: u32::from(color),
        glyph_id: 1,
        size_bits: 14_f32.to_bits(),
        subpixel: 0,
    };
    let pixels = vec![255; if color { 4 } else { 1 }];
    cache.insert_glyph(key, color, 0, 0, 1, 1, pixels)?;
    Ok(())
}

#[test]
fn either_atlas_can_release_a_completed_glyph() {
    for first in [false, true] {
        let mut cache = TextGlyphCache::with_limits(1, usize::MAX);
        cache.begin_frame();
        insert_pixel(&mut cache, first).unwrap();
        cache.begin_frame();
        let err = insert_pixel(&mut cache, !first).unwrap_err();
        assert!(matches!(err, TextError::Resource(err) if err.is_pressure()));
        cache.set_completed_frame(1);
        insert_pixel(&mut cache, !first).unwrap();
        assert_eq!(cache.resource_stats().live_entries, 1);
        assert_eq!(cache.resource_stats().evicted_entries, 1);
        assert_eq!(cache.take_cleared_color_pages() == [0], first);
        assert_eq!(cache.take_cleared_pages() == [0], !first);
    }
}

#[test]
fn coverage_and_color_pages_share_one_byte_budget() {
    let page = (ATLAS_PAGE_SIZE as usize).pow(2);
    for first in [false, true] {
        for budget in [4 * page, 5 * page] {
            let mut cache = TextGlyphCache::with_limits(2, budget);
            cache.begin_frame();
            insert_pixel(&mut cache, first).unwrap();
            let next = insert_pixel(&mut cache, !first);
            let stats = cache.resource_stats();
            if budget == 5 * page {
                next.unwrap();
                assert_eq!(stats.live_bytes, budget);
                assert_eq!(stats.live_entries, 2);
            } else {
                let active = if first { 4 * page } else { page };
                assert_eq!(stats.live_bytes, active);
                assert_eq!(stats.live_entries, 1);
                assert_eq!(stats.pressure_events, 1);
                assert_eq!(
                    next,
                    Err(TextError::Resource(
                        RendererResourceError::ResourcePressure {
                            kind: RendererResourceKind::Glyph,
                            requested_bytes: 5 * page - active,
                            max_bytes: budget,
                            active_bytes: active,
                        }
                    ))
                );
            }
        }
    }
}

#[test]
fn a_space_neither_exceeds_the_limit_nor_blocks_a_letter() {
    for text in ["a ", " a"] {
        let mut cache = TextGlyphCache::with_limits(1, usize::MAX);
        cache.begin_frame();
        let shaped = cache.shape(request(text)).unwrap().unwrap();
        let sprites = cache.sprites(&shaped, 0., 28., 1.).unwrap();
        assert_eq!(sprites.len(), 1);
        assert_eq!(cache.resource_stats().live_entries, 1);
    }
}
