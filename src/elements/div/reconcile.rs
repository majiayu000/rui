//! Div reconciliation, retained layout/chunk adoption, and child view refresh.

use super::*;

impl Div {
    #[inline]
    pub(super) fn invalidate_all_chunk_replays(&mut self) {
        if let Some(cache) = &mut self.large_cache {
            for chunk in &mut cache.chunks {
                chunk.replay_frame = 0;
            }
        }
    }

    #[inline]
    pub(super) fn invalidate_chunk_replay(&mut self, child_index: usize) {
        if let Some(cache) = &mut self.large_cache
            && let Some(chunk) = cache.chunks.get_mut(child_index >> DIV_CHUNK_SHIFT)
        {
            chunk.replay_frame = 0;
        }
    }

    #[inline]
    pub(crate) fn children_slice(&self) -> &[AnyElement] {
        &self.children
    }

    #[inline]
    fn invalidate_after_reconcile_diff(&mut self, previous: &mut Div, props: bool) {
        if let Some(cache) = &mut self.leaf_dispatch {
            cache.valid = false;
        }
        if let Some(cache) = &mut self.large_cache {
            cache.view_map_valid = false;
            cache.epoch = 0;
        }
        self.adopt_retained_from(previous, props);
    }

    /// Fast monomorphic reconcile for two `Div`s that preserves `previous`'s
    /// chunk cache across `adopt_retained_from`, skips vtable dispatch, and
    /// avoids double-swapping matching children in place.
    pub(crate) fn reconcile_div(&mut self, previous: &mut Div) -> bool {
        let props = !self.has_handlers()
            && !previous.has_handlers()
            && self.id == previous.id
            && self.text_style == previous.text_style
            && self.style == previous.style;
        if props && self.children.len() == previous.children.len() {
            let len = self.children.len();
            let mut i = 0;
            while i < len
                && !self.children[i].is_keyed()
                && !previous.children[i].is_keyed()
            {
                if self.children[i].reconcile_inner(&mut previous.children[i]) {
                    i += 1;
                } else {
                    for (child, old) in self.children[..i]
                        .iter_mut()
                        .zip(previous.children[..i].iter_mut())
                    {
                        std::mem::swap(child, old);
                    }
                    if i + 1 < len {
                        crate::elements::element::reconcile_children(
                            &mut self.children[i + 1..],
                            &mut previous.children[i + 1..],
                        );
                    }
                    self.invalidate_after_reconcile_diff(previous, props);
                    return false;
                }
            }
            if i == len {
                return true;
            }
            let tail_same = crate::elements::element::reconcile_children(
                &mut self.children[i..],
                &mut previous.children[i..],
            );
            if tail_same {
                for (child, old) in self.children[i..]
                    .iter_mut()
                    .zip(previous.children[i..].iter_mut())
                {
                    std::mem::swap(child, old);
                }
                return true;
            }
            for (child, old) in self.children[..i]
                .iter_mut()
                .zip(previous.children[..i].iter_mut())
            {
                std::mem::swap(child, old);
            }
            self.invalidate_after_reconcile_diff(previous, props);
            return false;
        }
        let same = crate::elements::element::reconcile_children(
            &mut self.children,
            &mut previous.children,
        ) && props;
        if same {
            for (child, old) in self.children.iter_mut().zip(previous.children.iter_mut()) {
                std::mem::swap(child, old);
            }
        } else {
            self.invalidate_after_reconcile_diff(previous, props);
        }
        same
    }

    /// Reuse retained buffers and clean 32-child chunks from `previous` when a
    /// rebuilt `Div` replaced `previous` only because a subset of children changed.
    pub(crate) fn adopt_retained_from(&mut self, previous: &mut Div, same_div_props: bool) {
        if self.id == previous.id {
            self.hovered = previous.hovered;
        }
        let len = self.children.len();
        let mut prev_nodes = std::mem::take(&mut previous.child_nodes);
        if same_div_props && prev_nodes.len() == len && previous.layout_epoch != 0 {
            self.layout_node = previous.layout_node;
            self.layout_epoch = previous.layout_epoch;
            if let Some(mut cache) = previous.large_cache.take() {
                cache.view_map_valid = false;
                let epoch = cache.epoch;
                let num_chunks = len.div_ceil(DIV_CHUNK_SIZE);
                if epoch != 0 && cache.chunks.len() == num_chunks {
                    for (c_idx, chunk) in cache.chunks.iter_mut().enumerate() {
                        if !chunk.layout_valid && !chunk.unseen_valid && chunk.replay_frame == 0 {
                            continue;
                        }
                        let c_start = c_idx << DIV_CHUNK_SHIFT;
                        let c_end = (c_start + DIV_CHUNK_SIZE).min(len);
                        let all_kept = (c_start..c_end).all(|i| {
                            self.children[i].kept_at_index(epoch, i as u32, prev_nodes[i])
                        });
                        if !all_kept {
                            chunk.layout_valid = false;
                            chunk.unseen_valid = false;
                            chunk.replay_frame = 0;
                        }
                    }
                    self.large_cache = Some(cache);
                }
            }
            self.child_nodes = prev_nodes;
        } else {
            prev_nodes.clear();
            self.child_nodes = prev_nodes;
        }
    }

    /// Refresh views inside this `Div`, jumping directly to dirty child views
    /// in O(1) when this `Div` holds a large flat list of rendered views.
    pub(crate) fn refresh_views_div(
        &mut self,
        app: &mut crate::core::app::AppContext,
        dirty: &DirtyViews<'_>,
    ) -> bool {
        let len = self.children.len();
        if len < DIV_LARGE_MIN_CHILDREN {
            let mut changed = false;
            for child in &mut self.children {
                changed |= child.refresh_views(app, dirty);
            }
            if changed && let Some(cache) = &mut self.leaf_dispatch {
                cache.valid = false;
            }
            return changed;
        }

        let cache = self.large_cache.get_or_insert_with(Box::default);
        if !cache.view_map_valid
            && self
                .children
                .iter()
                .all(|child| !child.has_unrendered_views_flag())
        {
            cache.view_map.clear();
            cache.view_map_usable = true;
            for (idx, child) in self.children.iter().enumerate() {
                if !child.contains_views_flag() {
                    continue;
                }
                let Some(view_id) = child.single_direct_view_id() else {
                    cache.view_map_usable = false;
                    break;
                };
                if cache.view_map.insert(view_id, idx as u32).is_some() {
                    cache.view_map_usable = false;
                    break;
                }
            }
            cache.view_map_valid = true;
        }

        if cache.view_map_valid && cache.view_map_usable {
            match dirty {
                DirtyViews::None => return false,
                DirtyViews::One(dirty_id) => {
                    let Some(&idx) = cache.view_map.get(dirty_id) else {
                        return false;
                    };
                    let i = idx as usize;
                    let changed = self.children[i].refresh_views(app, dirty);
                    if changed {
                        let c_idx = i >> DIV_CHUNK_SHIFT;
                        if let Some(chunk) = cache.chunks.get_mut(c_idx) {
                            chunk.layout_valid = false;
                            chunk.unseen_valid = false;
                            chunk.replay_frame = 0;
                        }
                        if self.children[i].single_direct_view_id() != Some(*dirty_id) {
                            cache.view_map_usable = false;
                        }
                        if let Some(leaf) = &mut self.leaf_dispatch {
                            leaf.valid = false;
                        }
                    }
                    return changed;
                }
                DirtyViews::Many(set) if set.len() * 4 <= len => {
                    let mut indices: SmallVec<[u32; 8]> = SmallVec::new();
                    for dirty_id in *set {
                        if let Some(&idx) = cache.view_map.get(dirty_id) {
                            indices.push(idx);
                        }
                    }
                    if indices.is_empty() {
                        return false;
                    }
                    indices.sort_unstable();
                    let mut changed = false;
                    for idx in indices {
                        let i = idx as usize;
                        if self.children[i].refresh_views(app, dirty) {
                            changed = true;
                            let c_idx = i >> DIV_CHUNK_SHIFT;
                            if let Some(chunk) = cache.chunks.get_mut(c_idx) {
                                chunk.layout_valid = false;
                                chunk.unseen_valid = false;
                                chunk.replay_frame = 0;
                            }
                            if self.children[i].single_direct_view_id().is_none() {
                                cache.view_map_usable = false;
                            }
                        }
                    }
                    if changed && let Some(leaf) = &mut self.leaf_dispatch {
                        leaf.valid = false;
                    }
                    return changed;
                }
                DirtyViews::Many(_) => {}
            }
        }

        let mut changed = false;
        for (i, child) in self.children.iter_mut().enumerate() {
            if child.refresh_views(app, dirty) {
                changed = true;
                let c_idx = i >> DIV_CHUNK_SHIFT;
                if let Some(chunk) = cache.chunks.get_mut(c_idx) {
                    chunk.layout_valid = false;
                    chunk.unseen_valid = false;
                    chunk.replay_frame = 0;
                }
            }
        }
        // Once all initial views have rendered, allow the next refresh to build `view_map`.
        if !cache.view_map_valid {
            // stays false so the next call builds `view_map` now that views rendered
        } else if changed {
            cache.view_map_valid = false;
        }
        if changed && let Some(leaf) = &mut self.leaf_dispatch {
            leaf.valid = false;
        }
        changed
    }
}
