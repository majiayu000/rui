//! Element trait implementation for [`Div`].

use super::*;

impl Element for Div {
    fn id(&self) -> Option<ElementId> {
        self.id
    }

    fn stable_id_mut(&mut self) -> Option<&mut StableId> {
        self.handlers
            .as_mut()
            .and_then(|handlers| handlers.drag.as_mut())
            .map(|drag| &mut drag.identity)
    }

    fn style(&self) -> &Style {
        &self.style
    }

    fn capabilities(&self) -> Capabilities {
        // Hover and click state change what handlers see, never layout or
        // paint. Without handlers, its hover state is seen by nothing; a press
        // still clears focus, so presses are always delivered.
        Capabilities {
            pure: true,
            pointer_inert: self
                .handlers
                .as_ref()
                .is_none_or(|handlers| handlers.pointer_inert()),
        }
    }

    fn same_props(&self, previous: &dyn Element) -> bool {
        let Some(previous) = (previous as &dyn Any).downcast_ref::<Div>() else {
            return false;
        };
        // Handlers cannot be compared, so a div with any keeps the new instance.
        !self.has_handlers()
            && !previous.has_handlers()
            && self.id == previous.id
            && self.style == previous.style
            && self.text_style == previous.text_style
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        let len = self.children.len();
        let current_epoch = cx.retained_epoch();
        let mut child_nodes = std::mem::take(&mut self.child_nodes);
        let had_matching_len = child_nodes.len() == len;
        let mut all_children_same = current_epoch != 0
            && self.layout_epoch == current_epoch
            && self.layout_node.is_some()
            && had_matching_len;

        if len >= DIV_LARGE_MIN_CHILDREN && current_epoch != 0 && self.text_style.is_none() {
            let num_chunks = len.div_ceil(DIV_CHUNK_SIZE);
            if !had_matching_len {
                child_nodes.clear();
                child_nodes.reserve(len);
            }
            let cache = self.large_cache.get_or_insert_with(Box::default);
            if cache.chunks.len() != num_chunks {
                cache.chunks.clear();
                cache.chunks.resize(num_chunks, DivChunkMeta::default());
                cache.epoch = 0;
            }
            let can_skip_chunks = had_matching_len
                && cache.epoch == current_epoch
                && cx.parent_id_unchanged
                && cache.identity_parent == cx.identity_parent
                && cx.previous_measured_text_is_empty()
                && cache
                    .text_style
                    .as_ref()
                    .is_some_and(|ts| Rc::ptr_eq(ts, cx.text_style_rc()));
            let text_style_rc = Rc::clone(cx.text_style_rc());
            let mut all_memo = true;
            let mut all_paint_pure = true;
            let mut all_hit_layout_pure = true;
            let mut all_state_paint_pure = true;
            let mut all_inert = true;

            for (c_idx, chunk) in cache.chunks.iter_mut().enumerate() {
                let c_start = c_idx << DIV_CHUNK_SHIFT;
                let c_end = (c_start + DIV_CHUNK_SIZE).min(len);
                if can_skip_chunks
                    && chunk.layout_valid
                    && let Some(last_node) = chunk.last_node
                    && cx.keep_chunk_range(
                        chunk.node_start as usize,
                        chunk.node_end as usize,
                        last_node,
                        c_end as u64,
                    )
                {
                    all_memo &= chunk.all_memo;
                    all_paint_pure &= chunk.all_paint_pure;
                    all_hit_layout_pure &= chunk.all_hit_layout_pure;
                    all_state_paint_pure &= chunk.all_state_paint_pure;
                    all_inert &= chunk.all_inert;
                    continue;
                }

                chunk.unseen_valid = false;
                chunk.replay_frame = 0;
                let mut chunk_memo = true;
                let mut chunk_paint_pure = true;
                let mut chunk_hit_pure = true;
                let mut chunk_state_pure = true;
                let mut chunk_inert = true;
                let mut chunk_valid = true;
                let mut chunk_start = 0u32;
                let mut prev_end = 0u32;
                for i in c_start..c_end {
                    let node = cx.layout_child_at(i as u64, &mut self.children[i]);
                    if i < child_nodes.len() {
                        if child_nodes[i] != node {
                            child_nodes[i] = node;
                            all_children_same = false;
                        }
                    } else {
                        child_nodes.push(node);
                    }
                    let (has_rec, paint_pure, hit_pure, state_pure, inert, range) =
                        self.children[i].chunk_layout_info(
                            current_epoch,
                            i as u32,
                            &text_style_rc,
                            node,
                        );
                    chunk_memo &= has_rec;
                    chunk_paint_pure &= paint_pure;
                    chunk_hit_pure &= hit_pure;
                    chunk_state_pure &= state_pure;
                    chunk_inert &= inert;
                    if let Some((s, e)) = range
                        && (i == c_start || s == prev_end)
                    {
                        if i == c_start {
                            chunk_start = s;
                        }
                        prev_end = e;
                    } else {
                        chunk_valid = false;
                    }
                }
                chunk.all_memo = chunk_memo;
                chunk.all_paint_pure = chunk_paint_pure;
                chunk.all_hit_layout_pure = chunk_hit_pure;
                chunk.all_state_paint_pure = chunk_state_pure;
                chunk.all_inert = chunk_inert;
                chunk.layout_valid = chunk_valid && chunk_start < prev_end;
                chunk.node_start = chunk_start;
                chunk.node_end = prev_end;
                chunk.last_node = Some(child_nodes[c_end - 1]);
                all_memo &= chunk_memo;
                all_paint_pure &= chunk_paint_pure;
                all_hit_layout_pure &= chunk_hit_pure;
                all_state_paint_pure &= chunk_state_pure;
                all_inert &= chunk_inert;
            }

            cache.epoch = current_epoch;
            cache.identity_parent = cx.identity_parent;
            cache.text_style = Some(text_style_rc);
            cache.all_memo = all_memo;
            cache.all_paint_pure = all_paint_pure;
            cache.all_hit_layout_pure = all_hit_layout_pure;
            cache.all_state_paint_pure = all_state_paint_pure;
            cache.all_inert = all_inert;
        } else {
            if let Some(cache) = &mut self.large_cache {
                cache.epoch = 0;
            }
            let children = &mut self.children;
            if let Some(refinement) = self.text_style.as_deref() {
                if all_children_same {
                    cx.with_text_style(refinement, |cx| {
                        for (slot, child) in child_nodes.iter_mut().zip(children.iter_mut()) {
                            let node = child.layout(cx);
                            if *slot != node {
                                *slot = node;
                                all_children_same = false;
                            }
                        }
                    });
                } else {
                    child_nodes.clear();
                    child_nodes.reserve(len);
                    cx.with_text_style(refinement, |cx| {
                        for child in children.iter_mut() {
                            child_nodes.push(child.layout(cx));
                        }
                    });
                }
            } else if all_children_same {
                for (slot, child) in child_nodes.iter_mut().zip(children.iter_mut()) {
                    let node = child.layout(cx);
                    if *slot != node {
                        *slot = node;
                        all_children_same = false;
                    }
                }
            } else {
                child_nodes.clear();
                child_nodes.reserve(len);
                for child in children.iter_mut() {
                    child_nodes.push(child.layout(cx));
                }
            }
        }

        let prev_epoch = self.layout_epoch;
        let node = if all_children_same
            && let Some(expected_node) = self.layout_node
            && let Some(reused) =
                cx.reuse_unchanged_container(expected_node, current_epoch, child_nodes.len())
        {
            reused
        } else {
            cx.new_with_children_style(&self.style, None, &child_nodes)
                .expect("Failed to create layout node")
        };

        self.layout_node = Some(node);
        self.layout_epoch = current_epoch;
        self.child_nodes = child_nodes;
        if (!all_children_same || prev_epoch != current_epoch)
            && let Some(cache) = &mut self.leaf_dispatch
        {
            cache.valid = false;
        }
        node
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        self.paint_div(cx);
    }

    fn unseen_reach(
        &self,
        taffy: &TaffyTree<ElementId>,
        bounds: Bounds,
        visible: &Bounds,
    ) -> Option<Bounds> {
        self.unseen_div_reach(taffy, bounds, visible)
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        for child in &mut self.children {
            child.refresh_text_geometry(text_measurer);
        }
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let is_move = matches!(event.kind, PointerEventKind::Move);
        let is_press = matches!(event.kind, PointerEventKind::Down);
        // A release that ends a drag drops instead of clicking.
        let dragging = cx.is_dragging();
        let mut handled = false;
        let check_filter = !is_press && !cx.is_dismiss_pass() && cx.has_hit_filter();
        let all_children_inert = !is_press
            && self
                .large_cache
                .as_ref()
                .is_some_and(|cache| cache.epoch != 0 && cache.all_inert);

        let mut used_fast_dispatch = all_children_inert;
        if check_filter
            && self.children.len() >= LEAF_DISPATCH_MIN_CHILDREN
            && self.children.len() == self.child_nodes.len()
        {
            let cache = self.leaf_dispatch.get_or_insert_with(Box::default);
            if !cache.valid {
                cache.id_to_index.clear();
                cache.cleanup_indices.clear();
                cache.non_leaf_indices.clear();
                cache.usable = true;
                for (idx, child) in self.children.iter().enumerate() {
                    if !child.is_simple_leaf() {
                        if cache.non_leaf_indices.len() >= LEAF_DISPATCH_MAX_NON_LEAVES {
                            cache.usable = false;
                            break;
                        }
                        cache.non_leaf_indices.push(idx as u32);
                        continue;
                    }
                    if let Some(id) = child.leaf_target_id()
                        && cache.id_to_index.insert(id, idx as u32).is_some()
                    {
                        cache.usable = false;
                        break;
                    }
                    if !child.pointer_inert() && child.needs_pointer_cleanup() {
                        cache.cleanup_indices.push(idx as u32);
                    }
                }
                cache.cleanup_dirty = false;
                cache.valid = true;
            } else if cache.usable && cache.cleanup_dirty {
                cache.cleanup_indices.clear();
                for (idx, child) in self.children.iter().enumerate() {
                    if child.is_simple_leaf()
                        && !child.pointer_inert()
                        && child.needs_pointer_cleanup()
                    {
                        cache.cleanup_indices.push(idx as u32);
                    }
                }
                cache.cleanup_dirty = false;
            }

            if cache.usable {
                used_fast_dispatch = true;
                let mut candidates: SmallVec<[u32; 8]> = SmallVec::new();
                if let Some(id) = cx.hit_target()
                    && let Some(&idx) = cache.id_to_index.get(&id)
                {
                    candidates.push(idx);
                }
                if let Some(id) = cx.previous_hit_target()
                    && let Some(&idx) = cache.id_to_index.get(&id)
                    && !candidates.contains(&idx)
                {
                    candidates.push(idx);
                }
                for &idx in &cache.cleanup_indices {
                    if !candidates.contains(&idx) {
                        candidates.push(idx);
                    }
                }
                for &idx in &cache.non_leaf_indices {
                    if !candidates.contains(&idx) {
                        candidates.push(idx);
                    }
                }
                if candidates.len() > 1 {
                    candidates.sort_unstable_by(|a, b| b.cmp(a));
                }
                for idx in candidates {
                    let i = idx as usize;
                    let child = &mut self.children[i];
                    if !child.pointer_inert() && child.matches_hit_filter_or_cleanup(cx) {
                        let node = self.child_nodes[i];
                        let child_bounds = cx.child_bounds(node).unwrap_or(cx.bounds());
                        let mut child_cx = cx.with_bounds(child_bounds);
                        let redraw_before = child_cx.redraw_requested();
                        let child_handled = child.handle_pointer_event(&mut child_cx, event);
                        if child_cx.redraw_requested() != redraw_before
                            && let Some(large) = &mut self.large_cache
                            && let Some(chunk) = large.chunks.get_mut(i >> DIV_CHUNK_SHIFT)
                        {
                            chunk.replay_frame = 0;
                        }
                        if child.is_simple_leaf() {
                            let needs_cleanup =
                                !child.pointer_inert() && child.needs_pointer_cleanup();
                            if needs_cleanup {
                                if !cache.cleanup_indices.contains(&idx) {
                                    cache.cleanup_indices.push(idx);
                                }
                            } else if let Some(pos) =
                                cache.cleanup_indices.iter().position(|&x| x == idx)
                            {
                                cache.cleanup_indices.swap_remove(pos);
                            }
                        }
                        if !is_move && child_handled {
                            handled = true;
                            break;
                        }
                    }
                }
            }
        }

        if !used_fast_dispatch {
            if !check_filter
                && let Some(cache) = &mut self.leaf_dispatch
            {
                cache.cleanup_dirty = true;
            }
            let redraw_before = cx.redraw_requested();
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                // As `AnyElement::handle_pointer_event` would, without the bounds.
                if !is_press && child.pointer_inert() {
                    continue;
                }
                if check_filter && !child.matches_hit_filter_or_cleanup(cx) {
                    continue;
                }
                let child_bounds = cx.child_bounds(node).unwrap_or(cx.bounds());
                let mut child_cx = cx.with_bounds(child_bounds);
                let child_handled = child.handle_pointer_event(&mut child_cx, event);
                if !is_move && child_handled {
                    handled = true;
                    break;
                }
            }
            if cx.redraw_requested() != redraw_before {
                self.invalidate_all_chunk_replays();
            }
        }

        let inside = cx.contains_pointer(event.position);

        if is_move && inside != self.hovered {
            self.hovered = inside;
            if let Some(handler) = self
                .handlers
                .as_ref()
                .and_then(|handlers| handlers.on_hover.as_ref())
            {
                handler(inside);
            }
        }

        if !handled && matches!(event.kind, PointerEventKind::Down) && !inside {
            cx.clear_focus();
        }

        if event.button == Some(MouseButton::Right) {
            if !handled
                && is_press
                && inside
                && let Some(handler) = self
                    .handlers
                    .as_ref()
                    .and_then(|handlers| handlers.on_context_menu.as_ref())
            {
                handler(event.position);
                handled = true;
            }
            return handled;
        }

        if let Some(drag) = self
            .handlers
            .as_mut()
            .and_then(|handlers| handlers.drag.as_mut())
            && drag.handle_pointer_event(cx, event, inside, handled)
        {
            handled = true;
        }

        if !handled
            && matches!(event.kind, PointerEventKind::Up)
            && inside
            && !dragging
            && let Some(handler) = self
                .handlers
                .as_ref()
                .and_then(|handlers| handlers.on_click.as_ref())
        {
            handler();
            handled = true;
        }

        handled
    }

    fn accessibility_nodes(
        &self,
        cx: &crate::core::accessibility::AccessibilityContext,
    ) -> Result<
        Vec<crate::core::accessibility::AccessibilityNode>,
        crate::core::accessibility::AccessibilityError,
    > {
        if self.style.display == Display::None {
            return Ok(Vec::new());
        }
        let mut child_nodes = Vec::new();
        for child in self.children() {
            child_nodes.extend(child.accessibility_nodes(cx)?);
        }
        Ok(child_nodes)
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) && self.hovered {
            self.hovered = false;
            if let Some(handler) = self
                .handlers
                .as_ref()
                .and_then(|handlers| handlers.on_hover.as_ref())
            {
                handler(false);
            }
        }
        let mut handled = false;
        for (i, child) in self.children.iter_mut().enumerate() {
            if child.handle_window_event(event) {
                handled = true;
                if let Some(cache) = &mut self.leaf_dispatch {
                    cache.cleanup_dirty = true;
                }
                if let Some(large) = &mut self.large_cache
                    && let Some(chunk) = large.chunks.get_mut(i >> DIV_CHUNK_SHIFT)
                {
                    chunk.replay_frame = 0;
                }
            }
        }
        handled
    }

    fn handle_scroll_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::ScrollEvent,
    ) -> bool {
        let mut handled = false;

        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
        {
            let child_bounds = cx.child_bounds(node).unwrap_or(cx.bounds());
            let mut child_cx = cx.with_bounds(child_bounds);

            if child.handle_scroll_event(&mut child_cx, event) {
                handled = true;
                break;
            }
        }

        handled
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        let mut handled = false;
        let mut touched = None;
        let mut tried_focused = None;
        if let Some(focused) = cx.focused_id() {
            for (i, child) in self.children.iter_mut().enumerate().rev() {
                if child.contains_id(focused) {
                    tried_focused = Some(i);
                    if child.handle_key_event(cx, event) {
                        handled = true;
                        touched = Some(i);
                    }
                    break;
                }
            }
        }
        if !handled {
            for (i, child) in self.children.iter_mut().enumerate().rev() {
                if tried_focused == Some(i) {
                    continue;
                }
                if child.handle_key_event(cx, event) {
                    handled = true;
                    touched = Some(i);
                    break;
                }
            }
        }
        if handled {
            if let Some(cache) = &mut self.leaf_dispatch {
                cache.cleanup_dirty = true;
            }
            if let Some(i) = touched {
                self.invalidate_chunk_replay(i);
            } else {
                self.invalidate_all_chunk_replays();
            }
        }
        handled
    }

    fn dispatch_action(
        &mut self,
        cx: &mut EventContext,
        action: &crate::core::action::ActionId,
    ) -> crate::core::action::ActionOutcome {
        let outcome = dispatch_action_to_children(&mut self.children, cx, action);
        if outcome.is_handled() {
            if let Some(cache) = &mut self.leaf_dispatch {
                cache.cleanup_dirty = true;
            }
            self.invalidate_all_chunk_replays();
            return outcome;
        }
        self.run_action(action)
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        if let Some(focused) = cx.focused_id() {
            for (i, child) in self.children.iter_mut().enumerate().rev() {
                if child.contains_id(focused) {
                    let handled = child.handle_text_input_event(cx, event);
                    if handled {
                        if let Some(cache) = &mut self.leaf_dispatch {
                            cache.cleanup_dirty = true;
                        }
                        self.invalidate_chunk_replay(i);
                    }
                    return handled;
                }
            }
        }

        for (i, child) in self.children.iter_mut().enumerate().rev() {
            if child.handle_text_input_event(cx, event) {
                if let Some(cache) = &mut self.leaf_dispatch {
                    cache.cleanup_dirty = true;
                }
                self.invalidate_chunk_replay(i);
                return true;
            }
        }

        false
    }

    fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        if let Some(focused) = cx.focused_id() {
            for (i, child) in self.children.iter_mut().enumerate().rev() {
                if child.contains_id(focused) {
                    let handled = child.handle_text_input_command(cx, command);
                    if handled {
                        if let Some(cache) = &mut self.leaf_dispatch {
                            cache.cleanup_dirty = true;
                        }
                        self.invalidate_chunk_replay(i);
                    }
                    return handled;
                }
            }
        }
        for (i, child) in self.children.iter_mut().enumerate().rev() {
            if child.handle_text_input_command(cx, command) {
                if let Some(cache) = &mut self.leaf_dispatch {
                    cache.cleanup_dirty = true;
                }
                self.invalidate_chunk_replay(i);
                return true;
            }
        }
        false
    }

    fn contains_id(&self, id: ElementId) -> bool {
        if self.id == Some(id) {
            return true;
        }
        if let Some(cache) = self.leaf_dispatch.as_ref()
            && cache.valid
            && cache.usable
        {
            return cache.id_to_index.contains_key(&id)
                || cache
                    .non_leaf_indices
                    .iter()
                    .any(|&idx| self.children[idx as usize].contains_id(id));
        }
        self.children.iter().any(|child| child.contains_id(id))
    }

    fn children(&self) -> &[AnyElement] {
        &self.children
    }

    fn children_mut(&mut self) -> &mut [AnyElement] {
        if let Some(cache) = &mut self.leaf_dispatch {
            cache.valid = false;
        }
        if let Some(cache) = &mut self.large_cache {
            cache.view_map_valid = false;
            cache.epoch = 0;
        }
        &mut self.children
    }

    fn needs_pointer_cleanup(&self) -> bool {
        if self.hovered
            || self
                .handlers
                .as_ref()
                .is_some_and(|handlers| handlers.drag.is_some())
        {
            return true;
        }
        if let Some(cache) = self.leaf_dispatch.as_ref()
            && cache.valid
            && cache.usable
            && !cache.cleanup_dirty
        {
            return !cache.cleanup_indices.is_empty()
                || cache.non_leaf_indices.iter().any(|&idx| {
                    let child = &self.children[idx as usize];
                    !child.pointer_inert() && child.needs_pointer_cleanup()
                });
        }
        self.children
            .iter()
            .any(|child| !child.pointer_inert() && child.needs_pointer_cleanup())
    }

    fn hit_layout_pure_subtree(&self) -> bool {
        if let Some(cache) = self.large_cache.as_ref()
            && self.layout_epoch != 0
            && cache.epoch == self.layout_epoch
        {
            return cache.all_hit_layout_pure;
        }
        self.children
            .iter()
            .all(|child| child.hit_layout_pure_subtree())
    }

    fn state_paint_pure_subtree(&self) -> bool {
        if let Some(cache) = self.large_cache.as_ref()
            && self.layout_epoch != 0
            && cache.epoch == self.layout_epoch
        {
            return cache.all_state_paint_pure;
        }
        self.children
            .iter()
            .all(|child| child.state_paint_pure_subtree())
    }
}

