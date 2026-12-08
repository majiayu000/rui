//! Element trait implementation for [`ScrollView`].

use super::*;

impl Element for ScrollView {
    fn id(&self) -> Option<ElementId> {
        Some(self.id.get())
    }

    fn stable_id_mut(&mut self) -> Option<&mut StableId> {
        Some(&mut self.id)
    }

    fn style(&self) -> &Style {
        &self.style
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        let child_nodes: Vec<NodeId> = self
            .children
            .iter_mut()
            .map(|child| child.layout(cx))
            .collect();

        let node = cx
            .new_with_children_style(&self.style, None, &child_nodes)
            .expect("Failed to create scroll view layout node");

        self.layout_node = Some(node);
        self.child_nodes = SmallVec::from_vec(child_nodes);
        node
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.register_accessibility_region(self.id.get(), bounds);

        // Update viewport size
        self.state.viewport_size = bounds.size;

        // Paint background if any
        if let crate::core::style::Background::Solid(color) = &self.style.background {
            cx.paint(Primitive::Quad {
                bounds,
                background: color.to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::ZERO,
            });
        }

        // Push clipping mask
        cx.scene.push_layer(bounds);

        // Paint children with scroll offset
        let mut content_right = bounds.x();
        let mut content_bottom = bounds.y();
        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
        {
            let child_bounds = cx.child_bounds(node).unwrap_or(bounds);
            content_right = content_right.max(child_bounds.max_x());
            content_bottom = content_bottom.max(child_bounds.max_y());

            let scrolled_bounds = Bounds::from_xywh(
                child_bounds.x() - self.state.offset_x,
                child_bounds.y() - self.state.offset_y,
                child_bounds.width(),
                child_bounds.height(),
            );
            let mut child_cx = cx.with_bounds(scrolled_bounds);
            child.paint(&mut child_cx);
        }

        self.state.content_size = Size::new(
            (content_right - bounds.x()).max(0.0),
            (content_bottom - bounds.y()).max(0.0),
        );
        self.state.scroll_to(self.state.offset_x, self.state.offset_y);

        // Pop clipping mask
        cx.scene.pop_layer();

        // Paint scrollbars
        let (show_x, show_y) = self.should_show_scrollbar();

        if show_y {
            let (thumb_pos, thumb_size) = self.state.scrollbar_y();
            let track_height = bounds.height() - if show_x { self.scrollbar_width } else { 0.0 };
            let track_x = bounds.max_x() - self.scrollbar_width;
            let track_y = bounds.y();

            // Track
            cx.paint(Primitive::Quad {
                bounds: Bounds::from_xywh(track_x, track_y, self.scrollbar_width, track_height),
                background: Color::hex(0x000000).with_alpha(0.05).to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::all(self.scrollbar_width / 2.0),
            });

            // Thumb
            let thumb_y = track_y + thumb_pos * track_height;
            let thumb_height = thumb_size * track_height;
            let thumb_color = if self.state.scrollbar_dragging {
                Color::hex(0x000000).with_alpha(0.5)
            } else if self.state.scrollbar_hovered {
                Color::hex(0x000000).with_alpha(0.3)
            } else {
                Color::hex(0x000000).with_alpha(0.2)
            };

            cx.paint(Primitive::Quad {
                bounds: Bounds::from_xywh(
                    track_x + 1.0,
                    thumb_y,
                    self.scrollbar_width - 2.0,
                    thumb_height,
                ),
                background: thumb_color.to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::all((self.scrollbar_width - 2.0) / 2.0),
            });
        }

        if show_x {
            let (thumb_pos, thumb_size) = self.state.scrollbar_x();
            let track_width = bounds.width() - if show_y { self.scrollbar_width } else { 0.0 };
            let track_x = bounds.x();
            let track_y = bounds.max_y() - self.scrollbar_width;

            // Track
            cx.paint(Primitive::Quad {
                bounds: Bounds::from_xywh(track_x, track_y, track_width, self.scrollbar_width),
                background: Color::hex(0x000000).with_alpha(0.05).to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::all(self.scrollbar_width / 2.0),
            });

            // Thumb
            let thumb_x = track_x + thumb_pos * track_width;
            let thumb_width = thumb_size * track_width;
            cx.paint(Primitive::Quad {
                bounds: Bounds::from_xywh(
                    thumb_x,
                    track_y + 1.0,
                    thumb_width,
                    self.scrollbar_width - 2.0,
                ),
                background: Color::hex(0x000000).with_alpha(0.2).to_rgba(),
                border_color: crate::core::color::Rgba::TRANSPARENT,
                border_widths: Edges::ZERO,
                corner_radii: Corners::all((self.scrollbar_width - 2.0) / 2.0),
            });
        }
    }

    fn children(&self) -> &[AnyElement] {
        &self.children
    }

    fn accessibility(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Option<AccessibilityNode>, AccessibilityError> {
        let id = self.id.get();
        let mut node = AccessibilityNode::new(id, AccessibilityRole::ScrollArea)
            .with_enabled(!self.disabled)
            .with_read_only(self.read_only)
            .with_focused(cx.a11y_has_focus(id));
        if self.can_scroll() {
            let mut actions = Vec::new();
            if self.can_scroll_forward() {
                actions.push(AccessibilityAction::ScrollForward);
            }
            if self.can_scroll_backward() {
                actions.push(AccessibilityAction::ScrollBackward);
            }
            node = node.with_actions(actions);
        }
        if let Some(metrics) = self.scroll_metrics() {
            node = node.with_scroll_position(AccessibilityScrollPosition::new(
                metrics.offset_x,
                metrics.offset_y,
                metrics.max_x,
                metrics.max_y,
            ));
        }
        if let Some(label) = &self.accessibility_label {
            node = node.with_label(label.clone());
        }
        Ok(Some(node))
    }

    fn children_mut(&mut self) -> &mut [AnyElement] {
        &mut self.children
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        for child in &mut self.children {
            child.refresh_text_geometry(text_measurer);
        }
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let is_move = matches!(event.kind, PointerEventKind::Move);
        let mut handled = false;
        // Use layout geometry for the viewport clip so clipped cleanup still
        // intersects against the real viewport when legacy hit bounds are
        // suppressed to the never-hit sentinel.
        let bounds = cx.layout_bounds();
        if self.handle_scrollbar_pointer(cx, event, bounds) {
            return true;
        }

        // Keep scrolled_bounds as the layout/coordinate origin so nested
        // child_bounds stay correct after scroll. Clip pointer hit-testing to
        // the viewport separately so oversized children cannot activate outside
        // the clip, while still forwarding every pointer kind for blur/cleanup.
        // Fully clipped children get an empty hit clip (never Bounds::ZERO).
        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
        {
            let child_bounds = cx.child_bounds(node).unwrap_or(bounds);
            let scrolled_bounds = Bounds::from_xywh(
                child_bounds.x() - self.state.offset_x,
                child_bounds.y() - self.state.offset_y,
                child_bounds.width(),
                child_bounds.height(),
            );
            let mut child_cx = cx.with_bounds_and_hit_clip(scrolled_bounds, bounds);
            let child_handled = child.handle_pointer_event(&mut child_cx, event);
            if !is_move && child_handled {
                handled = true;
                break;
            }
        }

        handled
    }

    fn handle_scroll_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::ScrollEvent,
    ) -> bool {
        let bounds = cx.layout_bounds();
        // Let nested scrollable children (nested ScrollViews, TextAreas, VirtualLists)
        // consume scroll events over their visible bounds first.
        if cx.taffy.total_node_count() > 0 {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                let child_bounds = cx.child_bounds(node).unwrap_or(bounds);
                let scrolled_bounds = Bounds::from_xywh(
                    child_bounds.x() - self.state.offset_x,
                    child_bounds.y() - self.state.offset_y,
                    child_bounds.width(),
                    child_bounds.height(),
                );
                let mut child_cx = cx.with_bounds_and_hit_clip(scrolled_bounds, bounds);
                if child.handle_scroll_event(&mut child_cx, event) {
                    return true;
                }
            }
        }

        if !self.can_scroll() || !cx.contains_pointer(event.position) {
            return false;
        }

        let (mut dx, mut dy) = if event.modifiers.shift
            && event.delta_x == 0.0
            && event.delta_y != 0.0
            && matches!(
                self.direction,
                ScrollDirection::Horizontal | ScrollDirection::Both
            ) {
            (event.delta_y, 0.0)
        } else {
            (event.delta_x, event.delta_y)
        };

        match self.direction {
            ScrollDirection::Vertical => dx = 0.0,
            ScrollDirection::Horizontal => dy = 0.0,
            ScrollDirection::Both => {}
        }

        if dx == 0.0 && dy == 0.0 {
            return false;
        }

        let before = (self.state.offset_x, self.state.offset_y);
        self.state.scroll_by(dx, dy);
        if (self.state.offset_x, self.state.offset_y) != before {
            cx.request_redraw();
        }
        if let Some(handler) = &self.on_scroll {
            handler(self.state.offset_x, self.state.offset_y);
        }

        true
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        let mut tried_focused = None;
        if let Some(focused) = cx.focused_id() {
            for (i, child) in self.children.iter_mut().enumerate().rev() {
                if child.contains_id(focused) {
                    tried_focused = Some(i);
                    if child.handle_key_event(cx, event) {
                        return true;
                    }
                    break;
                }
            }
        }

        for (i, child) in self.children.iter_mut().enumerate().rev() {
            if tried_focused == Some(i) {
                continue;
            }
            if child.handle_key_event(cx, event) {
                return true;
            }
        }

        false
    }

    fn dispatch_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        if cx.focused_id() == Some(self.id.get()) {
            let forward = match action {
                ActionId::Custom(name) if name == ACCESSIBILITY_SCROLL_FORWARD_ACTION => Some(true),
                ActionId::Custom(name) if name == ACCESSIBILITY_SCROLL_BACKWARD_ACTION => {
                    Some(false)
                }
                _ => None,
            };
            if let Some(forward) = forward {
                if self.can_scroll() && self.scroll_accessibility(forward) {
                    cx.request_redraw();
                    return ActionOutcome::handled("scroll_view accessibility");
                }
                return ActionOutcome::Ignored;
            }
        }
        // Non-scroll actions always reach nested children.
        let bounds = cx.bounds();
        if let Some(focused) = cx.focused_id() {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                if !child.contains_id(focused) {
                    continue;
                }
                let child_bounds = scrolled_child_bounds(
                    cx,
                    node,
                    bounds,
                    self.state.offset_x,
                    self.state.offset_y,
                );
                let mut child_cx = cx.with_bounds(child_bounds);
                let outcome = child.dispatch_action(&mut child_cx, action);
                if outcome.is_handled() {
                    return outcome;
                }
            }
        }

        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
        {
            let child_bounds =
                scrolled_child_bounds(cx, node, bounds, self.state.offset_x, self.state.offset_y);
            let mut child_cx = cx.with_bounds(child_bounds);
            let outcome = child.dispatch_action(&mut child_cx, action);
            if outcome.is_handled() {
                return outcome;
            }
        }

        ActionOutcome::Ignored
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        let bounds = cx.bounds();
        if let Some(focused) = cx.focused_id() {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                if !child.contains_id(focused) {
                    continue;
                }
                let child_bounds = scrolled_child_bounds(
                    cx,
                    node,
                    bounds,
                    self.state.offset_x,
                    self.state.offset_y,
                );
                let mut child_cx = cx.with_bounds(child_bounds);
                if child.handle_text_input_event(&mut child_cx, event) {
                    return true;
                }
            }
        }

        for (child, node) in self
            .children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
        {
            let child_bounds =
                scrolled_child_bounds(cx, node, bounds, self.state.offset_x, self.state.offset_y);
            let mut child_cx = cx.with_bounds(child_bounds);
            if child.handle_text_input_event(&mut child_cx, event) {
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
        let bounds = cx.bounds();
        if let Some(focused) = cx.focused_id() {
            for (child, node) in self
                .children
                .iter_mut()
                .zip(self.child_nodes.iter().copied())
                .rev()
            {
                if child.contains_id(focused) {
                    let child_bounds = scrolled_child_bounds(
                        cx,
                        node,
                        bounds,
                        self.state.offset_x,
                        self.state.offset_y,
                    );
                    return child
                        .handle_text_input_command(&mut cx.with_bounds(child_bounds), command);
                }
            }
        }
        self.children
            .iter_mut()
            .zip(self.child_nodes.iter().copied())
            .rev()
            .any(|(child, node)| {
                let child_bounds = scrolled_child_bounds(
                    cx,
                    node,
                    bounds,
                    self.state.offset_x,
                    self.state.offset_y,
                );
                child.handle_text_input_command(&mut cx.with_bounds(child_bounds), command)
            })
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) {
            self.state.scrollbar_dragging = false;
            self.state.scrollbar_hovered = false;
            self.state.drag_axis = None;
        }
        let mut handled = false;
        for child in self.children.iter_mut().rev() {
            if child.handle_window_event(event) {
                handled = true;
            }
        }
        handled
    }

    fn layout_pure(&self) -> bool {
        true
    }

    fn hit_layout_pure(&self) -> bool {
        true
    }

    fn state_paint_pure(&self) -> bool {
        true
    }
}

fn scrolled_child_bounds(
    cx: &EventContext,
    node: NodeId,
    fallback: Bounds,
    offset_x: f32,
    offset_y: f32,
) -> Bounds {
    let child_bounds = cx.child_bounds(node).unwrap_or(fallback);
    Bounds::from_xywh(
        child_bounds.x() - offset_x,
        child_bounds.y() - offset_y,
        child_bounds.width(),
        child_bounds.height(),
    )
}

