//! Element trait implementation for [`Input`].

use super::*;

impl Element for Input {
    fn id(&self) -> Option<ElementId> {
        Some(self.id.get())
    }

    fn stable_id_mut(&mut self) -> Option<&mut StableId> {
        Some(&mut self.id)
    }

    fn style(&self) -> &Style {
        &self.style
    }

    fn text_input_snapshot(&self, focused: ElementId) -> Option<TextInputSnapshot> {
        self.native_text_input_snapshot(focused)
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        let height = self.height();
        self.update_text_layout(cx.text_measurer(), height);
        let mut style = style_to_taffy(&self.style);
        style.size.height = Dimension::Length(height);
        if let Some(w) = self.width {
            style.size.width = Dimension::Length(w);
        } else {
            style.flex_grow = 1.0;
        }
        style.padding = taffy::Rect {
            top: LengthPercentage::Length(8.0),
            right: LengthPercentage::Length(12.0),
            bottom: LengthPercentage::Length(8.0),
            left: LengthPercentage::Length(12.0),
        };

        cx.new_leaf(style)
            .expect("Failed to create input layout node")
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        self.refresh_text_layout_if_stale(text_measurer);
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        cx.register_hit_region(self.id.get(), bounds);
        let (bg, text_color, border_color) = self.colors();
        cx.paint(Primitive::Quad {
            bounds,
            background: bg.to_rgba(),
            border_color: border_color.to_rgba(),
            border_widths: Edges::all(1.0),
            corner_radii: self.style.border.radius,
        });

        if self.state.focused {
            let ring_bounds = Bounds::from_xywh(
                bounds.x() - 2.0,
                bounds.y() - 2.0,
                bounds.width() + 4.0,
                bounds.height() + 4.0,
            );
            cx.paint(Primitive::Quad {
                bounds: ring_bounds,
                background: crate::core::color::Rgba::TRANSPARENT,
                border_color: self
                    .paint_tokens()
                    .map(|tokens| tokens.focus_ring.with_alpha(0.3))
                    .unwrap_or_else(|| Color::hex(0x6366f1).with_alpha(0.3))
                    .to_rgba(),
                border_widths: Edges::all(2.0),
                corner_radii: Corners::all(8.0),
            });
        }

        self.ensure_caret_visible(bounds);
        let text_viewport = self.text_viewport(bounds);
        cx.scene.push_layer(text_viewport);
        self.paint_selection_and_marked_text(cx, bounds);

        // Paint text or placeholder
        let display = if self.state.value.is_empty() {
            &self.placeholder
        } else {
            &self.display_text()
        };

        if !display.is_empty() {
            let text_x = bounds.x() + INPUT_HORIZONTAL_PADDING - self.scroll_x;
            let font_size = self.font_size(bounds);
            let text_y = bounds.y() + (bounds.height() - font_size).max(0.0) / 2.0;
            let text_width = self.text_width(bounds).max(0.0) + self.scroll_x;

            cx.paint(Primitive::Text {
                bounds: Bounds::from_xywh(text_x, text_y, text_width, font_size),
                content: display.to_string().into(),
                color: text_color.to_rgba(),
                font_size,
                font_weight: 400,
                font_family: None,
                font_features: Default::default(),
                line_height: 1.0,
                align: crate::elements::text::TextAlign::Left,
                direction: BaseDirection::Auto,
            });
        }

        self.caret_bounds = self
            .paint_cursor(cx, bounds)
            .map(|caret| clamp_caret_to_viewport(caret, text_viewport));
        cx.scene.pop_layer();
    }

    fn needs_pointer_cleanup(&self) -> bool {
        self.state.hovered || self.state.focused || self.pointer_selection.is_dragging()
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) {
            self.pointer_selection.end_drag();
            self.state.hovered = false;
        }
        false
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let inside = cx.contains_pointer(event.position);
        if self.state.disabled {
            let changed = self.state.hovered || self.pointer_selection.is_dragging();
            self.state.hovered = false;
            self.pointer_selection.end_drag();
            if matches!(event.kind, PointerEventKind::Move) && inside {
                cx.set_cursor(self.cursor());
            }
            if changed {
                cx.request_redraw();
            }
            return false;
        }

        self.sync_focus_from_context(cx);

        match event.kind {
            PointerEventKind::Move => {
                if self.pointer_selection.is_dragging() {
                    if matches!(
                        event.button,
                        None | Some(crate::core::event::MouseButton::Left)
                    ) {
                        cx.set_cursor(self.cursor());
                        match self
                            .extend_selection_from_shaped_point(event.position, cx.layout_bounds())
                        {
                            Ok(true) => cx.request_redraw(),
                            Ok(false) => {}
                            Err(err) => log::error!("input pointer drag selection failed: {err}"),
                        }
                        return true;
                    }
                    self.pointer_selection.end_drag();
                }
                if self.state.hovered != inside {
                    self.state.hovered = inside;
                    cx.request_redraw();
                }
                if inside {
                    cx.set_cursor(self.cursor());
                }
                false
            }
            PointerEventKind::Down => {
                if inside {
                    let is_primary = matches!(
                        event.button,
                        None | Some(crate::core::event::MouseButton::Left)
                    );
                    if !is_primary {
                        return false;
                    }
                    match self.pointer_down_from_shaped_point(
                        event.position,
                        cx.layout_bounds(),
                        cx.modifiers().shift,
                    ) {
                        Ok(true) => cx.request_redraw(),
                        Ok(false) => {}
                        Err(err) => log::error!("input pointer text positioning failed: {err}"),
                    }
                    if !self.state.focused {
                        self.state.focused = true;
                        if let Some(handler) = &self.on_focus {
                            handler();
                        }
                        cx.request_redraw();
                    }
                    cx.request_focus(Some(self.id.get()));
                    true
                } else if self.state.focused {
                    self.state.focused = false;
                    self.pointer_selection.end_drag();
                    if let Some(handler) = &self.on_blur {
                        handler();
                    }
                    cx.clear_focus();
                    cx.request_redraw();
                    false
                } else {
                    false
                }
            }
            PointerEventKind::Up => {
                let was_dragging = self.pointer_selection.is_dragging();
                self.pointer_selection.end_drag();
                was_dragging
            }
        }
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        self.handle_text_input_command_impl(cx, &event.clone().into())
    }

    fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        self.handle_text_input_command_impl(cx, command)
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        if !cx.is_focused(Some(self.id.get())) && !self.state.focused {
            return false;
        }

        if !Self::key_event_is_text_editing(event) {
            return false;
        }

        let result = self
            .apply_shaped_navigation(event)
            .unwrap_or_else(|| self.apply_key_event(event));
        match result {
            Ok(_) => {
                cx.request_redraw();
                true
            }
            Err(err) => {
                log::error!("input key event failed: {err}");
                false
            }
        }
    }

    fn handle_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        self.handle_action_impl(cx, action)
    }

    fn accessibility(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Option<AccessibilityNode>, AccessibilityError> {
        let id = self.id.get();
        let label = self
            .accessibility_label
            .as_deref()
            .or_else(|| (!self.placeholder.trim().is_empty()).then_some(self.placeholder.as_str()))
            .ok_or(AccessibilityError::MissingLabel {
                role: AccessibilityRole::TextInput,
            })?;

        let mut node = AccessibilityNode::label_required(id, AccessibilityRole::TextInput, label)?
            .with_value(self.display_text())
            .with_password(self.input_type == InputType::Password)
            .with_enabled(!self.state.disabled)
            .with_read_only(self.state.read_only)
            .with_invalid(self.state.invalid)
            .with_focused(cx.a11y_has_focus(id));
        if let Some(caret) = self.display_offset_for_value_offset(self.normalize_cursor_position())
        {
            node = node.with_text_caret(caret);
        }
        if !self.state.disabled && !self.state.read_only {
            node = node.with_action(AccessibilityAction::SetValue);
        }

        if let (Some(start), Some(end)) = (self.state.selection_start, self.state.selection_end) {
            let range =
                TextRange::new(start, end).map_err(|_| AccessibilityError::BridgeFailure {
                    message: "input accessibility selection is not a valid text range".to_string(),
                })?;
            if let Some(range) = self.display_range_for_value_range(range) {
                node = node
                    .with_text_selection(AccessibilityTextRange::new(range.start(), range.end()));
            }
        }
        if let Some(range) = self.state.composition_range
            && let Some(range) = self.display_range_for_value_range(range)
        {
            node =
                node.with_text_composition(AccessibilityTextRange::new(range.start(), range.end()));
        }

        Ok(Some(node))
    }
}
