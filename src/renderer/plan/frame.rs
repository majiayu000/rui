//! A frame's draws, planned before any is encoded.
//!
//! Primitives become items: a run of sprite instances (quads, shadows, glyphs,
//! paths) or an image, each with the area it can paint. Sprites of every kind
//! share one pipeline, so a run of them is one draw unless glyphs on another
//! atlas page or an image comes between. When one does, items are drawn
//! by overlap order instead of scene order: everything that overlaps nothing
//! earlier goes first, then what overlaps only those, and so on, and sprites of a
//! level join the open sprite draw. Items of one level never overlap, so any
//! sequence among them paints the same pixels.
//!
//! Simple sprites, glyphs and pixel-aligned plain quads that lie inside their
//! clip, have a smaller fragment function of their own. A draw of them ends
//! where another sprite comes; an open draw of other sprites takes simple ones
//! too, as its fragment function draws every kind, so draws never split more
//! often than they would without it.

use super::order::{OverlapOrder, Rect};

pub(crate) const KIND_QUAD: u32 = 0;
pub(crate) const KIND_SHADOW: u32 = 1;
pub(crate) const KIND_GLYPH: u32 = 2;
pub(crate) const KIND_PATH: u32 = 3;
pub(crate) const KIND_PATH_SPRITE: u32 = 4;
pub(crate) const KIND_COLOR_GLYPH: u32 = 5;
/// Coverage atlas pages a single sprite draw can bind simultaneously.
pub(crate) const MAX_COVERAGE_PAGES: usize = 16;

/// Packed atlas page sampled by a single [`ItemKind::Sprites`] run (4 bytes).
/// High bit distinguishes a color page from a coverage page; `u32::MAX` means none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ItemPage(u32);

impl Default for ItemPage {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl ItemPage {
    pub(crate) const NONE: Self = Self(u32::MAX);
    const COLOR_BIT: u32 = 0x8000_0000;

    #[inline]
    pub(crate) fn coverage(page: u32) -> Self {
        debug_assert!(page < Self::COLOR_BIT);
        Self(page)
    }

    #[inline]
    pub(crate) fn color(page: u32) -> Self {
        debug_assert!(page < Self::COLOR_BIT);
        Self(page | Self::COLOR_BIT)
    }

    #[inline]
    pub(crate) fn coverage_page(self) -> Option<u32> {
        (self.0 != u32::MAX && (self.0 & Self::COLOR_BIT) == 0).then_some(self.0)
    }

    #[inline]
    pub(crate) fn color_page(self) -> Option<u32> {
        (self.0 != u32::MAX && (self.0 & Self::COLOR_BIT) != 0)
            .then_some(self.0 & !Self::COLOR_BIT)
    }

    #[inline]
    pub(crate) fn into_pages(self) -> Pages {
        if self.0 == u32::MAX {
            Pages::default()
        } else if (self.0 & Self::COLOR_BIT) != 0 {
            Pages::color(self.0 & !Self::COLOR_BIT)
        } else {
            Pages::coverage(self.0)
        }
    }
}

/// The atlas pages a sprite draw samples: up to [`MAX_COVERAGE_PAGES`]
/// coverage pages and one color page, each bound to its own texture slot so
/// sprites across those pages share a draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pages {
    pub coverage: [u32; MAX_COVERAGE_PAGES],
    coverage_mask: u32,
    pub coverage_len: u8,
    pub color: Option<u32>,
}

impl Pages {
    #[inline]
    pub(crate) fn coverage(page: u32) -> Self {
        let mut coverage = [0; MAX_COVERAGE_PAGES];
        coverage[0] = page;
        let coverage_mask = if page < 32 { 1u32 << page } else { 0 };
        Self {
            coverage,
            coverage_mask,
            coverage_len: 1,
            color: None,
        }
    }

    #[inline]
    pub(crate) fn color(page: u32) -> Self {
        Self {
            coverage: [0; MAX_COVERAGE_PAGES],
            coverage_mask: 0,
            coverage_len: 0,
            color: Some(page),
        }
    }

    #[inline]
    pub(crate) fn first_coverage(&self) -> Option<u32> {
        (self.coverage_len > 0).then(|| self.coverage[0])
    }

    #[inline]
    pub(crate) fn coverage_pages(&self) -> &[u32] {
        &self.coverage[..self.coverage_len as usize]
    }

    #[inline]
    pub(crate) fn slot_of(&self, page: u32) -> Option<u32> {
        if page < 32 && (self.coverage_mask & (1u32 << page)) == 0 {
            return None;
        }
        let len = self.coverage_len as usize;
        for i in 0..len {
            if self.coverage[i] == page {
                return Some(i as u32);
            }
        }
        None
    }

    /// Whether one draw with at most `max_coverage` coverage texture slots can
    /// take `item_page`.
    #[inline]
    fn fits_page(&self, item_page: ItemPage, max_coverage: u8) -> bool {
        if item_page.0 == ItemPage::NONE.0 {
            return true;
        }
        if (item_page.0 & ItemPage::COLOR_BIT) != 0 {
            let page = item_page.0 & !ItemPage::COLOR_BIT;
            return self.color.is_none() || self.color == Some(page);
        }
        let page = item_page.0;
        if page < 32 {
            (self.coverage_mask & (1u32 << page)) != 0 || self.coverage_len < max_coverage
        } else {
            self.slot_of(page).is_some() || self.coverage_len < max_coverage
        }
    }

    /// Adds `item_page` in place (assuming [`Self::fits_page`] is true) and
    /// returns the coverage texture slot index (`0` for non-coverage items).
    #[inline]
    fn add_page(&mut self, item_page: ItemPage) -> u32 {
        if item_page.0 == ItemPage::NONE.0 {
            return 0;
        }
        if (item_page.0 & ItemPage::COLOR_BIT) != 0 {
            self.color = Some(item_page.0 & !ItemPage::COLOR_BIT);
            return 0;
        }
        let page = item_page.0;
        if let Some(slot) = self.slot_of(page) {
            return slot;
        }
        let idx = self.coverage_len as usize;
        debug_assert!(idx < MAX_COVERAGE_PAGES);
        self.coverage[idx] = page;
        self.coverage_len += 1;
        if page < 32 {
            self.coverage_mask |= 1u32 << page;
        }
        idx as u32
    }

    #[inline]
    fn try_add_page(&mut self, item_page: ItemPage, max_coverage: u8) -> bool {
        if item_page.0 == ItemPage::NONE.0 {
            return true;
        }
        if !self.fits_page(item_page, max_coverage) {
            return false;
        }
        self.add_page(item_page);
        true
    }
}

/// One sprite instance as the shader reads it: `kind << 29 | index` into that
/// kind's buffer, and the clip rectangle to apply.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct SpriteRef {
    pub index: u32,
    pub clip: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ItemKind {
    /// `count` instances of `kind` from `start`, all sampling atlas `pages`;
    /// `simple` when all of them can draw with the simple pipeline.
    Sprites {
        kind: u32,
        start: u32,
        count: u32,
        pages: ItemPage,
        simple: bool,
    },
    /// The renderer's image draw at this index.
    Image(u32),
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Item {
    pub kind: ItemKind,
    pub clip: u32,
    pub rect: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Draw {
    /// Sprite references `start..start + count`, sampling atlas `pages`, with
    /// the simple pipeline when `simple`.
    Sprites {
        pages: Pages,
        start: u32,
        count: u32,
        simple: bool,
    },
    Image(u32),
}

pub(crate) struct FramePlan {
    items: Vec<Item>,
    total_sprites: usize,
    /// Maximum distinct coverage atlas pages one sprite draw can bind.
    max_coverage_pages: u8,
    /// Whether scene order needs more than one draw.
    mixed: bool,
    all_simple: bool,
    all_complex: bool,
    /// Draw in scene order even when mixed: the plain path the tests compare with.
    #[cfg(test)]
    pub scene_order: bool,
    pages: Pages,
    order: OverlapOrder,
    orders: Vec<u32>,
    by_order: Vec<u32>,
    pending: Vec<u32>,
    pub refs: Vec<SpriteRef>,
    pub draws: Vec<Draw>,
}

impl Default for FramePlan {
    fn default() -> Self {
        Self::with_max_coverage_pages(1)
    }
}

impl FramePlan {
    pub(crate) fn with_max_coverage_pages(max_coverage_pages: u8) -> Self {
        Self {
            items: Vec::new(),
            total_sprites: 0,
            max_coverage_pages: max_coverage_pages.clamp(1, MAX_COVERAGE_PAGES as u8),
            mixed: false,
            all_simple: true,
            all_complex: true,
            #[cfg(test)]
            scene_order: false,
            pages: Pages::default(),
            order: OverlapOrder::default(),
            orders: Vec::new(),
            by_order: Vec::new(),
            pending: Vec::new(),
            refs: Vec::new(),
            draws: Vec::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.total_sprites = 0;
        self.mixed = false;
        self.all_simple = true;
        self.all_complex = true;
        self.pages = Pages::default();
        self.refs.clear();
        self.draws.clear();
    }

    /// Adds an item that paints only within `rect`, logical pixels clipped to
    /// what can be seen. Without one, `plan` asks for it if it needs it.
    #[inline]
    pub(crate) fn push(&mut self, kind: ItemKind, clip: u32, rect: Option<Rect>) {
        match kind {
            ItemKind::Sprites {
                pages,
                count,
                simple,
                ..
            } => {
                self.total_sprites += count as usize;
                self.all_simple &= simple;
                self.all_complex &= !simple;
                if pages != ItemPage::NONE
                    && !self.mixed
                    && !self.pages.try_add_page(pages, self.max_coverage_pages)
                {
                    self.mixed = true;
                }
            }
            ItemKind::Image(_) => {
                self.mixed = true;
                self.all_simple = false;
                self.all_complex = false;
            }
        }
        self.items.push(Item { kind, clip, rect });
    }

    /// Points items of kept quads at where they go in the buffer: after the
    /// frame's own `quads`.
    pub(super) fn place_kept_quads(&mut self, quads: u32) {
        for item in &mut self.items {
            if let ItemKind::Sprites {
                kind: KIND_QUAD,
                start,
                ..
            } = &mut item.kind
                && *start & super::KEPT_QUAD != 0
            {
                *start = quads + (*start & !super::KEPT_QUAD);
            }
        }
    }

    /// The items pushed so far, in order.
    pub(super) fn items(&self) -> &[Item] {
        &self.items
    }

    /// Fills `refs` and `draws`. `width` and `height` bound every item's rect;
    /// `rect_of` gives those pushed without one, `None` when nothing is visible.
    pub(crate) fn plan(
        &mut self,
        width: f32,
        height: f32,
        mut rect_of: impl FnMut(ItemKind, u32) -> Option<Rect>,
    ) {
        #[cfg(test)]
        let mixed = self.mixed && !self.scene_order;
        #[cfg(not(test))]
        let mixed = self.mixed;
        self.refs.reserve(self.total_sprites);
        if !mixed {
            if !self.items.is_empty()
                && self.pages.coverage_len <= 1
                && (self.all_simple || self.all_complex)
            {
                let start = self.refs.len() as u32;
                self.draws.push(Draw::Sprites {
                    pages: self.pages,
                    start,
                    count: self.total_sprites as u32,
                    simple: self.all_simple,
                });
                for item in &self.items {
                    if let ItemKind::Sprites {
                        kind, start, count, ..
                    } = item.kind
                    {
                        let base = kind << 29;
                        if count == 1 {
                            self.refs.push(SpriteRef {
                                index: base | start,
                                clip: item.clip,
                            });
                        } else {
                            self.refs.extend((start..start + count).map(|index| SpriteRef {
                                index: base | index,
                                clip: item.clip,
                            }));
                        }
                    }
                }
                return;
            }
            for index in 0..self.items.len() {
                self.append(index);
            }
            return;
        }

        self.order.reset(width, height);
        self.orders.clear();
        let mut levels = 0;
        for item in &self.items {
            let rect = item
                .rect
                .or_else(|| rect_of(item.kind, item.clip))
                .unwrap_or_default();
            let order = self.order.insert(rect);
            levels = levels.max(order);
            self.orders.push(order);
        }
        // Counting sort by order, keeping scene order within a level.
        let mut starts = vec![0u32; levels as usize + 2];
        for &order in &self.orders {
            starts[order as usize + 1] += 1;
        }
        for level in 1..starts.len() {
            starts[level] += starts[level - 1];
        }
        self.by_order.clear();
        self.by_order.resize(self.items.len(), 0);
        let mut next = starts.clone();
        for (index, &order) in self.orders.iter().enumerate() {
            self.by_order[next[order as usize] as usize] = index as u32;
            next[order as usize] += 1;
        }

        let mut pending = std::mem::take(&mut self.pending);
        for level in 1..=levels as usize {
            pending.clear();
            pending.extend_from_slice(
                &self.by_order[starts[level] as usize..starts[level + 1] as usize],
            );
            let mut head = 0usize;
            while head < pending.len() {
                if matches!(self.draws.last(), Some(Draw::Sprites { .. })) {
                    let mut write = head;
                    for read in head..pending.len() {
                        let idx = pending[read];
                        if !self.join(idx as usize) {
                            pending[write] = idx;
                            write += 1;
                        }
                    }
                    pending.truncate(write);
                    if head >= pending.len() {
                        break;
                    }
                }
                let first = pending[head];
                head += 1;
                self.append(first as usize);
            }
        }
        self.pending = pending;
    }

    /// Adds the item to the open draw if it can share it.
    fn join(&mut self, index: usize) -> bool {
        let item = self.items[index];
        let ItemKind::Sprites { pages, simple, .. } = item.kind else {
            return false;
        };
        match self.draws.last() {
            Some(Draw::Sprites {
                pages: open,
                simple: open_simple,
                ..
            }) if takes(*open_simple, simple)
                && (pages == ItemPage::NONE || open.fits_page(pages, self.max_coverage_pages)) =>
            {
                self.append(index);
                true
            }
            _ => false,
        }
    }

    /// Adds the item to the open draw when it fits, else opens a draw for it.
    #[inline]
    fn append(&mut self, index: usize) {
        let item = self.items[index];
        match item.kind {
            ItemKind::Sprites {
                kind,
                start,
                count,
                pages,
                simple,
            } => {
                let refs = self.refs.len() as u32;
                let base = kind << 29;
                let slot = match self.draws.last_mut() {
                    Some(Draw::Sprites {
                        pages: open,
                        count: open_count,
                        simple: open_simple,
                        ..
                    }) if takes(*open_simple, simple)
                        && (pages == ItemPage::NONE
                            || open.fits_page(pages, self.max_coverage_pages)) =>
                    {
                        *open_count += count;
                        if pages == ItemPage::NONE {
                            0
                        } else {
                            let slot = open.add_page(pages);
                            if open.coverage_len > 1 {
                                *open_simple = false;
                            }
                            slot
                        }
                    }
                    _ => {
                        self.draws.push(Draw::Sprites {
                            pages: pages.into_pages(),
                            start: refs,
                            count,
                            simple,
                        });
                        0
                    }
                };
                let clip = (slot << 28) | item.clip;
                if count == 1 {
                    self.refs.push(SpriteRef {
                        index: base | start,
                        clip,
                    });
                } else {
                    self.refs.extend((start..start + count).map(|index| SpriteRef {
                        index: base | index,
                        clip,
                    }));
                }
            }
            ItemKind::Image(image) => self.draws.push(Draw::Image(image)),
        }
    }
}

/// Whether an open draw, simple or not, can take a sprite that is: one of
/// the simple pipeline takes only simple sprites.
fn takes(open_simple: bool, simple: bool) -> bool {
    simple || !open_simple
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        [x, y, x + width, y + height]
    }

    fn quad(plan: &mut FramePlan, index: u32, rect: Rect) {
        plan.push(
            ItemKind::Sprites {
                kind: KIND_QUAD,
                start: index,
                count: 1,
                pages: ItemPage::NONE,
                simple: false,
            },
            0,
            Some(rect),
        );
    }

    fn glyphs(plan: &mut FramePlan, start: u32, count: u32, page: u32, rect: Rect) {
        plan.push(
            ItemKind::Sprites {
                kind: KIND_GLYPH,
                start,
                count,
                pages: ItemPage::coverage(page),
                simple: false,
            },
            0,
            Some(rect),
        );
    }

    #[test]
    fn sprites_on_one_page_draw_once_in_scene_order() {
        let mut plan = FramePlan::default();
        for row in 0..40 {
            let y = row as f32 * 28.0;
            quad(&mut plan, row, rect(0.0, y, 1440.0, 28.0));
            glyphs(&mut plan, row * 10, 10, 0, rect(8.0, y + 6.0, 200.0, 16.0));
        }
        plan.plan(1440.0, 900.0, |_, _| None);
        assert_eq!(
            plan.draws,
            [Draw::Sprites {
                pages: Pages::coverage(0),
                start: 0,
                count: 440,
                simple: false
            }]
        );
        assert_eq!(plan.refs[0].index, KIND_QUAD << 29);
        assert_eq!(plan.refs[1].index, KIND_GLYPH << 29);
        assert_eq!(plan.refs[11].index, KIND_QUAD << 29 | 1);
    }

    #[test]
    fn an_image_splits_only_what_overlaps_it() {
        let mut plan = FramePlan::default();
        // A background, then rows of quads and text, an image over the first row.
        quad(&mut plan, 0, rect(0.0, 0.0, 400.0, 400.0));
        for row in 0..10u32 {
            let y = row as f32 * 40.0;
            quad(&mut plan, 1 + row, rect(10.0, y + 5.0, 300.0, 30.0));
            glyphs(&mut plan, row * 4, 4, 0, rect(20.0, y + 10.0, 100.0, 20.0));
            if row == 0 {
                plan.push(ItemKind::Image(0), 0, Some(rect(320.0, 5.0, 30.0, 30.0)));
            }
        }
        plan.plan(400.0, 400.0, |_, _| None);
        // The background, all row quads, the image, then all text.
        assert_eq!(
            plan.draws,
            [
                Draw::Sprites {
                    pages: Pages::default(),
                    start: 0,
                    count: 11,
                    simple: false
                },
                Draw::Image(0),
                Draw::Sprites {
                    pages: Pages::coverage(0),
                    start: 11,
                    count: 40,
                    simple: false
                },
            ]
        );
    }

    #[test]
    fn overlapping_items_keep_scene_order_across_pages() {
        let mut plan = FramePlan::default();
        glyphs(&mut plan, 0, 1, 0, rect(0.0, 0.0, 10.0, 10.0));
        glyphs(&mut plan, 1, 1, 1, rect(5.0, 0.0, 10.0, 10.0));
        glyphs(&mut plan, 2, 1, 0, rect(10.0, 0.0, 10.0, 10.0));
        // Apart from all of them, on page 1: joins the page 1 draw.
        glyphs(&mut plan, 3, 1, 1, rect(100.0, 0.0, 10.0, 10.0));
        plan.plan(200.0, 200.0, |_, _| None);
        assert_eq!(
            plan.draws,
            [
                Draw::Sprites {
                    pages: Pages::coverage(0),
                    start: 0,
                    count: 1,
                    simple: false
                },
                Draw::Sprites {
                    pages: Pages::coverage(1),
                    start: 1,
                    count: 2,
                    simple: false
                },
                Draw::Sprites {
                    pages: Pages::coverage(0),
                    start: 3,
                    count: 1,
                    simple: false
                },
            ]
        );
        let order: Vec<u32> = plan.refs.iter().map(|r| r.index & 0x1fff_ffff).collect();
        assert_eq!(order, [0, 3, 1, 2]);
    }

    #[test]
    fn simple_sprites_join_an_open_draw_of_others() {
        let mut plan = FramePlan::default();
        for (start, simple) in [(0, true), (1, true), (2, false), (3, true)] {
            plan.push(
                ItemKind::Sprites {
                    kind: KIND_QUAD,
                    start,
                    count: 1,
                    pages: ItemPage::NONE,
                    simple,
                },
                0,
                Some(rect(0.0, 0.0, 10.0, 10.0)),
            );
        }
        plan.plan(100.0, 100.0, |_, _| None);
        assert_eq!(
            plan.draws,
            [
                Draw::Sprites {
                    pages: Pages::default(),
                    start: 0,
                    count: 2,
                    simple: true
                },
                Draw::Sprites {
                    pages: Pages::default(),
                    start: 2,
                    count: 2,
                    simple: false
                },
            ]
        );
    }

    #[test]
    fn multi_page_budget_batches_up_to_sixteen_coverage_pages_in_one_draw() {
        let mut plan = FramePlan::with_max_coverage_pages(MAX_COVERAGE_PAGES as u8);
        for page in 0..MAX_COVERAGE_PAGES as u32 {
            glyphs(
                &mut plan,
                page,
                1,
                page,
                rect(page as f32 * 5.0, 0.0, 10.0, 10.0),
            );
        }
        plan.plan(200.0, 200.0, |_, _| None);
        assert_eq!(plan.draws.len(), 1);
        let Draw::Sprites {
            pages,
            start,
            count,
            simple,
        } = plan.draws[0]
        else {
            panic!("expected a single batched sprite draw");
        };
        assert_eq!(start, 0);
        assert_eq!(count, MAX_COVERAGE_PAGES as u32);
        assert!(!simple);
        let expected: Vec<u32> = (0..MAX_COVERAGE_PAGES as u32).collect();
        assert_eq!(pages.coverage_pages(), expected.as_slice());
        let slots: Vec<u32> = plan.refs.iter().map(|r| r.clip >> 28).collect();
        assert_eq!(slots, expected);
    }

    #[test]
    fn clear_starts_a_new_frame() {
        let mut plan = FramePlan::default();
        plan.push(ItemKind::Image(0), 0, Some(rect(0.0, 0.0, 10.0, 10.0)));
        plan.plan(100.0, 100.0, |_, _| None);
        plan.clear();
        assert!(plan.draws.is_empty() && plan.refs.is_empty());
        quad(&mut plan, 0, rect(0.0, 0.0, 10.0, 10.0));
        plan.plan(100.0, 100.0, |_, _| None);
        assert_eq!(plan.draws.len(), 1);
    }
}
