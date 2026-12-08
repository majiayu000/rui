//! Where accessibility nodes sit on screen, registered in paint order so a
//! replayed subtree can bring its regions along with its primitives.

use crate::core::ElementId;
use crate::core::geometry::Bounds;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Range;

#[derive(Default)]
pub(super) struct AccessibilityRegions {
    /// This frame's regions in paint order, and the previous frame's.
    order: Vec<(ElementId, Bounds)>,
    previous: Vec<(ElementId, Bounds)>,
    /// Populated lazily only when [`Self::by_id`] is queried.
    by_id: OnceCell<HashMap<ElementId, Bounds>>,
    spare_map: RefCell<HashMap<ElementId, Bounds>>,
}

impl AccessibilityRegions {
    /// Start a frame; the frame just painted becomes the one replays copy from.
    pub(super) fn clear(&mut self) {
        std::mem::swap(&mut self.order, &mut self.previous);
        self.order.clear();
        if let Some(mut map) = self.by_id.take() {
            map.clear();
            *self.spare_map.get_mut() = map;
        }
    }

    #[inline]
    pub(super) fn register(&mut self, id: ElementId, bounds: Bounds) {
        self.order.push((id, bounds));
        if let Some(map) = self.by_id.get_mut() {
            map.insert(id, bounds);
        }
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        self.order.len()
    }

    pub(super) fn by_id(&self) -> &HashMap<ElementId, Bounds> {
        self.by_id.get_or_init(|| {
            let mut map = std::mem::take(&mut *self.spare_map.borrow_mut());
            map.reserve(self.order.len());
            for &(id, bounds) in &self.order {
                map.insert(id, bounds);
            }
            map
        })
    }

    /// Copy the previous frame's regions in `range`, moved by `dx, dy`, and
    /// return where they are in this frame.
    pub(super) fn replay(&mut self, range: Range<usize>, dx: f32, dy: f32) -> Range<usize> {
        let start = self.order.len();
        let Some(regions) = self.previous.get(range) else {
            return start..start;
        };
        if dx == 0.0 && dy == 0.0 && self.by_id.get().is_none() {
            self.order.extend_from_slice(regions);
            return start..self.order.len();
        }
        let map = self.by_id.get_mut();
        match map {
            Some(map) => {
                for &(id, mut bounds) in regions {
                    bounds.origin.x += dx;
                    bounds.origin.y += dy;
                    self.order.push((id, bounds));
                    map.insert(id, bounds);
                }
            }
            None => {
                self.order.reserve(regions.len());
                for &(id, mut bounds) in regions {
                    bounds.origin.x += dx;
                    bounds.origin.y += dy;
                    self.order.push((id, bounds));
                }
            }
        }
        start..self.order.len()
    }
}
