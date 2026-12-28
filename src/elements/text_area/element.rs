//! Element trait implementation for [`TextArea`].

use super::*;

impl Element for TextArea {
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
        (self.id.get() == focused).then(|| {
            let mut snapshot = TextInputSnapshot::new(
                self.state.value.clone(),
                self.state_selection(),
                self.state.composition_range,
            )
            .with_editable(self.can_edit())
            .with_caret_bounds(self.painted_caret.map(|(bounds, _)| bounds))
            .with_geometry(self.native_text_input_geometry());
            snapshot.rollback = self.editor.composition_rollback(false);
            snapshot
        })
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        if self.state.disabled && cx.focused == Some(self.id.get()) {
            cx.focused = None;
        }
        self.update_text_layout(cx.text_measurer());
        let mut style = style_to_taffy(&self.style);
        style.size.height = Dimension::Length(self.height);
        if let Some(w) = self.width {
            style.size.width = Dimension::Length(w);
        } else {
            style.flex_grow = 1.0;
        }
        style.padding = taffy::Rect {
            top: LengthPercentage::Length(TEXT_AREA_VERTICAL_PADDING),
            right: LengthPercentage::Length(TEXT_AREA_HORIZONTAL_PADDING),
            bottom: LengthPercentage::Length(TEXT_AREA_VERTICAL_PADDING),
            left: LengthPercentage::Length(TEXT_AREA_HORIZONTAL_PADDING),
        };

        cx.new_leaf(style)
            .expect("Failed to create text area layout node")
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

        self.ensure_caret_visible(bounds);
        let text_viewport = self.text_viewport(bounds);
        cx.scene.push_layer(text_viewport);
        self.paint_selection_and_marked_text(cx, bounds);

        let origin = self.text_origin(bounds);
        let text_width = self.text_width(bounds).max(0.0) + self.scroll_x;
        let display = if self.state.value.is_empty() {
            self.placeholder.as_str()
        } else {
            self.state.value.as_str()
        };
        for (line_index, line) in display.split('\n').enumerate() {
            if line.is_empty() {
                continue;
            }
            cx.paint(Primitive::Text {
                bounds: Bounds::from_xywh(
                    origin.x,
                    origin.y + line_index as f32 * TEXT_AREA_LINE_HEIGHT,
                    text_width,
                    TEXT_AREA_LINE_HEIGHT,
                ),
                content: line.to_string().into(),
                color: text_color.to_rgba(),
                font_size: 14.0,
                font_weight: 400,
                font_family: None,
                font_features: Default::default(),
                line_height: 1.0,
                align: crate::elements::text::TextAlign::Left,
                direction: BaseDirection::Auto,
            });
        }

        self.painted_caret = self
            .paint_cursor(cx, bounds)
            .map(|caret| (clamp_caret_to_viewport(caret, text_viewport), origin));
        cx.scene.pop_layer();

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
                border_color: Color::hex(0x6366f1).with_alpha(0.3).to_rgba(),
                border_widths: Edges::all(2.0),
                corner_radii: Corners::all(8.0),
            });
        }
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) {
            self.pointer_selection.end_drag();
            self.state.hovered = false;
        }
        false
    }

    fn handle_scroll_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::ScrollEvent,
    ) -> bool {
        let bounds = cx.layout_bounds();
        if self.state.disabled || !cx.contains_pointer(event.position) {
            return false;
        }
        let (max_x, max_y) = self.max_scroll_offsets(bounds);
        if max_x <= 0.0 && max_y <= 0.0 {
            return false;
        }
        let (dx, dy) = if event.modifiers.shift && event.delta_x == 0.0 && event.delta_y != 0.0 {
            (event.delta_y, 0.0)
        } else {
            (event.delta_x, event.delta_y)
        };
        // Match ScrollView so a wheel gesture keeps its direction at the edge.
        let next_x = (self.scroll_x + dx).clamp(0.0, max_x);
        let next_y = (self.scroll_y + dy).clamp(0.0, max_y);
        if (next_x - self.scroll_x).abs() > f32::EPSILON
            || (next_y - self.scroll_y).abs() > f32::EPSILON
        {
            self.scroll_x = next_x;
            self.scroll_y = next_y;
            self.wheel_scrolled = true;
            cx.request_redraw();
            true
        } else {
            false
        }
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
        let is_primary = matches!(
            event.button,
            None | Some(crate::core::event::MouseButton::Left)
        );

        match event.kind {
            PointerEventKind::Move => {
                if self.pointer_selection.is_dragging() {
                    if is_primary {
                        cx.set_cursor(self.cursor());
                        match self
                            .extend_selection_from_shaped_point(event.position, cx.layout_bounds())
                        {
                            Ok(true) => cx.request_redraw(),
                            Ok(false) => {}
                            Err(err) => {
                                log::error!("text area pointer drag selection failed: {err}")
                            }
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
                        Err(err) => {
                            log::error!("text area pointer positioning failed: {err}")
                        }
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
            PointerEventKind::Up if !is_primary => false,
            PointerEventKind::Up => {
                let was_dragging = self.pointer_selection.is_dragging();
                self.pointer_selection.end_drag();
                was_dragging
            }
        }
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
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
                log::error!("text area key event failed: {err}");
                false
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

    fn handle_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        if matches!(action, ActionId::Custom(name) if name == crate::core::action::SYNC_ACCESSIBILITY_FOCUS_ACTION)
        {
            self.sync_focus_from_context(cx);
            return ActionOutcome::Ignored;
        }
        if !cx.is_focused(Some(self.id.get())) && !self.state.focused {
            return ActionOutcome::Ignored;
        }
        if self.state.disabled {
            return ActionOutcome::Ignored;
        }

        let ActionId::Standard(action) = action else {
            return ActionOutcome::Ignored;
        };

        if matches!(
            action,
            StandardAction::Copy | StandardAction::Cut | StandardAction::Paste
        ) {
            return self.run_clipboard_action(cx, *action);
        }

        if matches!(action, StandardAction::Undo | StandardAction::Redo) {
            let command = if *action == StandardAction::Undo {
                TextInputCommand::Undo
            } else {
                TextInputCommand::Redo
            };
            if !self.can_edit() {
                return ActionOutcome::Ignored;
            }
            return match self.apply_text_input_command(command) {
                Ok(_) => {
                    cx.request_redraw();
                    ActionOutcome::handled("text_area")
                }
                Err(err) => {
                    log::error!("text history action failed: {err}");
                    ActionOutcome::Ignored
                }
            };
        }

        if *action == StandardAction::SelectAll {
            self.visual_caret = None;
            let result = self
                .sync_editor_from_public_state_if_needed()
                .and_then(|_| {
                    if self.editor.composition().is_some() {
                        self.editor.commit_current_composition()?;
                    }
                    let end = self.editor.text().len();
                    self.editor.set_selection(TextSelection::new(0, end))
                });
            return match result {
                Ok(()) => {
                    self.sync_selection_and_mark();
                    cx.request_redraw();
                    ActionOutcome::handled("text_area")
                }
                Err(err) => {
                    log::error!("text area select all action failed: {err}");
                    ActionOutcome::Ignored
                }
            };
        }

        let event = match action {
            StandardAction::MoveLeft => KeyEvent::new(KeyCode::ArrowLeft, Modifiers::none()),
            StandardAction::MoveRight => KeyEvent::new(KeyCode::ArrowRight, Modifiers::none()),
            StandardAction::MoveUp => KeyEvent::new(KeyCode::ArrowUp, Modifiers::none()),
            StandardAction::MoveDown => KeyEvent::new(KeyCode::ArrowDown, Modifiers::none()),
            StandardAction::MoveWordLeft => KeyEvent::new(KeyCode::ArrowLeft, Modifiers::alt()),
            StandardAction::MoveWordRight => KeyEvent::new(KeyCode::ArrowRight, Modifiers::alt()),
            StandardAction::SelectLeft => KeyEvent::new(KeyCode::ArrowLeft, Modifiers::shift()),
            StandardAction::SelectRight => KeyEvent::new(KeyCode::ArrowRight, Modifiers::shift()),
            StandardAction::DeleteBackward => KeyEvent::new(KeyCode::Backspace, Modifiers::none()),
            StandardAction::DeleteForward => KeyEvent::new(KeyCode::Delete, Modifiers::none()),
            StandardAction::DeleteWordBackward => {
                KeyEvent::new(KeyCode::Backspace, Modifiers::alt())
            }
            StandardAction::DeleteWordForward => KeyEvent::new(KeyCode::Delete, Modifiers::alt()),
            StandardAction::Activate | StandardAction::InsertNewline => {
                KeyEvent::new(KeyCode::Enter, Modifiers::none())
            }
            _ => return ActionOutcome::Ignored,
        };

        match self
            .apply_shaped_navigation(&event)
            .unwrap_or_else(|| self.apply_key_event(&event))
        {
            Ok(_) => {
                cx.request_redraw();
                ActionOutcome::handled("text_area")
            }
            Err(err) => {
                log::error!("text area action failed: {err}");
                ActionOutcome::Ignored
            }
        }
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
            .with_value(self.state.value.clone())
            .with_enabled(!self.state.disabled)
            .with_read_only(self.state.read_only)
            .with_invalid(self.state.invalid)
            .with_multiline(true)
            .with_text_caret(self.normalize_cursor_position())
            .with_focused(cx.a11y_has_focus(id));
        if !self.state.disabled && !self.state.read_only {
            node = node.with_action(AccessibilityAction::SetValue);
        }
        if let (Some(start), Some(end)) = (self.state.selection_start, self.state.selection_end) {
            node = node.with_text_selection(AccessibilityTextRange::new(start, end));
        }
        if let Some(range) = self.state.composition_range {
            node =
                node.with_text_composition(AccessibilityTextRange::new(range.start(), range.end()));
        }
        Ok(Some(node))
    }
}
