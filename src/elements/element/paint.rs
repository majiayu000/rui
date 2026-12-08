//! Paint: the context elements paint into.

use super::*;
use crate::devtools::Inspection;
use crate::renderer::Overlay;

/// Paint context passed during paint phase
pub struct PaintContext<'a> {
    pub(crate) scene: &'a mut Scene,
    pub(crate) bounds: Bounds,
    pub(crate) taffy: &'a TaffyTree<ElementId>,
    /// Replay unchanged subtrees from the previous frame and record this one.
    pub(crate) memo: bool,
    /// This pass needs hit regions and overlay order. Pure drawing may be skipped.
    pub(crate) hit_collection: bool,
    /// Unrounded layout of the element being painted, with its origin summed
    /// from the root as taffy sums it when rounding. `None` when the bounds did
    /// not come from [`Self::child_bounds`].
    pub(crate) unrounded: Option<Unrounded>,
    /// The last [`Self::child_bounds`] result and its unrounded layout, which
    /// [`Self::with_bounds`] passes on when it is given those bounds.
    last_child: Cell<Option<(Bounds, Unrounded)>>,
    /// The part of the window that is seen. Unchanged subtrees entirely outside
    /// it and the active clip are not painted. `None` paints everything.
    pub(super) viewport: Option<Bounds>,
    /// The window, which overlays are placed against.
    window: Bounds,
    focused: Option<ElementId>,
    /// Collects every element painted, for the inspector. Only without replay.
    pub(crate) inspection: Option<&'a Inspection>,
}

/// A node's layout before taffy rounds it.
///
/// Taffy rounds each size against the node's unrounded position from the root,
/// so a subtree's rounded layout stays the same only when that position moves
/// by whole pixels and the unrounded layout inside does not change.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Unrounded {
    pub(crate) origin: Point,
    pub(crate) size: Size,
}

impl<'a> PaintContext<'a> {
    pub fn new(scene: &'a mut Scene, bounds: Bounds, taffy: &'a TaffyTree<ElementId>) -> Self {
        Self {
            scene,
            bounds,
            taffy,
            memo: true,
            hit_collection: false,
            unrounded: None,
            last_child: Cell::new(None),
            viewport: None,
            window: bounds,
            focused: None,
            inspection: None,
        }
    }

    /// A context for the root of the tree laid out in `taffy`, which taffy
    /// always places at the origin.
    pub(crate) fn for_root(
        scene: &'a mut Scene,
        bounds: Bounds,
        taffy: &'a TaffyTree<ElementId>,
        viewport: Option<Bounds>,
    ) -> Self {
        Self {
            viewport,
            window: viewport.unwrap_or(bounds),
            unrounded: Some(Unrounded {
                origin: Point::new(0.0, 0.0),
                size: bounds.size,
            }),
            ..Self::new(scene, bounds, taffy)
        }
    }

    /// A context that paints every element, replaying and recording nothing,
    /// to check replayed frames against.
    pub fn without_replay(
        scene: &'a mut Scene,
        bounds: Bounds,
        taffy: &'a TaffyTree<ElementId>,
    ) -> Self {
        Self {
            memo: false,
            ..Self::new(scene, bounds, taffy)
        }
    }

    /// Collect hit regions for the current layout without replaying the render scene.
    /// Like frame paint, it leaves out unseen subtrees that register no hits.
    pub(crate) fn for_hit_collection(
        scene: &'a mut Scene,
        bounds: Bounds,
        taffy: &'a TaffyTree<ElementId>,
        window: Bounds,
    ) -> Self {
        Self {
            hit_collection: true,
            viewport: Some(window),
            window,
            ..Self::without_replay(scene, bounds, taffy)
        }
    }

    pub fn with_focus(mut self, focused: Option<ElementId>) -> Self {
        self.focused = focused;
        self
    }

    /// Place overlays against `window` instead of the bounds given.
    pub(crate) fn with_window(mut self, window: Bounds) -> Self {
        self.window = window;
        self
    }

    pub fn is_focused(&self, id: ElementId) -> bool {
        self.focused == Some(id)
    }

    #[inline]
    pub(crate) fn focused(&self) -> Option<ElementId> {
        self.focused
    }

    /// [`Self::without_replay`], telling `inspection` of every element painted.
    pub(crate) fn inspecting(
        scene: &'a mut Scene,
        bounds: Bounds,
        taffy: &'a TaffyTree<ElementId>,
        inspection: &'a Inspection,
    ) -> Self {
        Self {
            inspection: Some(inspection),
            ..Self::without_replay(scene, bounds, taffy)
        }
    }

    /// Add a primitive to the scene
    pub fn paint(&mut self, primitive: Primitive) {
        self.scene.insert(primitive);
    }

    /// Get the current bounds
    pub fn bounds(&self) -> Bounds {
        self.bounds
    }

    pub fn child_bounds(&self, node: NodeId) -> Option<Bounds> {
        let bounds = child_bounds_in(self.taffy, self.bounds, node)?;
        if let Some(parent) = self.unrounded {
            let unrounded = self.taffy.unrounded_layout(node);
            self.last_child.set(Some((
                bounds,
                Unrounded {
                    origin: Point::new(
                        parent.origin.x + unrounded.location.x,
                        parent.origin.y + unrounded.location.y,
                    ),
                    size: Size::new(unrounded.size.width, unrounded.size.height),
                },
            )));
        }
        Some(bounds)
    }

    pub fn register_hit_region(&mut self, id: ElementId, bounds: Bounds) -> bool {
        self.scene.register_hit_region(id, bounds)
    }

    pub fn register_accessibility_region(&mut self, id: ElementId, bounds: Bounds) {
        self.scene.register_accessibility_region(id, bounds);
    }

    /// Paint `child` laid out at `node` in place without copying `PaintContext`
    /// or bouncing through `last_child`.
    #[inline]
    pub(crate) fn paint_child(&mut self, node: NodeId, child: &mut AnyElement) {
        let parent_bounds = self.bounds;
        let parent_unrounded = self.unrounded;
        if let Ok(layout) = self.taffy.layout(node) {
            self.bounds = Bounds::from_xywh(
                parent_bounds.x() + layout.location.x,
                parent_bounds.y() + layout.location.y,
                layout.size.width,
                layout.size.height,
            );
            self.unrounded = parent_unrounded.map(|parent| {
                let unrounded = self.taffy.unrounded_layout(node);
                Unrounded {
                    origin: Point::new(
                        parent.origin.x + unrounded.location.x,
                        parent.origin.y + unrounded.location.y,
                    ),
                    size: Size::new(unrounded.size.width, unrounded.size.height),
                }
            });
        } else {
            self.unrounded = None;
        }
        child.paint(self);
        self.bounds = parent_bounds;
        self.unrounded = parent_unrounded;
    }

    /// Create a child paint context with new bounds
    pub fn with_bounds(&mut self, bounds: Bounds) -> PaintContext<'_> {
        let unrounded = match self.last_child.take() {
            Some((child, unrounded)) if child == bounds => Some(unrounded),
            _ if bounds == self.bounds => self.unrounded,
            _ => None,
        };
        PaintContext {
            scene: self.scene,
            bounds,
            taffy: self.taffy,
            memo: self.memo,
            hit_collection: self.hit_collection,
            unrounded,
            last_child: Cell::new(None),
            viewport: self.viewport,
            window: self.window,
            focused: self.focused,
            inspection: self.inspection,
        }
    }

    /// The window the tree is painted in.
    pub fn window(&self) -> Bounds {
        self.window
    }

    /// Current visible window area (viewport intersected with active clip), if any.
    #[inline]
    pub(crate) fn visible_window(&self) -> Option<Bounds> {
        let viewport = self.viewport?;
        match self.scene.current_clip() {
            Some(clip) => clip.intersection(&viewport),
            None => Some(viewport),
        }
    }

    /// Paint `overlay` at `bounds` with `paint`: over the rest of the frame,
    /// hit before it, outside every ancestor clip. Nothing in it is replayed
    /// from the previous frame, so opening, moving or closing it redraws
    /// what it covers.
    pub fn paint_overlay(
        &mut self,
        overlay: Overlay,
        bounds: Bounds,
        paint: impl FnOnce(&mut PaintContext<'_>),
    ) {
        self.scene.begin_overlay(overlay);
        let mut overlay_cx = PaintContext {
            scene: self.scene,
            bounds,
            taffy: self.taffy,
            memo: false,
            hit_collection: self.hit_collection,
            unrounded: None,
            last_child: Cell::new(None),
            viewport: None,
            window: self.window,
            focused: self.focused,
            inspection: self.inspection,
        };
        paint(&mut overlay_cx);
        self.scene.end_overlay();
    }
}
