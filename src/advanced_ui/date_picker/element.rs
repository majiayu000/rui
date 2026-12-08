//! Element trait implementation for [`DatePicker`].

use super::*;

impl Element for DatePicker {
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
        let mut style = style_to_taffy(&self.style);
        style.size.width = Dimension::Length(self.trigger_width(cx));
        style.size.height = Dimension::Length(self.theme.control_height(self.size));
        cx.new_leaf(style)
            .unwrap_or_else(|err| panic!("failed to create date picker layout node: {err}"))
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let trigger = cx.bounds();
        cx.register_hit_region(self.id.get(), trigger);
        self.paint_trigger(cx, trigger);
        if self.active.is_none() {
            return;
        }
        let calendar = self.calendar(trigger, cx.window());
        let id = self.id.get();
        let grid_id = self.grid_id();
        cx.paint_overlay(Overlay::popup(id, calendar.bounds), calendar.bounds, |cx| {
            cx.register_hit_region(grid_id, calendar.bounds);
            self.paint_calendar(cx, &calendar);
        });
    }

    fn accessibility(
        &self,
        cx: &AccessibilityContext,
    ) -> Result<Option<AccessibilityNode>, AccessibilityError> {
        let value = self
            .value
            .map_or_else(|| self.placeholder.clone(), CalendarDate::long_label);
        let mut node = AccessibilityNode::label_required(
            self.id.get(),
            AccessibilityRole::ComboBox,
            &self.label,
        )?
        .value_required(value)?
        .with_expanded(self.active.is_some())
        .with_enabled(!self.state.disabled())
        .with_read_only(self.state.read_only())
        .with_invalid(self.state.invalid())
        .with_focused(cx.a11y_has_focus(self.id.get()));
        if self.state.can_activate() {
            node = node.with_action(AccessibilityAction::Activate);
        }
        if let Some(active) = self.active {
            node = node.with_child(self.grid_node(active, cx)?);
        }
        Ok(Some(node))
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let trigger = cx.layout_bounds();
        if self.active.is_some() {
            let calendar = self.calendar(trigger, cx.window());
            let in_calendar = cx
                .for_overlay(calendar.bounds)
                .contains_pointer(event.position);
            // The window shows every press to light-dismiss owners first;
            // only one outside the field and the calendar closes it.
            if cx.is_dismiss_pass() {
                if !in_calendar && !cx.contains_pointer(event.position) {
                    self.close(cx);
                }
                return false;
            }
            match event.kind {
                PointerEventKind::Move => {
                    let hovered = in_calendar
                        .then(|| calendar.day_at(event.position))
                        .flatten();
                    if hovered != self.hovered {
                        self.hovered = hovered;
                        cx.request_redraw();
                    }
                    if in_calendar {
                        if calendar.previous().contains(event.position)
                            || calendar.next().contains(event.position)
                        {
                            cx.set_cursor(Cursor::Pointer);
                        } else if let Some(day) = hovered {
                            cx.set_cursor(if self.is_selectable(day) {
                                Cursor::Pointer
                            } else {
                                Cursor::NotAllowed
                            });
                        }
                    }
                }
                PointerEventKind::Down if in_calendar => {
                    if !is_primary_button(event.button) {
                        return false;
                    }
                    self.handle_calendar_press(&calendar, event.position, cx);
                    return true;
                }
                PointerEventKind::Up if in_calendar => {
                    return is_primary_button(event.button);
                }
                _ => {}
            }
        }

        let inside = cx.contains_pointer(event.position);
        match event.kind {
            PointerEventKind::Move => {
                self.state.update_hover_inside(inside, cx);
                false
            }
            PointerEventKind::Down => {
                if !is_primary_button(event.button) {
                    if !inside {
                        self.close(cx);
                    }
                    return false;
                }
                if self.state.press_inside(inside, cx) {
                    cx.request_focus(Some(self.id.get()));
                    return true;
                }
                // A press anywhere else dismisses the calendar.
                self.close(cx);
                false
            }
            PointerEventKind::Up => {
                if !is_primary_button(event.button) {
                    return false;
                }
                if !self.state.release_inside(inside, cx).activated {
                    return false;
                }
                if self.active.is_some() {
                    self.close(cx);
                } else {
                    self.open(cx);
                }
                true
            }
        }
    }

    fn handle_key_event(&mut self, cx: &mut EventContext, event: &KeyEvent) -> bool {
        if !self.state.can_activate() || !self.has_focus(cx) {
            return false;
        }
        let years = if event.modifiers == Modifiers::shift() {
            12
        } else {
            1
        };
        let page_mods =
            event.modifiers == Modifiers::none() || event.modifiers == Modifiers::shift();
        match event.key {
            KeyCode::Space if event.modifiers == Modifiers::none() && !event.is_repeat => {
                self.activate(cx)
            }
            KeyCode::PageUp if page_mods => self.move_by(|date| date.add_months(-years), cx),
            KeyCode::PageDown if page_mods => self.move_by(|date| date.add_months(years), cx),
            KeyCode::Home if event.modifiers == Modifiers::none() && self.active.is_some() => {
                let week_start = self.week_start;
                self.move_by(|date| date.add_days(-days_into_week(date, week_start)), cx)
            }
            KeyCode::End if event.modifiers == Modifiers::none() && self.active.is_some() => {
                let week_start = self.week_start;
                self.move_by(
                    |date| date.add_days(6 - days_into_week(date, week_start)),
                    cx,
                )
            }
            _ => return false,
        }
        true
    }

    fn handle_action(&mut self, cx: &mut EventContext, action: &ActionId) -> ActionOutcome {
        if let ActionId::Custom(name) = action
            && name == SYNC_ACCESSIBILITY_FOCUS_ACTION
        {
            if !self.has_focus(cx) {
                self.close(cx);
            }
            return ActionOutcome::Ignored;
        }
        if !self.state.can_activate() || !self.has_focus(cx) {
            return ActionOutcome::Ignored;
        }
        if matches!(action, ActionId::Standard(StandardAction::Activate))
            && self.active.is_some()
            && let Some(index) = cx
                .focused_id()
                .and_then(|focused| self.cell_index_for_id(focused))
        {
            let calendar = self.calendar(Bounds::default(), Bounds::default());
            return if self.pick(calendar.day(index), cx) {
                ActionOutcome::handled("advanced_ui.date_picker")
            } else {
                ActionOutcome::Ignored
            };
        }
        match action {
            ActionId::Standard(StandardAction::MoveLeft) if self.active.is_some() => {
                self.move_by(|date| date.add_days(-1), cx)
            }
            ActionId::Standard(StandardAction::MoveRight) if self.active.is_some() => {
                self.move_by(|date| date.add_days(1), cx)
            }
            ActionId::Standard(StandardAction::MoveUp) if self.active.is_some() => {
                self.move_by(|date| date.add_days(-7), cx)
            }
            ActionId::Standard(StandardAction::MoveDown) => {
                self.move_by(|date| date.add_days(7), cx)
            }
            ActionId::Standard(StandardAction::Activate) => self.activate(cx),
            ActionId::Standard(StandardAction::Cancel) if self.active.is_some() => self.close(cx),
            _ => return ActionOutcome::Ignored,
        }
        ActionOutcome::handled("advanced_ui.date_picker")
    }

    fn contains_id(&self, id: ElementId) -> bool {
        self.id.get() == id
            || (self.active.is_some()
                && (self.grid_id() == id || self.cell_index_for_id(id).is_some()))
    }
}
