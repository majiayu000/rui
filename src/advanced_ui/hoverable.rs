//! Pointer hover wrapper with enter, move, leave, and cursor intent.

use super::*;

/// Pointer hover wrapper with enter, move, leave, and cursor intent.
pub struct Hoverable {
    id: StableId,
    inner: AnyElement,
    hovered: bool,
    cursor: Option<Cursor>,
    on_enter: Option<Box<dyn Fn()>>,
    on_move: Option<Box<dyn Fn(Point)>>,
    on_leave: Option<Box<dyn Fn()>>,
}

impl Hoverable {
    pub fn new(child: impl Into<AnyElement>) -> Self {
        Self {
            id: StableId::new(),
            inner: child.into(),
            hovered: false,
            cursor: None,
            on_enter: None,
            on_move: None,
            on_leave: None,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn cursor(mut self, cursor: Cursor) -> Self {
        self.cursor = Some(cursor);
        self
    }

    pub fn on_enter(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_enter = Some(Box::new(handler));
        self
    }

    pub fn on_move(mut self, handler: impl Fn(Point) + 'static) -> Self {
        self.on_move = Some(Box::new(handler));
        self
    }

    pub fn on_leave(mut self, handler: impl Fn() + 'static) -> Self {
        self.on_leave = Some(Box::new(handler));
        self
    }

    pub(crate) fn reconcile_transient_state(&mut self, previous: &Self) {
        let same = self.id.is_explicit() == previous.id.is_explicit()
            && (!self.id.is_explicit() || self.id == previous.id);
        if same {
            self.hovered = previous.hovered;
        }
    }
}

impl Element for Hoverable {
    fn children(&self) -> &[AnyElement] {
        std::slice::from_ref(&self.inner)
    }
    fn children_mut(&mut self) -> &mut [AnyElement] {
        std::slice::from_mut(&mut self.inner)
    }

    fn id(&self) -> Option<ElementId> {
        Some(self.id.get())
    }

    fn stable_id_mut(&mut self) -> Option<&mut StableId> {
        Some(&mut self.id)
    }

    fn style(&self) -> &Style {
        self.inner.style()
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        self.inner.layout(cx)
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        cx.register_hit_region(self.id.get(), cx.bounds());
        self.inner.paint(cx);
    }

    fn refresh_text_geometry(&mut self, text_measurer: &mut TextMeasureCache) {
        self.inner.refresh_text_geometry(text_measurer);
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let inside = cx.contains_pointer(event.position);

        if matches!(event.kind, crate::elements::element::PointerEventKind::Move) {
            if inside {
                if let Some(cursor) = self.cursor {
                    cx.set_cursor(cursor);
                }
                if !self.hovered {
                    self.hovered = true;
                    if let Some(handler) = &self.on_enter {
                        handler();
                    }
                    cx.request_redraw();
                }
                if let Some(handler) = &self.on_move {
                    handler(event.position);
                }
            } else if self.hovered {
                self.hovered = false;
                if let Some(handler) = &self.on_leave {
                    handler();
                }
                cx.request_redraw();
            }
        }

        let hit_target = cx.hit_target();
        let previous_hit_target = cx.previous_hit_target();
        cx.set_hit_target(None);
        cx.set_previous_hit_target(None);
        let handled = self.inner.handle_pointer_event(cx, event);
        cx.set_hit_target(hit_target);
        cx.set_previous_hit_target(previous_hit_target);
        handled
    }

    fn handle_scroll_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::ScrollEvent,
    ) -> bool {
        self.inner.handle_scroll_event(cx, event)
    }

    fn handle_key_event(
        &mut self,
        cx: &mut EventContext,
        event: &crate::core::event::KeyEvent,
    ) -> bool {
        self.inner.handle_key_event(cx, event)
    }

    fn dispatch_action(
        &mut self,
        cx: &mut EventContext,
        action: &crate::core::action::ActionId,
    ) -> crate::core::action::ActionOutcome {
        self.inner.dispatch_action(cx, action)
    }

    fn handle_text_input_event(&mut self, cx: &mut EventContext, event: &TextInputEvent) -> bool {
        self.inner.handle_text_input_event(cx, event)
    }

    fn handle_text_input_command(
        &mut self,
        cx: &mut EventContext,
        command: &TextInputCommand,
    ) -> bool {
        self.inner.handle_text_input_command(cx, command)
    }

    fn text_input_snapshot(&self, focused: ElementId) -> Option<TextInputSnapshot> {
        self.inner.text_input_snapshot(focused)
    }

    fn handle_window_event(&mut self, event: &crate::core::event::Event) -> bool {
        if matches!(event, crate::core::event::Event::Blur(_)) && self.hovered {
            self.hovered = false;
            if let Some(handler) = &self.on_leave {
                handler();
            }
        }
        self.inner.handle_window_event(event)
    }

    fn contains_id(&self, id: ElementId) -> bool {
        self.id.get() == id || self.inner.contains_id(id)
    }
}

pub fn hoverable(child: impl Into<AnyElement>) -> Hoverable {
    Hoverable::new(child)
}
