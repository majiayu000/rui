use super::{
    INPUT_CARET_WIDTH, INPUT_HORIZONTAL_PADDING, INPUT_MARKED_UNDERLINE_HEIGHT, Input, InputType,
    PASSWORD_MASK,
};
use crate::core::ElementId;
use crate::core::action::{ActionId, ActionOutcome, StandardAction};
use crate::core::color::{Color, Rgba};
use crate::core::event::Modifiers;
use crate::core::event::{Cursor, KeyCode, KeyEvent};
use crate::core::geometry::{Bounds, Edges, Point};
use crate::core::style::Corners;
use crate::core::text_editing::{
    TextEditBuffer, TextEditError, TextEditLayout, TextEditOutcome, TextEditPaintStyle,
    TextInputCommand, TextInputGeometry, TextInputSnapshot, TextRange, TextSelection,
};
use crate::elements::element::{EventContext, PaintContext};
use crate::renderer::Primitive;
use crate::renderer::text::{TextMeasureCache, TextRequest};
use unicode_segmentation::UnicodeSegmentation;

impl Input {
    pub fn apply_text_input_command(
        &mut self,
        command: TextInputCommand,
    ) -> Result<TextEditOutcome, TextEditError> {
        // Cancellation is owner cleanup, including after becoming read-only or
        // disabled. It must restore provisional text before detach/focus loss.
        let cancel_existing = matches!(command, TextInputCommand::CancelComposition)
            && self.editor.composition().is_some();
        // A screen reader selects in the text it reads, the masked text of a
        // password field, and may select in a read-only field.
        let command = match command {
            TextInputCommand::SetAccessibilitySelection(selection) if !self.state.disabled => {
                let offset = |offset| {
                    self.value_offset_for_display_offset(offset).ok_or(
                        TextEditError::InvalidRange {
                            start: offset,
                            end: offset,
                        },
                    )
                };
                let selection =
                    TextSelection::new(offset(selection.anchor())?, offset(selection.head())?);
                return self.select_for_accessibility(selection);
            }
            command => command,
        };
        if !self.can_edit() && !cancel_existing {
            return Ok(TextEditOutcome::default());
        }
        self.sync_editor_from_public_state_if_needed()?;
        self.visual_caret = None;
        let outcome = self.editor.apply_text_input_command(command)?;
        self.sync_state_from_editor();
        self.emit_change_if_needed(outcome.changed);
        Ok(outcome)
    }

    fn select_for_accessibility(
        &mut self,
        selection: TextSelection,
    ) -> Result<TextEditOutcome, TextEditError> {
        self.sync_editor_from_public_state_if_needed()?;
        self.visual_caret = None;
        self.editor.set_selection(selection)?;
        self.sync_state_from_editor();
        Ok(TextEditOutcome::default())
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
                log::error!("input text input command failed: {err}");
                false
            }
        }
    }

    pub(super) fn apply_shaped_navigation(
        &mut self,
        event: &KeyEvent,
    ) -> Option<Result<TextEditOutcome, TextEditError>> {
        if self.state.disabled
            || event.modifiers.alt
            || event.modifiers.ctrl
            || event.modifiers.meta
        {
            return None;
        }
        let selection = self.state_selection();
        let display_head = self.display_offset_for_value_offset(selection.head())?;
        let layout = self.current_text_layout()?;
        let visual_target = match event.key {
            KeyCode::ArrowLeft | KeyCode::ArrowRight => {
                let right = event.key == KeyCode::ArrowRight;
                if !event.modifiers.shift && !selection.is_collapsed() {
                    let range = self.display_range_for_value_range(selection.normalized_range())?;
                    layout.visual_selection_caret(range, right)
                } else {
                    self.visual_caret
                        .filter(|caret| caret.offset() == display_head)
                        .map(Ok)
                        .unwrap_or_else(|| layout.visual_caret_for_offset(display_head))
                        .and_then(|caret| layout.visual_caret_horizontal(caret, right))
                }
            }
            KeyCode::ArrowUp | KeyCode::Home => layout.visual_line_edge_caret(display_head, false),
            KeyCode::ArrowDown | KeyCode::End => layout.visual_line_edge_caret(display_head, true),
            _ => return None,
        };
        let visual_target = match visual_target {
            Ok(target) => target,
            Err(err) => return Some(Err(err)),
        };
        let display_target = visual_target.offset();
        let target = self.value_offset_for_display_offset(display_target)?;
        Some((|| {
            self.sync_editor_from_public_state_if_needed()?;
            let selection = if event.modifiers.shift {
                TextSelection::new(self.editor.selection().anchor(), target)
            } else {
                TextSelection::collapsed(target)
            };
            self.editor.set_selection(selection)?;
            self.visual_caret = Some(visual_target);
            self.sync_state_from_editor();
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
        let display_target = visual_target.offset();
        let Some(target) = self.value_offset_for_display_offset(display_target) else {
            return Ok(false);
        };
        self.sync_editor_from_public_state_if_needed()?;
        if self.editor.composition().is_some() {
            self.editor.commit_current_composition()?;
        }
        let mask_words = self.input_type == InputType::Password;
        let (selection, multi_click) = self.pointer_selection.begin_pointer_down(
            &self.editor,
            target,
            point,
            shift,
            false,
            mask_words,
        );
        self.editor.set_selection(selection)?;
        self.visual_caret = (!multi_click && !shift).then_some(visual_target);
        self.sync_state_from_editor();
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
        let display_target = visual_target.offset();
        let Some(target) = self.value_offset_for_display_offset(display_target) else {
            return Ok(false);
        };
        self.sync_editor_from_public_state_if_needed()?;
        let Some(selection) = self.pointer_selection.extend_drag(&self.editor, target) else {
            return Ok(false);
        };
        if selection == self.editor.selection() {
            return Ok(false);
        }
        self.editor.set_selection(selection)?;
        self.visual_caret = Some(visual_target);
        self.sync_state_from_editor();
        self.ensure_caret_visible(bounds);
        Ok(true)
    }

    pub(super) fn current_text_layout(&self) -> Option<&TextEditLayout> {
        let display = self.input_layout_text();
        let (font_size, line_height) = self.layout_shape_for_height(self.height());
        self.text_layout.as_ref().filter(|layout| {
            layout.text() == display && self.text_layout_shape == Some((font_size, line_height))
        })
    }

    pub(super) fn native_text_input_snapshot(
        &self,
        focused: ElementId,
    ) -> Option<TextInputSnapshot> {
        (self.id.get() == focused).then(|| {
            if self.input_type == InputType::Password {
                let display = self.display_text();
                let selection = self.state_selection();
                let anchor = self
                    .display_offset_for_value_offset(selection.anchor())
                    .unwrap_or(display.len());
                let head = self
                    .display_offset_for_value_offset(selection.head())
                    .unwrap_or(display.len());
                let composition = self
                    .state
                    .composition_range
                    .and_then(|range| self.display_range_for_value_range(range));
                TextInputSnapshot::new(display, TextSelection::new(anchor, head), composition)
                    .with_editable(self.can_edit())
                    .with_caret_bounds(self.caret_bounds)
            } else {
                TextInputSnapshot::new(
                    self.state.value.clone(),
                    self.state_selection(),
                    self.state.composition_range,
                )
                .with_editable(self.can_edit())
                .with_caret_bounds(self.caret_bounds)
                .with_geometry(self.native_text_input_geometry())
            }
        })
    }

    pub(super) fn native_text_input_geometry(&self) -> Option<TextInputGeometry> {
        if self.input_type == InputType::Password {
            return None;
        }
        let layout = self.current_text_layout()?;
        let display_head = self.display_offset_for_value_offset(self.state_selection().head())?;
        let caret = match self
            .visual_caret
            .filter(|caret| caret.offset() == display_head)
        {
            Some(caret) => layout.caret_geometry_for_visual_caret(caret).ok()?,
            None => layout.caret_for_offset(display_head).ok()?,
        };
        let bounds = self.caret_bounds?;
        Some(
            TextInputGeometry::new(
                layout.clone(),
                Point::new(bounds.x() - caret.position.x, bounds.y() - caret.position.y),
            )
            .with_visual_caret(self.visual_caret),
        )
    }

    pub(super) fn display_offset_for_value_offset(&self, offset: usize) -> Option<usize> {
        if offset > self.state.value.len() || !self.state.value.is_char_boundary(offset) {
            return None;
        }

        if self.input_type == InputType::Password {
            Some(self.state.value[..offset].graphemes(true).count() * PASSWORD_MASK.len())
        } else {
            Some(offset)
        }
    }

    pub(super) fn display_range_for_value_range(&self, range: TextRange) -> Option<TextRange> {
        let start = self.display_offset_for_value_offset(range.start())?;
        let end = self.display_offset_for_value_offset(range.end())?;
        TextRange::new(start, end).ok()
    }

    fn value_offset_for_display_offset(&self, offset: usize) -> Option<usize> {
        if self.input_type != InputType::Password {
            return (offset <= self.state.value.len() && self.state.value.is_char_boundary(offset))
                .then_some(offset);
        }
        let mut display_offset = 0;
        if offset == 0 {
            return Some(0);
        }
        for (value_offset, grapheme) in self.state.value.grapheme_indices(true) {
            display_offset += PASSWORD_MASK.len();
            if offset == display_offset {
                return Some(value_offset + grapheme.len());
            }
        }
        None
    }

    pub(super) fn sync_focus_from_context(&mut self, cx: &mut EventContext<'_>) -> bool {
        let focused = !self.state.disabled && cx.is_focused(Some(self.id.get()));
        if self.state.focused == focused {
            return false;
        }
        self.state.focused = focused;
        if !focused {
            self.pointer_selection.end_drag();
        }
        if focused {
            if let Some(handler) = &self.on_focus {
                handler();
            }
        } else if let Some(handler) = &self.on_blur {
            handler();
        }
        cx.request_redraw();
        true
    }

    /// Get display text (masked for password)
    pub(super) fn display_text(&self) -> String {
        if self.input_type == InputType::Password {
            PASSWORD_MASK.repeat(self.state.value.graphemes(true).count())
        } else {
            self.state.value.clone()
        }
    }

    pub(super) fn colors(&self) -> (Color, Color, Color) {
        if let Some(tokens) = self.paint_tokens() {
            let text = if self.state.value.is_empty() {
                tokens.placeholder
            } else {
                tokens.text
            };
            return (tokens.background, text, tokens.border);
        }

        let bg = if self.state.disabled {
            Color::hex(0xf3f4f6)
        } else {
            Color::WHITE
        };
        let text = if self.state.value.is_empty() {
            Color::hex(0x9ca3af)
        } else if self.state.disabled {
            Color::hex(0x6b7280)
        } else {
            Color::hex(0x111827)
        };
        let border = if self.state.invalid {
            Color::hex(0xdc2626)
        } else if self.state.focused {
            Color::hex(0x6366f1)
        } else if self.state.hovered {
            Color::hex(0x9ca3af)
        } else {
            Color::hex(0xd1d5db)
        };
        (bg, text, border)
    }

    pub fn cursor(&self) -> Cursor {
        if self.state.disabled {
            Cursor::NotAllowed
        } else if self.state.read_only {
            Cursor::Default
        } else {
            Cursor::Text
        }
    }

    fn input_layout_text(&self) -> String {
        if self.state.value.is_empty() {
            String::new()
        } else {
            self.display_text()
        }
    }

    pub(super) fn update_text_layout(&mut self, cache: &mut TextMeasureCache, height: f32) {
        let text = self.input_layout_text();
        let (font_size, line_height) = self.layout_shape_for_height(height);
        let plan = match cache.shape_single_line(TextRequest::new(&text, font_size, 400, None, 1.0))
        {
            Ok(plan) => plan,
            Err(err) => {
                log::error!("input text shaping failed: {err:?}");
                return;
            }
        };
        match TextEditLayout::from_shape_plan_with_line_height(text, &plan, line_height) {
            Ok(layout) => {
                self.text_layout = Some(layout);
                self.text_layout_shape = Some((font_size, line_height));
            }
            Err(err) => log::error!("input text layout failed: {err}"),
        }
    }

    fn layout_shape_for_height(&self, height: f32) -> (f32, f32) {
        (
            self.font_size_for_height(height),
            self.cursor_height_for_height(height),
        )
    }

    pub(super) fn refresh_text_layout_if_stale(&mut self, cache: &mut TextMeasureCache) {
        if self.current_text_layout().is_none() {
            self.update_text_layout(cache, self.height());
        }
    }

    pub(super) fn text_viewport(&self, bounds: Bounds) -> Bounds {
        let width = self.text_width(bounds).max(0.0);
        Bounds::from_xywh(
            bounds.x() + INPUT_HORIZONTAL_PADDING,
            bounds.y(),
            width,
            bounds.height(),
        )
    }

    pub(super) fn ensure_caret_visible(&mut self, bounds: Bounds) {
        let viewport_width = self.text_width(bounds).max(0.0);
        if viewport_width <= 0.0 || self.state.value.is_empty() {
            self.scroll_x = 0.0;
            return;
        }
        let Some(layout) = self.current_text_layout() else {
            self.scroll_x = 0.0;
            return;
        };
        let content_width = layout
            .lines()
            .first()
            .map(|line| line.measured_size().width)
            .unwrap_or(0.0);
        let max_scroll = (content_width + INPUT_CARET_WIDTH - viewport_width).max(0.0);
        let caret_x = self
            .display_offset_for_value_offset(self.normalize_cursor_position())
            .and_then(|display_cursor| {
                match self
                    .visual_caret
                    .filter(|caret| caret.offset() == display_cursor)
                {
                    Some(caret) => layout
                        .caret_geometry_for_visual_caret(caret)
                        .ok()
                        .map(|c| c.position.x),
                    None => layout
                        .caret_for_offset(display_cursor)
                        .ok()
                        .map(|c| c.position.x),
                }
            });

        self.scroll_x = self.scroll_x.clamp(0.0, max_scroll);
        if let Some(caret_x) = caret_x {
            let caret_right = caret_x + INPUT_CARET_WIDTH;
            if caret_x < self.scroll_x {
                self.scroll_x = caret_x;
            } else if caret_right > self.scroll_x + viewport_width {
                self.scroll_x = caret_right - viewport_width;
            }
            self.scroll_x = self.scroll_x.clamp(0.0, max_scroll);
        }
    }

    fn text_origin(&self, bounds: Bounds) -> Point {
        let cursor_height = self.cursor_height(bounds);
        Point::new(
            bounds.x() + INPUT_HORIZONTAL_PADDING - self.scroll_x,
            bounds.y() + (bounds.height() - cursor_height).max(0.0) / 2.0,
        )
    }

    pub(super) fn text_width(&self, bounds: Bounds) -> f32 {
        bounds.width() - (INPUT_HORIZONTAL_PADDING * 2.0)
    }

    pub(super) fn font_size(&self, bounds: Bounds) -> f32 {
        self.font_size_for_height(bounds.height())
    }

    fn font_size_for_height(&self, height: f32) -> f32 {
        let requested = self
            .paint_tokens()
            .map(|tokens| tokens.font_size)
            .unwrap_or(14.0);
        requested.min((height - 4.0).max(1.0))
    }

    fn cursor_height(&self, bounds: Bounds) -> f32 {
        self.cursor_height_for_height(bounds.height())
    }

    fn cursor_height_for_height(&self, height: f32) -> f32 {
        let requested = self
            .paint_tokens()
            .map(|tokens| tokens.font_size * 1.4)
            .unwrap_or(20.0);
        requested.min((height - 4.0).max(1.0))
    }

    fn text_edit_paint_style(&self) -> TextEditPaintStyle {
        let (caret, selection) = match self.theme.as_ref() {
            Some(theme) => (theme.state.focus_ring, theme.state.selection),
            None => {
                let accent = Color::hex(0x6366f1);
                (accent, accent.with_alpha(0.22))
            }
        };
        TextEditPaintStyle::new(INPUT_CARET_WIDTH, caret.to_rgba(), selection.to_rgba())
    }

    pub(super) fn paint_selection_and_marked_text(&self, cx: &mut PaintContext, bounds: Bounds) {
        if !self.state.focused {
            return;
        }

        let Some(layout) = self.current_text_layout() else {
            return;
        };
        let style = self.text_edit_paint_style();
        let paint_origin = self.text_origin(bounds);

        if let (Some(start), Some(end)) = (self.state.selection_start, self.state.selection_end)
            && let Ok(range) = TextRange::new(start, end)
            && let Some(display_range) = self.display_range_for_value_range(range)
        {
            match layout.selection_primitives(display_range, paint_origin, style) {
                Ok(primitives) => {
                    for primitive in primitives {
                        cx.paint(primitive);
                    }
                }
                Err(err) => log::error!("input selection paint failed: {err}"),
            }
        }

        if let Some(range) = self.state.composition_range
            && let Some(display_range) = self.display_range_for_value_range(range)
        {
            match layout.selection_rects(display_range) {
                Ok(rects) => {
                    for rect in rects {
                        cx.paint(Primitive::Quad {
                            bounds: Bounds::from_xywh(
                                paint_origin.x + rect.bounds.x(),
                                paint_origin.y + rect.bounds.y() + rect.bounds.height()
                                    - INPUT_MARKED_UNDERLINE_HEIGHT,
                                rect.bounds.width(),
                                INPUT_MARKED_UNDERLINE_HEIGHT,
                            ),
                            background: self
                                .paint_tokens()
                                .map(|tokens| tokens.focus_ring)
                                .unwrap_or_else(|| Color::hex(0x6366f1))
                                .to_rgba(),
                            border_color: Rgba::TRANSPARENT,
                            border_widths: Edges::ZERO,
                            corner_radii: Corners::ZERO,
                        });
                    }
                }
                Err(err) => log::error!("input marked text paint failed: {err}"),
            }
        }
    }

    pub(super) fn paint_cursor(&self, cx: &mut PaintContext, bounds: Bounds) -> Option<Bounds> {
        if !self.state.focused {
            return None;
        }

        let Some(cursor) = self.display_offset_for_value_offset(self.normalize_cursor_position())
        else {
            log::error!(
                "input cursor paint failed: cursor {} is not a valid display offset",
                self.state.cursor_position
            );
            return None;
        };

        let layout = self.current_text_layout()?;
        let style = self.text_edit_paint_style();
        match layout.caret_primitive_for_visual_caret(
            cursor,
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
                log::error!("input caret paint failed: {err}");
                None
            }
        }
    }
}

impl Input {
    pub(super) fn handle_action_impl(
        &mut self,
        cx: &mut EventContext,
        action: &ActionId,
    ) -> ActionOutcome {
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

        if *action == StandardAction::Cancel {
            self.emit_cancel();
            return ActionOutcome::handled("input");
        }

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
                    ActionOutcome::handled("input")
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
                    self.sync_state_from_editor();
                    cx.request_redraw();
                    ActionOutcome::handled("input")
                }
                Err(err) => {
                    log::error!("input select all action failed: {err}");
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
            StandardAction::Activate | StandardAction::Submit | StandardAction::InsertNewline => {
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
                ActionOutcome::handled("input")
            }
            Err(err) => {
                log::error!("input action failed: {err}");
                ActionOutcome::Ignored
            }
        }
    }
}

impl Input {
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
        }
        if same_identity && (!self.value_supplied || self.editor.text() == previous.editor.text()) {
            // Drag anchors and caret affinity refer to the retained editor's text.
            if !self.state.disabled {
                self.pointer_selection
                    .reconcile_from(&previous.pointer_selection);
                self.visual_caret = previous.visual_caret;
            }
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
            self.cancel_composition_if_locked();
        }
    }
}

impl Input {
    pub(super) fn sync_editor_from_public_state_if_needed(&mut self) -> Result<(), TextEditError> {
        if self.public_state_matches_editor() {
            return Ok(());
        }

        if self.state.value == self.editor.text() {
            self.editor.set_selection(self.state_selection())?;
            self.visual_caret = None;
            self.sync_state_from_editor();
            return Ok(());
        }
        let mut editor = TextEditBuffer::with_text(self.state.value.clone());
        editor.set_selection(self.state_selection())?;
        self.editor = editor;
        self.visual_caret = None;
        self.sync_state_from_editor();
        Ok(())
    }
}
