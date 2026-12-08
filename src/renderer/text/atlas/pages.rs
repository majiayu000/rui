//! Shelf-packed glyph atlas pages.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasSlot {
    pub page: usize,
    pub rect: AtlasRect,
}

#[derive(Debug, Clone, Copy)]
struct Shelf {
    y: u32,
    height: u32,
    next_x: u32,
}

#[derive(Debug, Clone)]
pub(super) struct AtlasPage {
    width: u32,
    height: u32,
    shelves: Vec<Shelf>,
    next_y: u32,
    /// The last frame that drew from this page.
    last_used: u64,
    /// Times this page was emptied; slots from before are gone.
    generation: u64,
}

impl AtlasPage {
    fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            shelves: Vec::new(),
            next_y: 0,
            last_used: 0,
            generation: 0,
        }
    }

    /// Shelf packing: the lowest shelf that fits, else a new shelf below the others.
    fn allocate(&mut self, width: u32, height: u32) -> Option<AtlasRect> {
        let padded_width = width + ATLAS_PADDING;
        let padded_height = height + ATLAS_PADDING;
        if padded_width > self.width || padded_height > self.height {
            return None;
        }

        let shelf = self
            .shelves
            .iter_mut()
            .filter(|shelf| {
                shelf.height >= padded_height && shelf.next_x + padded_width <= self.width
            })
            .min_by_key(|shelf| shelf.height);
        let shelf = match shelf {
            Some(shelf) => shelf,
            None => {
                if self.next_y + padded_height > self.height {
                    return None;
                }
                self.shelves.push(Shelf {
                    y: self.next_y,
                    height: padded_height,
                    next_x: 0,
                });
                self.next_y += padded_height;
                self.shelves.last_mut()?
            }
        };

        let rect = AtlasRect {
            x: shelf.next_x,
            y: shelf.y,
            width,
            height,
        };
        shelf.next_x += padded_width;
        Some(rect)
    }

    fn byte_size(&self) -> usize {
        self.width as usize * self.height as usize
    }
}

/// Packs rectangles into pages, adding a page whenever the current ones are full.
#[derive(Debug, Clone)]
pub struct GlyphAtlas {
    pub(super) page_size: u32,
    pub(super) max_bytes: usize,
    /// 1 for coverage pages, 4 for RGBA color pages.
    pub(super) bytes_per_pixel: usize,
    pub(super) pages: Vec<AtlasPage>,
    /// Pages emptied since the renderer last took them.
    pub(super) cleared: Vec<usize>,
    pub(super) pressure_events: usize,
}

impl GlyphAtlas {
    /// An atlas of A8 coverage pages.
    pub fn new(page_size: u32, max_bytes: usize) -> Self {
        Self::with_bytes_per_pixel(page_size, max_bytes, 1)
    }

    pub(super) fn with_bytes_per_pixel(page_size: u32, max_bytes: usize, bytes_per_pixel: usize) -> Self {
        Self {
            page_size,
            max_bytes,
            bytes_per_pixel,
            pages: Vec::new(),
            cleared: Vec::new(),
            pressure_events: 0,
        }
    }

    /// How many times `page` was emptied; a slot placed in an earlier
    /// generation no longer holds what was put there.
    pub fn page_generation(&self, page: usize) -> Option<u64> {
        self.pages.get(page).map(|page| page.generation)
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    pub fn page_extent(&self, page: usize) -> Option<(u32, u32)> {
        self.pages.get(page).map(|page| (page.width, page.height))
    }

    pub fn byte_size(&self) -> usize {
        self.pages.iter().map(AtlasPage::byte_size).sum::<usize>() * self.bytes_per_pixel
    }

    /// Fails with resource pressure when a new page would exceed the byte budget;
    /// a glyph is never dropped silently.
    pub fn allocate(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<AtlasSlot, RendererResourceError> {
        Self::check_size(width, height)?;
        match self.allocate_in_pages(width, height) {
            Some(slot) => Ok(slot),
            None => self.add_page(width, height),
        }
    }

    pub(super) fn check_size(width: u32, height: u32) -> Result<(), RendererResourceError> {
        if width == 0 || height == 0 {
            return Err(RendererResourceError::invalid(
                RendererResourceKind::Glyph,
                "atlas allocations must have a positive size",
            ));
        }
        Ok(())
    }

    /// Room in a page there already is.
    pub(super) fn allocate_in_pages(&mut self, width: u32, height: u32) -> Option<AtlasSlot> {
        self.pages
            .iter_mut()
            .enumerate()
            .find_map(|(page, atlas_page)| {
                Some(AtlasSlot {
                    page,
                    rect: atlas_page.allocate(width, height)?,
                })
            })
    }

    /// A new page sized for the allocation, within the byte budget.
    pub(super) fn add_page(&mut self, width: u32, height: u32) -> Result<AtlasSlot, RendererResourceError> {
        let page_width = self.page_size.max(width + ATLAS_PADDING);
        let page_height = self.page_size.max(height + ATLAS_PADDING);
        let requested_bytes = page_width as usize * page_height as usize * self.bytes_per_pixel;
        let active_bytes = self.byte_size();
        if active_bytes
            .checked_add(requested_bytes)
            .is_none_or(|bytes| bytes > self.max_bytes)
        {
            self.pressure_events += 1;
            return Err(RendererResourceError::ResourcePressure {
                kind: RendererResourceKind::Glyph,
                requested_bytes,
                max_bytes: self.max_bytes,
                active_bytes,
            });
        }

        let mut atlas_page = AtlasPage::new(page_width, page_height);
        let rect = atlas_page.allocate(width, height).ok_or_else(|| {
            RendererResourceError::invalid(
                RendererResourceKind::Glyph,
                "a new atlas page could not hold the glyph it was sized for",
            )
        })?;
        self.pages.push(atlas_page);
        Ok(AtlasSlot {
            page: self.pages.len() - 1,
            rect,
        })
    }

    pub(super) fn touch(&mut self, page: usize, frame: u64) {
        if let Some(page) = self.pages.get_mut(page) {
            page.last_used = page.last_used.max(frame);
        }
    }

    /// The least recently drawn page that no frame after `completed`, nor the
    /// current `frame`, drew from, emptied for reuse.
    pub(super) fn evict(&mut self, completed: u64, frame: u64) -> Option<usize> {
        let (index, page) = self
            .pages
            .iter_mut()
            .enumerate()
            .filter(|(_, page)| page.last_used <= completed && page.last_used < frame)
            .min_by_key(|(_, page)| page.last_used)?;
        page.shelves.clear();
        page.next_y = 0;
        page.generation += 1;
        self.cleared.push(index);
        Some(index)
    }

    pub(super) fn clear(&mut self) {
        self.pages.clear();
        self.cleared.clear();
    }
}

