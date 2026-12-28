//! An element that paints primitives from a closure, for grids, charts and editors.

use crate::core::ElementId;
use crate::core::color::{Color, Rgba};
use crate::core::geometry::{Bounds, Edges, Point};
use crate::core::style::{Corners, Dimension as StyleDimension, Style};
use crate::elements::element::{
    Capabilities, Element, EventContext, LayoutContext, PaintContext, PointerEvent,
    PointerEventKind, StableId, style_to_taffy,
};
use crate::renderer::text::FontGlyph;
use crate::renderer::{Picture, Primitive, Scene};
use std::any::Any;
use std::hash::{DefaultHasher, Hash, Hasher};
use taffy::prelude::*;

/// Inserts primitives into the scene while a [`Canvas`] paints.
///
/// Coordinates are absolute window coordinates, like every other primitive in the
/// scene: the paint closure gets the canvas bounds and offsets from their origin.
/// Translating each primitive instead would cost per cell and rewrite every path
/// vertex for no gain.
pub struct Painter<'a> {
    scene: &'a mut Scene,
}

impl Painter<'_> {
    /// Add `primitive` to the scene.
    ///
    /// # Panics
    ///
    /// On `PushClip` or `PopClip`: clip with [`Painter::clip`], which keeps clips
    /// balanced.
    pub fn paint(&mut self, primitive: Primitive) {
        assert!(
            !matches!(primitive, Primitive::PushClip { .. } | Primitive::PopClip),
            "canvas clips must go through Painter::clip so they stay balanced"
        );
        self.scene.insert(primitive);
    }

    /// Fill `bounds` with `color`.
    pub fn fill(&mut self, bounds: Bounds, color: impl Into<Color>) {
        self.scene.insert(Primitive::Quad {
            bounds,
            background: color.into().to_rgba(),
            border_color: Rgba::TRANSPARENT,
            border_widths: Edges::ZERO,
            corner_radii: Corners::default(),
        });
    }

    /// Draw `glyph` with its pen at `origin` on the baseline, at an em of
    /// `font_size`, without shaping anything.
    ///
    /// Resolve characters with a [`GlyphResolver`](crate::renderer::text::GlyphResolver)
    /// once, keep the glyphs per cell, and place each where its cell is: wide
    /// and fallback glyphs then stay on their cells, and changing one cell
    /// changes one glyph.
    pub fn glyph(
        &mut self,
        glyph: FontGlyph,
        origin: Point,
        font_size: f32,
        color: impl Into<Color>,
    ) {
        self.scene.insert(Primitive::Glyph {
            glyph,
            origin,
            font_size,
            color: color.into().to_rgba(),
        });
    }

    /// Paint `f` clipped to `bounds`, within the clip of the canvas.
    pub fn clip(&mut self, bounds: Bounds, f: impl FnOnce(&mut Painter)) {
        self.scene.push_layer(bounds);
        f(self);
        self.scene.pop_layer();
    }
}

type PaintFn = Box<dyn FnMut(Bounds, &mut Painter)>;
type PointerFn = Box<dyn Fn(&PointerEvent)>;

/// A leaf element that calls a closure with its bounds to paint primitives, clipped
/// to those bounds. Size it like a [`Div`](crate::elements::Div).
///
/// By default the closure runs every frame. With [`Canvas::cache_key`] the canvas
/// keeps what it painted and draws it again without calling the closure.
pub struct Canvas {
    id: StableId,
    style: Style,
    paint: PaintFn,
    on_pointer: Option<PointerFn>,
    pressed: bool,
    cache_key: Option<u64>,
    /// What the closure painted under the cache key, at these bounds.
    recorded: Option<(u64, Bounds, Picture)>,
}

/// A [`Canvas`] painted by `paint(bounds, painter)`.
pub fn canvas(paint: impl FnMut(Bounds, &mut Painter) + 'static) -> Canvas {
    Canvas {
        id: StableId::new(),
        style: Style::default(),
        paint: Box::new(paint),
        on_pointer: None,
        pressed: false,
        cache_key: None,
        recorded: None,
    }
}

impl Canvas {
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        let id = id.into();
        self.id = StableId::explicit(id);
        self
    }

    pub fn w(mut self, width: f32) -> Self {
        self.style.set_width_dimension(width);
        self
    }

    pub fn h(mut self, height: f32) -> Self {
        self.style.set_height_dimension(height);
        self
    }

    pub fn w_full(mut self) -> Self {
        self.style.set_width_dimension(StyleDimension::fill());
        self.style.flex_grow = 1.0;
        self
    }

    pub fn h_full(mut self) -> Self {
        self.style.set_height_dimension(StyleDimension::fill());
        self.style.flex_grow = 1.0;
        self
    }

    pub fn flex_grow(mut self, grow: f32) -> Self {
        self.style.flex_grow = grow;
        self
    }

    /// Keep what the closure painted while `key` stays the same, as iced's
    /// `canvas::Cache` keeps its geometry.
    ///
    /// The closure must paint only from `key` and the bounds it is given. Its
    /// primitives are recorded into a [`Picture`], which the canvas paints
    /// instead of calling the closure while the key and its bounds stay the
    /// same, and which the renderer plans once and copies into later frames.
    /// A picture the closure paints is recorded as the primitives it draws.
    /// A canvas rebuilt with the same key, style and id keeps the previous
    /// instance, closure and picture included, and its paint is replayed: the
    /// closure runs again only when the key changes or layout gives the canvas
    /// other bounds. Change the key whenever what the closure draws changes,
    /// for example to a revision counter of the data it draws.
    ///
    /// A canvas with [`Canvas::on_pointer`] registers a hit region every frame,
    /// so it is painted every frame, key or not.
    pub fn cache_key(mut self, key: impl Hash) -> Self {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        self.cache_key = Some(hasher.finish());
        self
    }

    /// Receive pointer events with positions relative to the canvas origin.
    ///
    /// Gets presses and releases inside the canvas, moves over it, and every move
    /// and the release of a press that started inside, so drags can leave it.
    pub fn on_pointer(mut self, handler: impl Fn(&PointerEvent) + 'static) -> Self {
        self.on_pointer = Some(Box::new(handler));
        self
    }
}

impl Element for Canvas {
    fn id(&self) -> Option<ElementId> {
        Some(self.id.get())
    }

    fn stable_id_mut(&mut self) -> Option<&mut StableId> {
        Some(&mut self.id)
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            pure: self.cache_key.is_some(),
            pointer_inert: self.on_pointer.is_none(),
        }
    }

    fn same_props(&self, previous: &dyn Element) -> bool {
        let Some(previous) = (previous as &dyn Any).downcast_ref::<Canvas>() else {
            return false;
        };
        self.cache_key.is_some()
            && self.cache_key == previous.cache_key
            && self.on_pointer.is_none()
            && previous.on_pointer.is_none()
            // An id layout gave the previous one is the identity the new one gets.
            && self.id.is_explicit() == previous.id.is_explicit()
            && (!self.id.is_explicit() || self.id == previous.id)
            && self.style == previous.style
    }

    fn style(&self) -> &Style {
        &self.style
    }

    fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        cx.new_leaf(style_to_taffy(&self.style))
            .expect("Failed to create canvas layout node")
    }

    fn paint(&mut self, cx: &mut PaintContext) {
        let bounds = cx.bounds();
        if self.on_pointer.is_some() {
            cx.register_hit_region(self.id.get(), bounds);
        }
        // The painter emits only visual primitives and clips.
        if cx.hit_collection || cx.scene.selection.is_some() {
            return;
        }
        cx.scene.push_layer(bounds);
        match self.cache_key {
            None => (self.paint)(bounds, &mut Painter { scene: cx.scene }),
            Some(key) => {
                let picture = match &self.recorded {
                    Some((kept, at, picture)) if *kept == key && *at == bounds => picture.clone(),
                    _ => {
                        let mut recording = Scene::new();
                        (self.paint)(
                            bounds,
                            &mut Painter {
                                scene: &mut recording,
                            },
                        );
                        let picture =
                            Picture::new(flattened(std::mem::take(&mut recording.primitives)));
                        self.recorded = Some((key, bounds, picture.clone()));
                        picture
                    }
                };
                cx.scene.insert(Primitive::Picture {
                    picture,
                    offset: Point::ZERO,
                });
            }
        }
        cx.scene.pop_layer();
    }

    fn handle_pointer_event(&mut self, cx: &mut EventContext, event: &PointerEvent) -> bool {
        let Some(handler) = &self.on_pointer else {
            return false;
        };
        let inside = cx.contains_pointer(event.position);
        let deliver = match event.kind {
            PointerEventKind::Down => {
                self.pressed = inside;
                inside
            }
            PointerEventKind::Move => inside || self.pressed,
            PointerEventKind::Up => std::mem::take(&mut self.pressed) || inside,
        };
        if !deliver {
            return false;
        }
        let origin = cx.layout_bounds();
        handler(&PointerEvent {
            position: Point::new(event.position.x - origin.x(), event.position.y - origin.y()),
            ..*event
        });
        // Moves keep propagating so hover elsewhere stays current, as in `Div`.
        !matches!(event.kind, PointerEventKind::Move)
    }
}

/// `primitives` with each picture among them replaced by what it draws, as
/// the [`Picture`] they are recorded into holds no other picture.
fn flattened(primitives: Vec<Primitive>) -> Vec<Primitive> {
    let is_picture = |primitive: &Primitive| matches!(primitive, Primitive::Picture { .. });
    if !primitives.iter().any(is_picture) {
        return primitives;
    }
    let mut flat = Vec::with_capacity(primitives.len());
    for primitive in primitives {
        match primitive {
            // As the renderer draws it: each primitive moved by the offset.
            Primitive::Picture { picture, offset } => {
                flat.extend(picture.primitives().iter().map(|drawn| {
                    let mut drawn = drawn.clone();
                    drawn.translate(offset.x, offset.y);
                    drawn
                }));
            }
            other => flat.push(other),
        }
    }
    flat
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::geometry::Size;
    use crate::elements::div;
    use crate::testing::mount;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn a_cached_canvas_paints_again_only_when_its_key_changes() {
        let (calls, key) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(1)));
        let (counted, keyed) = (Rc::clone(&calls), Rc::clone(&key));
        let mut session = mount(Size::new(100.0, 100.0), move |_| {
            let counted = Rc::clone(&counted);
            div().child(
                canvas(move |bounds, painter| {
                    counted.set(counted.get() + 1);
                    painter.fill(bounds, Color::hex(0x336699));
                })
                .cache_key(keyed.get())
                .w(40.0)
                .h(30.0),
            )
        })
        .expect("mount");
        for _ in 0..3 {
            session.app_context_mut().request_rebuild();
            session.frame().expect("frame");
        }
        assert_eq!(calls.get(), 1, "painted once for the key, rebuilt or not");
        let pictures = session
            .primitives()
            .iter()
            .filter(|primitive| matches!(primitive, Primitive::Picture { .. }))
            .count();
        assert_eq!(pictures, 1);
        key.set(2);
        session.app_context_mut().request_rebuild();
        session.frame().expect("frame");
        assert_eq!(calls.get(), 2, "painted again for the new key");
    }
}
