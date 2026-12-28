use super::{
    TEXT_AREA_CARET_WIDTH, TEXT_AREA_HORIZONTAL_PADDING, TEXT_AREA_LINE_HEIGHT,
    TEXT_AREA_MARKED_UNDERLINE_HEIGHT, TEXT_AREA_VERTICAL_PADDING, TextArea,
};
use crate::core::color::{Color, Rgba};
use crate::core::event::{KeyCode, KeyEvent};
use crate::core::geometry::{Bounds, Edges, Point};
use crate::core::style::Corners;
use crate::core::text_editing::{
    TextEditError, TextEditLayout, TextEditOutcome, TextEditPaintStyle, TextInputCommand,
    TextInputGeometry, TextRange, TextSelection,
};
use crate::elements::element::{EventContext, PaintContext};
use crate::renderer::Primitive;
use crate::renderer::text::{TextMeasureCache, TextRequest};

impl TextArea {
    pub fn apply_text_input_command(
        &mut self,
        command: TextInputCommand,
    ) -> Result<TextEditOutcome, TextEditError> {
        // Cancellation is owner cleanup, including after becoming read-only or
        // disabled. It must restore provisional text before detach/focus loss.
        let cancel_existing = matches!(command, TextInputCommand::CancelComposition)
            && self.editor.composition().is_some();
        // A screen reader may select in a read-only area.
        let selecting = matches!(command, TextInputCommand::SetAccessibilitySelection(_));
        if !(self.can_edit() || cancel_existing || selecting && !self.state.disabled) {
            return Ok(TextEditOutcome::default());
        }
        self.sync_editor_from_public_state_if_needed()?;
        self.visual_caret = None;
        let outcome = self.editor.apply_text_input_command(command)?;
        if outcome.changed {
            self.sync_state_from_editor();
        } else {
            self.sync_selection_and_mark();
        }
        self.emit_change_if_needed(outcome.changed);
        Ok(outcome)
    }

    pub(super) fn handle_text_input_command_impl(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        if !cx.is_focused(Some(self.id.get())) && !self.state.focused {
            return false;
        }
        match self.apply_text_input_command(command.clone()) {
            Ok(_) => {
                cx.request_redraw();
                true
            }
            Err(err) => {
                log::error!("text area text input command failed: {err}");
                false
            }
        }
    }

    pub(super) fn apply_shaped_navigation(
        &mut self,
        event: &KeyEvent,
    ) -> Option<Result<TextEditOutcome, TextEditError>> {
        if self.state.disabled || event.modifiers.alt || event.modifiers.ctrl || event.modifiers.meta
        {
            return None;
        }
        let selection = self.state_selection();
        let layout = self.current_text_layout()?;
        let current = self
            .visual_caret
            .filter(|caret| caret.offset() == selection.head())
            .map(Ok)
            .unwrap_or_else(|| layout.visual_caret_for_offset(selection.head()));
        let current = match current {
            Ok(caret) => caret,
            Err(err) => return Some(Err(err)),
        };
        let collapse_selection = !event.modifiers.shift && !selection.is_collapsed();
        let visual_target = match event.key {
            KeyCode::ArrowLeft | KeyCode::ArrowRight if collapse_selection => layout
                .visual_selection_caret(
                    selection.normalized_range(),
                    event.key == KeyCode::ArrowRight,
                ),
            KeyCode::ArrowLeft => layout.visual_caret_horizontal(current, false),
            KeyCode::ArrowRight => layout.visual_caret_horizontal(current, true),
            KeyCode::ArrowUp => layout.visual_caret_vertical(current, false),
            KeyCode::ArrowDown => layout.visual_caret_vertical(current, true),
            KeyCode::Home => layout.visual_line_edge_caret(selection.head(), false),
            KeyCode::End => layout.visual_line_edge_caret(selection.head(), true),
            _ => return None,
        };
        let visual_target = match visual_target {
            Ok(target) => target,
            Err(err) => return Some(Err(err)),
        };
        let target = visual_target.offset();
        Some((|| {
            self.sync_editor_from_public_state_if_needed()?;
            let selection = if event.modifiers.shift {
                TextSelection::new(self.editor.selection().anchor(), target)
            } else {
                TextSelection::collapsed(target)
            };
            self.editor.set_selection(selection)?;
            self.visual_caret = Some(visual_target);
            self.sync_selection_and_mark();
            Ok(TextEditOutcome::default())
        })())
    }

    pub(super) fn pointer_down_from_shaped_point(
        &mut self,
        point: Point,
        bounds: Bounds,
        shift: bool,
    ) -> Result<bool, TextEditError> {
        let origin = self.text_origin(bounds);
        let visual_target = match self.current_text_layout() {
            Some(layout) => {
                layout.visual_caret_for_point(Point::new(point.x - origin.x, point.y - origin.y))
            }
            None => return Ok(false),
        };
        let target = visual_target.offset();
        self.sync_editor_from_public_state_if_needed()?;
        if self.editor.composition().is_some() {
            self.editor.commit_current_composition()?;
        }
        let (selection, multi_click) = self.pointer_selection.begin_pointer_down(
            &self.editor,
            target,
            point,
            shift,
            true,
            false,
        );
        self.editor.set_selection(selection)?;
        self.visual_caret = (!multi_click && !shift).then_some(visual_target);
        self.sync_selection_and_mark();
        self.ensure_caret_visible(bounds);
        Ok(true)
    }

    pub(super) fn extend_selection_from_shaped_point(
        &mut self,
        point: Point,
        bounds: Bounds,
    ) -> Result<bool, TextEditError> {
        let origin = self.text_origin(bounds);
        let visual_target = match self.current_text_layout() {
            Some(layout) => {
                layout.visual_caret_for_point(Point::new(point.x - origin.x, point.y - origin.y))
            }
            None => return Ok(false),
        };
        let target = visual_target.offset();
        self.sync_editor_from_public_state_if_needed()?;
        let Some(selection) = self.pointer_selection.extend_drag(&self.editor, target) else {
            return Ok(false);
        };
        if selection == self.editor.selection() {
            return Ok(false);
        }
        self.editor.set_selection(selection)?;
        self.visual_caret = Some(visual_target);
        self.sync_selection_and_mark();
        self.ensure_caret_visible(bounds);
        Ok(true)
    }

    pub(super) fn current_text_layout(&self) -> Option<&TextEditLayout> {
        self.text_layout
            .as_ref()
            .filter(|layout| layout.text() == self.state.value)
    }

    pub(super) fn native_text_input_geometry(&self) -> Option<TextInputGeometry> {
        let layout = self.current_text_layout()?;
        let (_, origin) = self.painted_caret?;
        Some(TextInputGeometry::new(layout.clone(), origin).with_visual_caret(self.visual_caret))
    }

    pub(super) fn update_text_layout(&mut self, cache: &mut TextMeasureCache) {
        let mut plans = Vec::new();
        for line in self.state.value.split('\n') {
            match cache.shape_single_line(TextRequest::new(line, 14.0, 400, None, 1.0)) {
                Ok(plan) => plans.push(plan),
                Err(err) => {
                    log::error!("text area shaping failed: {err:?}");
                    return;
                }
            }
        }
        match TextEditLayout::from_line_shape_plans(
            self.state.value.clone(),
            &plans,
            TEXT_AREA_LINE_HEIGHT,
        ) {
            Ok(layout) => self.text_layout = Some(layout),
            Err(err) => log::error!("text area layout failed: {err}"),
        }
    }

    pub(super) fn refresh_text_layout_if_stale(&mut self, cache: &mut TextMeasureCache) {
        if self.current_text_layout().is_none() {
            self.update_text_layout(cache);
        }
    }

    pub(super) fn text_viewport(&self, bounds: Bounds) -> Bounds {
        let width = self.text_width(bounds).max(0.0);
        let height = (bounds.height() - TEXT_AREA_VERTICAL_PADDING * 2.0).max(0.0);
        Bounds::from_xywh(
            bounds.x() + TEXT_AREA_HORIZONTAL_PADDING,
            bounds.y() + TEXT_AREA_VERTICAL_PADDING,
            width,
            height,
        )
    }

    pub(super) fn max_scroll_offsets(&self, bounds: Bounds) -> (f32, f32) {
        let viewport = self.text_viewport(bounds);
        let Some(layout) = self.current_text_layout() else {
            return (0.0, 0.0);
        };
        let content_width = layout
            .lines()
            .iter()
            .map(|line| line.measured_size().width)
            .fold(0.0_f32, f32::max);
        let content_height = layout.lines().len() as f32 * TEXT_AREA_LINE_HEIGHT;
        let max_x = (content_width + TEXT_AREA_CARET_WIDTH - viewport.width()).max(0.0);
        let max_y = (content_height - viewport.height()).max(0.0);
        (max_x, max_y)
    }

    pub(super) fn ensure_caret_visible(&mut self, bounds: Bounds) {
        let viewport = self.text_viewport(bounds);
        if viewport.width() <= 0.0 || viewport.height() <= 0.0 || self.state.value.is_empty() {
            self.scroll_x = 0.0;
            self.scroll_y = 0.0;
            return;
        }
        let (max_x, max_y) = self.max_scroll_offsets(bounds);
        self.scroll_x = self.scroll_x.clamp(0.0, max_x);
        self.scroll_y = self.scroll_y.clamp(0.0, max_y);
        // A wheel scroll can intentionally leave the caret off screen. Keep
        // clamping to the content, but follow the caret again only on input or focus.
        if self.wheel_scrolled {
            return;
        }

        let Some(layout) = self.current_text_layout() else {
            return;
        };
        let cursor = self.normalize_cursor_position();
        let caret = match self
            .visual_caret
            .filter(|caret| caret.offset() == cursor)
        {
            Some(caret) => layout.caret_geometry_for_visual_caret(caret).ok(),
            None => layout.caret_for_offset(cursor).ok(),
        };
        if let Some(caret) = caret {
            let caret_right = caret.position.x + TEXT_AREA_CARET_WIDTH;
            if caret.position.x < self.scroll_x {
                self.scroll_x = caret.position.x;
            } else if caret_right > self.scroll_x + viewport.width() {
                self.scroll_x = caret_right - viewport.width();
            }
            let caret_bottom = caret.position.y + caret.height;
            if caret.position.y < self.scroll_y {
                self.scroll_y = caret.position.y;
            } else if caret_bottom > self.scroll_y + viewport.height() {
                self.scroll_y = caret_bottom - viewport.height();
            }
            self.scroll_x = self.scroll_x.clamp(0.0, max_x);
            self.scroll_y = self.scroll_y.clamp(0.0, max_y);
        }
    }

    pub(super) fn text_origin(&self, bounds: Bounds) -> Point {
        Point::new(
            bounds.x() + TEXT_AREA_HORIZONTAL_PADDING - self.scroll_x,
            bounds.y() + TEXT_AREA_VERTICAL_PADDING - self.scroll_y,
        )
    }

    pub(super) fn text_width(&self, bounds: Bounds) -> f32 {
        bounds.width() - (TEXT_AREA_HORIZONTAL_PADDING * 2.0)
    }

    pub(super) fn paint_selection_and_marked_text(&self, cx: &mut PaintContext, bounds: Bounds) {
        if !self.state.focused {
            return;
        }
        let Some(layout) = self.current_text_layout() else {
            return;
        };
        let style = TextEditPaintStyle::new(
            TEXT_AREA_CARET_WIDTH,
            Color::hex(0x6366f1).to_rgba(),
            Color::hex(0x6366f1).with_alpha(0.22).to_rgba(),
        );
        let paint_origin = self.text_origin(bounds);

        if let (Some(start), Some(end)) = (self.state.selection_start, self.state.selection_end)
            && let Ok(range) = TextRange::new(start, end)
            && let Ok(primitives) = layout.selection_primitives(range, paint_origin, style)
        {
            for primitive in primitives {
                cx.paint(primitive);
            }
        }

        if let Some(range) = self.state.composition_range
            && let Ok(rects) = layout.selection_rects(range)
        {
            for rect in rects {
                cx.paint(Primitive::Quad {
                    bounds: Bounds::from_xywh(
                        paint_origin.x + rect.bounds.x(),
                        paint_origin.y + rect.bounds.y() + rect.bounds.height()
                            - TEXT_AREA_MARKED_UNDERLINE_HEIGHT,
                        rect.bounds.width(),
                        TEXT_AREA_MARKED_UNDERLINE_HEIGHT,
                    ),
                    background: Color::hex(0x6366f1).to_rgba(),
                    border_color: Rgba::TRANSPARENT,
                    border_widths: Edges::ZERO,
                    corner_radii: Corners::ZERO,
                });
            }
        }
    }

    pub(super) fn paint_cursor(&self, cx: &mut PaintContext, bounds: Bounds) -> Option<Bounds> {
        if !self.state.focused {
            return None;
        }
        let layout = self.current_text_layout()?;
        let style = TextEditPaintStyle::new(
            TEXT_AREA_CARET_WIDTH,
            Color::hex(0x6366f1).to_rgba(),
            Color::hex(0x6366f1).with_alpha(0.22).to_rgba(),
        );
        match layout.caret_primitive_for_visual_caret(
            self.normalize_cursor_position(),
            self.visual_caret,
            self.text_origin(bounds),
            style,
        ) {
            Ok(primitive) => {
                let caret_bounds = match &primitive {
                    Primitive::Quad { bounds, .. } => Some(*bounds),
                    _ => None,
                };
                cx.paint(primitive);
                caret_bounds
            }
            Err(err) => {
                log::error!("text area caret paint failed: {err}");
                None
            }
        }
    }
}

impl TextArea {
    pub(crate) fn reconcile_editing_state(&mut self, previous: &mut Self) {
        // Uncontrolled rebuilds keep the editor. Controlled values keep it only
        // when echoing the current text; a different value is a programmatic reset.
        let same_identity = match (self.id.is_explicit(), previous.id.is_explicit()) {
            (false, false) => true,
            (true, true) => self.id.get() == previous.id.get(),
            _ => false,
        };
        // Focus belongs to the element, not to one build of it: without this a
        // rebuilt editor paints no caret and reports no caret geometry to the
        // input method until the next pointer or focus event.
        if same_identity && !self.state.disabled {
            self.state.focused = previous.state.focused;
            self.state.hovered = previous.state.hovered;
            self.scroll_x = previous.scroll_x;
            self.scroll_y = previous.scroll_y;
        }
        if same_identity && (!self.value_supplied || self.editor.text() == previous.editor.text()) {
            std::mem::swap(&mut self.editor, &mut previous.editor);
            // Hidden children skip layout. Keep the owner addressable until
            // the input method can cancel its provisional text.
            if self.editor.composition().is_some() {
                self.id.adopt(previous.id.get());
                // A moved row checks the old snapshot to see if the mark transferred.
                previous.state.composition_range = None;
                previous.state.marked_text = None;
            }
            self.sync_state_from_editor();
            // Drag anchors and visual caret positions refer to this editor's text.
            if !self.state.disabled {
                self.pointer_selection
                    .reconcile_from(&previous.pointer_selection);
                self.visual_caret = previous.visual_caret;
                self.wheel_scrolled = previous.wheel_scrolled;
            }
            self.cancel_composition_if_locked();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ElementId;
    use crate::core::accessibility::AccessibilityTextRange;
    use crate::core::event::Modifiers;
    use crate::core::geometry::Size;
    use crate::testing::mount;
    use std::cell::Cell;

    #[test]
    fn drag_selection_survives_rebuild_only_for_the_same_document() {
        let original = "first\nsecond";
        let all = Some(AccessibilityTextRange::new(0, original.len()));
        for (next, expected_selection, expected) in [
            (Some(original), all, "x"),
            (None, all, "x"),
            (Some("new\nnotes"), None, "new\nnotesx"),
        ] {
            let id = ElementId::new();
            let value = Cell::new(Some(original));
            let mut session = mount(Size::new(240.0, 96.0), |_| {
                let area = TextArea::new().id(id).accessibility_label("Notes").w(240.0);
                match value.get() {
                    Some(text) => area.value(text),
                    None => area,
                }
            })
            .unwrap();

            assert!(session.pointer_down(Point::new(12.0, 20.0)));
            value.set(next);
            session.app_context_mut().request_rebuild();
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(id));

            let end = Point::new(220.0, 40.0);
            session.pointer_move(end);
            session.pointer_up(end);
            let before = session.accessibility_tree().unwrap();
            let selection = before.find(id).unwrap().a11y_text_selection();
            let key = KeyEvent::new(KeyCode::X, Modifiers::none()).with_char('x');
            assert!(session.dispatch_key_event(&key));
            let tree = session.accessibility_tree().unwrap();
            let edited = tree.find(id).unwrap();
            assert_eq!(edited.a11y_value(), Some(expected), "{next:?}");
            assert_eq!(selection, expected_selection);
            assert_eq!(edited.a11y_text_caret(), Some(expected.len()));
        }
    }

    #[test]
    fn assigning_value_directly_starts_a_fresh_editor_even_for_the_same_text() {
        let text = "first\nsecond";
        let bounds = Bounds::from_xywh(0.0, 0.0, 240.0, 96.0);
        let mut area = TextArea::new().value(text);
        area.update_text_layout(&mut TextMeasureCache::new());
        assert!(
            area.pointer_down_from_shaped_point(Point::new(12.0, 20.0), bounds, false)
                .unwrap()
        );
        let mut area = area.value(text);
        assert!(
            !area
                .extend_selection_from_shaped_point(Point::new(220.0, 40.0), bounds)
                .unwrap()
        );
        assert_eq!(area.selection_range(), None);
        assert_eq!(area.cursor_position(), text.len());
    }

    fn insert_after_navigation(text: &str, keys: &[KeyEvent]) -> String {
        let id = ElementId::new();
        let mut session = mount(Size::new(240.0, 96.0), |_| {
            TextArea::new()
                .id(id)
                .accessibility_label("Notes")
                .value(text)
        })
        .unwrap();
        session.request_focus(Some(id));
        for key in keys {
            assert!(session.dispatch_key_event(key));
        }
        let tree = session.accessibility_tree().unwrap();
        assert_eq!(tree.find(id).unwrap().a11y_text_selection(), None);
        let key = KeyEvent::new(KeyCode::X, Modifiers::none()).with_char('x');
        assert!(session.dispatch_key_event(&key));
        let tree = session.accessibility_tree().unwrap();
        tree.find(id).unwrap().a11y_value().unwrap().to_owned()
    }

    #[test]
    fn rtl_selection_uses_visual_line_edges_and_collapses_horizontally() {
        use KeyCode::{ArrowLeft, ArrowRight, End, Home};
        let after = |modifiers, target| {
            insert_after_navigation(
                "שלום",
                &[
                    KeyEvent::new(ArrowRight, Modifiers::none()),
                    KeyEvent::new(ArrowRight, modifiers),
                    KeyEvent::new(target, Modifiers::none()),
                ],
            )
        };
        let edges = |modifiers| [Home, End].map(|key| after(modifiers, key));
        assert_eq!(edges(Modifiers::none()), ["שלוםx", "xשלום"]);
        assert_eq!(after(Modifiers::shift(), ArrowLeft), "שלוxם");
        assert_eq!(after(Modifiers::shift(), ArrowRight), "שלxום");
        assert_eq!(edges(Modifiers::shift()), ["שלוםx", "xשלום"]);
    }

    #[test]
    fn rtl_selection_retains_the_visual_column_when_moving_vertically() {
        use KeyCode::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Home};
        // Select back to the visual left edge of the middle line (logical end).
        let moved = [ArrowUp, ArrowDown].map(|target| {
            insert_after_navigation(
                "abcd\nשלום\nabcd",
                &[
                    KeyEvent::new(Home, Modifiers::none()),
                    KeyEvent::new(ArrowUp, Modifiers::none()),
                    KeyEvent::new(ArrowRight, Modifiers::none()),
                    KeyEvent::new(ArrowLeft, Modifiers::shift()),
                    KeyEvent::new(target, Modifiers::none()),
                ],
            )
        });
        assert_eq!(moved, ["xabcd\nשלום\nabcd", "abcd\nשלום\nxabcd"]);
    }
}
