//! [`AnyElement`]: the type-erased element the frame keeps, with its stable
//! identity, reconcile, kept layout and paint replay, and action dispatch.

use super::element_box::ElementBox;
use super::*;


#[path = "any_ops.rs"]
mod ops;
/// Type-erased element wrapper
pub struct AnyElement {
    pub(super) inner: ElementBox,
    /// Stable identity assigned by layout; valid when `paint_record.has_stable_id`.
    stable_id: ElementId,
    /// Layout of a memoizable subtree, which the next retained pass can keep.
    layout_record: Option<LayoutRecord>,
    /// Paint of a memoizable subtree, which the next frame can replay.
    /// Frame and index of the subtree's [`PaintRecord`] in the scene.
    pub(super) paint_record: PaintSlot,
}

const SLOT_CONTAINS_VIEWS: u8 = 1 << 0;
const SLOT_HAS_UNRENDERED_VIEWS: u8 = 1 << 1;
const SLOT_KEYED: u8 = 1 << 2;
const SLOT_IS_VIEW: u8 = 1 << 3;
const SLOT_IS_LEAF_DIV: u8 = 1 << 4;
const SLOT_HAS_EXPLICIT_ID: u8 = 1 << 5;
const SLOT_MAY_NEED_CLEANUP: u8 = 1 << 6;
const SLOT_IS_SIMPLE_LEAF: u8 = 1 << 7;

/// Fast dirty-view set avoiding SipHash probes for the common 0- and 1-view frames.
pub(crate) enum DirtyViews<'a> {
    None,
    One(crate::core::entity::EntityId),
    Many(&'a std::collections::HashSet<crate::core::entity::EntityId>),
}

impl<'a> DirtyViews<'a> {
    pub(crate) fn from_set(set: &'a std::collections::HashSet<crate::core::entity::EntityId>) -> Self {
        match set.len() {
            0 => Self::None,
            1 => Self::One(*set.iter().next().unwrap()),
            _ => Self::Many(set),
        }
    }

    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        matches!(self, Self::None)
    }

    #[inline]
    pub(crate) fn contains(&self, id: crate::core::entity::EntityId) -> bool {
        match self {
            Self::None => false,
            Self::One(only) => *only == id,
            Self::Many(set) => set.contains(&id),
        }
    }
}

/// Compact concrete-type tag for hot elements, stored in [`PaintSlot`]'s free
/// padding byte so reconciliation avoids dynamic `TypeId` vtable dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum ElemTag {
    Other = 0,
    Div = 1,
    Text = 2,
    View = 3,
    VirtualList = 4,
    VariableList = 5,
}

/// Frame and index of an element's [`PaintRecord`] in the scene, with bitflags
/// packed into the remaining bytes of the second word.
#[derive(Debug, Clone, Copy)]
pub(super) struct PaintSlot {
    /// 0 when there is no record; scene frames start at 1.
    frame: u64,
    index: u32,
    flags: u8,
    /// Whether `AnyElement::stable_id` has been assigned by layout.
    has_stable_id: bool,
    tag: ElemTag,
}

impl PaintSlot {
    #[inline]
    fn get(&self) -> Option<(u64, u32)> {
        (self.frame != 0).then_some((self.frame, self.index))
    }

    #[inline]
    fn set(&mut self, record: Option<(u64, u32)>) {
        (self.frame, self.index) = record.unwrap_or((0, 0));
    }

    #[inline]
    fn take(&mut self) -> Option<(u64, u32)> {
        let record = self.get();
        self.set(None);
        record
    }

    #[inline]
    pub(super) fn is_keyed(&self) -> bool {
        self.flags & SLOT_KEYED != 0
    }

    #[inline]
    pub(super) fn has_explicit_id(&self) -> bool {
        self.flags & SLOT_HAS_EXPLICIT_ID != 0
    }

    #[inline]
    fn contains_views(&self) -> bool {
        self.flags & SLOT_CONTAINS_VIEWS != 0
    }

    #[inline]
    fn has_unrendered_views(&self) -> bool {
        self.flags & SLOT_HAS_UNRENDERED_VIEWS != 0
    }

    #[inline]
    fn clear_unrendered_views(&mut self) {
        self.flags &= !SLOT_HAS_UNRENDERED_VIEWS;
    }

    #[inline]
    fn is_leaf_div(&self) -> bool {
        self.flags & SLOT_IS_LEAF_DIV != 0
    }

    #[inline]
    fn is_simple_leaf(&self) -> bool {
        self.flags & SLOT_IS_SIMPLE_LEAF != 0
    }

    #[inline]
    fn may_need_cleanup(&self) -> bool {
        self.flags & SLOT_MAY_NEED_CLEANUP != 0
    }

    #[inline]
    fn set_may_need_cleanup(&mut self, need: bool) {
        if need {
            self.flags |= SLOT_MAY_NEED_CLEANUP;
        } else {
            self.flags &= !SLOT_MAY_NEED_CLEANUP;
        }
    }
}

/// Where a memoizable subtree's layout nodes sit in the retained pass. Kept
/// small: every element carries one, and containers hold children inline.
/// The identity it was laid out under is `AnyElement::stable_id`.
struct LayoutRecord {
    epoch: u64,
    /// The subtree's last node, its root's.
    last: NodeId,
    /// The subtree's nodes, in creation order, in [`LayoutNodes`]; its own node
    /// comes last.
    start: u32,
    end: u32,
    text_style: Rc<TextStyle>,
    /// Position under its parent when laid out (`u32::MAX` if > u32::MAX).
    child_index: u32,
    /// No element in the subtree reacts to pointer moves, releases or scrolls,
    /// so dispatch can pass it by.
    pointer_inert: bool,
    /// Every element in the subtree is [`Capabilities::pure`], so its paint can
    /// replay unconditionally when layout and size match.
    paint_pure: bool,
    /// Every element in the subtree has hit regions/overlays determined only by
    /// its layout and redraw-requesting mutations.
    hit_layout_pure: bool,
    /// Every element in the subtree has paint output unchanged when layout,
    /// focus, and redraw state are unchanged.
    state_paint_pure: bool,
}

pub use ops::reconcile;
pub(crate) use ops::refresh_views;

impl AnyElement {
    // Composite builders keep one owned child tree while accessing typed props.
    pub(crate) fn downcast_ref<E: Element>(&self) -> Option<&E> {
        (&*self.inner as &dyn Any).downcast_ref()
    }

    pub(crate) fn downcast_mut<E: Element>(&mut self) -> Option<&mut E> {
        (&mut *self.inner as &mut dyn Any).downcast_mut()
    }

    #[inline]
    fn sync_cleanup_flag(&mut self) {
        let need = !self.pointer_inert() && self.inner.needs_pointer_cleanup();
        self.paint_record.set_may_need_cleanup(need);
    }

    pub fn new<E: Element>(element: E) -> Self {
        let is_view = TypeId::of::<E>() == TypeId::of::<crate::elements::ViewElement>();
        let is_div = TypeId::of::<E>() == TypeId::of::<crate::elements::Div>();
        let is_text = TypeId::of::<E>() == TypeId::of::<crate::elements::Text>();
        let is_virtual_list = TypeId::of::<E>() == TypeId::of::<crate::elements::VirtualList>();
        let is_variable_list = TypeId::of::<E>() == TypeId::of::<crate::elements::VariableList>();
        let is_button = TypeId::of::<E>() == TypeId::of::<crate::advanced_ui::Button>();
        let is_canvas = TypeId::of::<E>() == TypeId::of::<crate::elements::Canvas>();
        let tag = if is_div {
            ElemTag::Div
        } else if is_text {
            ElemTag::Text
        } else if is_view {
            ElemTag::View
        } else if is_virtual_list {
            ElemTag::VirtualList
        } else if is_variable_list {
            ElemTag::VariableList
        } else {
            ElemTag::Other
        };
        let (inner, flags) = ElementBox::new_with_init(element, |inner| {
            // Inspect `E` directly in-place inside the box: no move copy and no vtable calls.
            let has_explicit_id = inner.id().is_some_and(|id| !id.is_ephemeral());
            let keyed = is_view || has_explicit_id;
            let capabilities = inner.capabilities();
            let may_need_cleanup = !capabilities.pointer_inert && inner.needs_pointer_cleanup();
            debug_assert_eq!(
                inner.children().len(),
                inner.children_mut().len(),
                "{} lists children that children_mut leaves out",
                std::any::type_name::<E>()
            );
            let children = inner.children_mut();
            let is_leaf_div = is_div && children.is_empty();
            // `children_mut` lists hidden children too, which may show later.
            let mut contains_views = is_view;
            let mut has_unrendered_views = is_view;
            for child in children.iter() {
                contains_views |= child.paint_record.contains_views();
                has_unrendered_views |= child.paint_record.has_unrendered_views();
            }
            let mut flags = 0u8;
            if contains_views {
                flags |= SLOT_CONTAINS_VIEWS;
            }
            if has_unrendered_views {
                flags |= SLOT_HAS_UNRENDERED_VIEWS;
            }
            if keyed {
                flags |= SLOT_KEYED;
            }
            if is_view {
                flags |= SLOT_IS_VIEW;
            }
            if is_leaf_div {
                flags |= SLOT_IS_LEAF_DIV | SLOT_IS_SIMPLE_LEAF;
            } else if is_button || is_canvas {
                flags |= SLOT_IS_SIMPLE_LEAF;
            }
            if has_explicit_id {
                flags |= SLOT_HAS_EXPLICIT_ID;
            }
            if may_need_cleanup {
                flags |= SLOT_MAY_NEED_CLEANUP;
            }
            flags
        });
        Self {
            inner,
            stable_id: ElementId::ROOT,
            layout_record: None,
            paint_record: PaintSlot {
                frame: 0,
                index: 0,
                flags,
                has_stable_id: false,
                tag,
            },
        }
    }

    /// Reconcile `self` against `previous` in place without swapping them when
    /// they match (`true`). On `false`, `self` has kept descendants/transient
    /// state applied and its view/cleanup flags refreshed.
    #[inline]
    pub(crate) fn reconcile_inner(&mut self, previous: &mut AnyElement) -> bool {
        let tag = self.paint_record.tag;
        if tag != previous.paint_record.tag {
            return false;
        }
        match tag {
            ElemTag::Text => {
                // SAFETY: `ElemTag::Text` is only assigned in `AnyElement::new::<Text>`.
                let next_text =
                    unsafe { self.inner.downcast_ref_unchecked::<crate::elements::Text>() };
                let prev_text =
                    unsafe { previous.inner.downcast_ref_unchecked::<crate::elements::Text>() };
                next_text.same_props_text(prev_text)
            }
            ElemTag::View => {
                // SAFETY: `ElemTag::View` is only assigned in `AnyElement::new::<ViewElement>`.
                let next_view = unsafe {
                    self.inner
                        .downcast_ref_unchecked::<crate::elements::ViewElement>()
                };
                let prev_view = unsafe {
                    previous
                        .inner
                        .downcast_ref_unchecked::<crate::elements::ViewElement>()
                };
                next_view.same_props_view(prev_view)
            }
            ElemTag::Div => {
                let (same, contains_views, has_unrendered) = {
                    // SAFETY: `ElemTag::Div` is only assigned in `AnyElement::new::<Div>`.
                    let next_div =
                        unsafe { self.inner.downcast_mut_unchecked::<crate::elements::Div>() };
                    let prev_div = unsafe {
                        previous
                            .inner
                            .downcast_mut_unchecked::<crate::elements::Div>()
                    };
                    if next_div.reconcile_div(prev_div) {
                        (true, false, false)
                    } else if self.paint_record.is_simple_leaf() {
                        (false, false, false)
                    } else {
                        let mut contains_views = false;
                        let mut has_unrendered = false;
                        for child in next_div.children_slice() {
                            contains_views |= child.paint_record.contains_views();
                            has_unrendered |= child.paint_record.has_unrendered_views();
                        }
                        (false, contains_views, has_unrendered)
                    }
                };
                if same {
                    return true;
                }
                if !self.paint_record.is_simple_leaf() {
                    if contains_views {
                        self.paint_record.flags |= SLOT_CONTAINS_VIEWS;
                    }
                    if !has_unrendered {
                        self.paint_record.clear_unrendered_views();
                    }
                }
                self.sync_cleanup_flag();
                false
            }
            ElemTag::VirtualList => {
                // SAFETY: `ElemTag::VirtualList` is only assigned in `AnyElement::new::<VirtualList>`.
                let next = unsafe {
                    self.inner
                        .downcast_mut_unchecked::<crate::elements::VirtualList>()
                };
                let prev = unsafe {
                    previous
                        .inner
                        .downcast_mut_unchecked::<crate::elements::VirtualList>()
                };
                next.take_previous_rows_from(prev);
                self.sync_cleanup_flag();
                false
            }
            ElemTag::VariableList => {
                // SAFETY: `ElemTag::VariableList` is only assigned in `AnyElement::new::<VariableList>`.
                let next = unsafe {
                    self.inner
                        .downcast_mut_unchecked::<crate::elements::VariableList>()
                };
                let prev = unsafe {
                    previous
                        .inner
                        .downcast_mut_unchecked::<crate::elements::VariableList>()
                };
                next.take_rows_from(prev);
                self.sync_cleanup_flag();
                false
            }
            ElemTag::Other => {
                if reconcile(&mut *self.inner, &mut *previous.inner) {
                    return true;
                }
                if !self.paint_record.is_simple_leaf() {
                    // Reconciled children may have swapped kept views or transient state in.
                    let mut contains_views = false;
                    let mut has_unrendered = false;
                    for child in self.inner.children() {
                        contains_views |= child.paint_record.contains_views();
                        has_unrendered |= child.paint_record.has_unrendered_views();
                    }
                    if contains_views {
                        self.paint_record.flags |= SLOT_CONTAINS_VIEWS;
                    }
                    if !has_unrendered {
                        self.paint_record.clear_unrendered_views();
                    }
                }
                self.sync_cleanup_flag();
                false
            }
        }
    }

    /// Keep `previous` instead of `self` when it lays out and paints the same.
    /// See [`reconcile`].
    #[inline]
    pub fn reconcile(&mut self, previous: &mut AnyElement) -> bool {
        if self.reconcile_inner(previous) {
            std::mem::swap(self, previous);
            true
        } else {
            false
        }
    }

    pub fn style(&self) -> &Style {
        self.inner.style()
    }

    pub fn layout(&mut self, cx: &mut LayoutContext) -> NodeId {
        let index = cx.next_child_index;
        self.layout_at(cx, index)
    }

    pub(super) fn layout_at(&mut self, cx: &mut LayoutContext, index: u64) -> NodeId {
        cx.next_child_index = index + 1;
        let child_idx_u32 = u32::try_from(index).unwrap_or(u32::MAX);
        let id = if !self.paint_record.has_explicit_id() {
            if cx.parent_id_unchanged
                && child_idx_u32 != u32::MAX
                && self.paint_record.has_stable_id
                && let Some(record) = &self.layout_record
                && record.child_index == child_idx_u32
            {
                self.stable_id
            } else if matches!(
                self.paint_record.tag,
                ElemTag::Div | ElemTag::Text | ElemTag::View
            ) {
                ElementId::derived(cx.identity_parent, index, self.kind())
            } else {
                match self.inner.id() {
                    Some(id) if !id.is_ephemeral() => id,
                    _ => ElementId::derived(cx.identity_parent, index, self.kind()),
                }
            }
        } else {
            match self.inner.id() {
                Some(id) if !id.is_ephemeral() => id,
                _ => ElementId::derived(cx.identity_parent, index, self.kind()),
            }
        };
        let id_unchanged = self.paint_record.has_stable_id && self.stable_id == id;
        self.stable_id = id;
        self.paint_record.has_stable_id = true;
        if let Some(node) = self.keep_layout(cx, child_idx_u32, id_unchanged) {
            return node;
        }
        // Laid out again, so what it paints may have changed.
        self.paint_record.set(None);
        match self.paint_record.tag {
            ElemTag::Text => {
                if !id_unchanged {
                    cx.tree_clean = false;
                }
                // SAFETY: `ElemTag::Text` is only assigned in `AnyElement::new::<Text>`.
                let text =
                    unsafe { self.inner.downcast_mut_unchecked::<crate::elements::Text>() };
                if let Some(slot) = text.stable_id_mut() {
                    slot.adopt(id);
                }
                let parent = std::mem::replace(&mut cx.identity_parent, id);
                let parent_unchanged =
                    std::mem::replace(&mut cx.parent_id_unchanged, id_unchanged);
                let next_child_index = std::mem::replace(&mut cx.next_child_index, 0);
                let start = cx.retained.as_ref().map(|pass| pass.cursor());
                let node = text.layout(cx);
                cx.identity_parent = parent;
                cx.parent_id_unchanged = parent_unchanged;
                cx.next_child_index = next_child_index;
                self.layout_record = match (start, &cx.retained) {
                    (Some(start), Some(pass)) => {
                        self.paint_record.set_may_need_cleanup(false);
                        Some(LayoutRecord {
                            epoch: pass.kept.epoch,
                            last: node,
                            start: start as u32,
                            end: pass.cursor() as u32,
                            text_style: Rc::clone(&cx.text_style),
                            child_index: child_idx_u32,
                            pointer_inert: true,
                            paint_pure: true,
                            hit_layout_pure: true,
                            state_paint_pure: true,
                        })
                    }
                    _ => None,
                };
                return node;
            }
            ElemTag::Div => {
                if !id_unchanged {
                    cx.tree_clean = false;
                }
                let parent = std::mem::replace(&mut cx.identity_parent, id);
                let parent_unchanged =
                    std::mem::replace(&mut cx.parent_id_unchanged, id_unchanged);
                let next_child_index = std::mem::replace(&mut cx.next_child_index, 0);
                let start = cx.retained.as_ref().map(|pass| pass.cursor());
                let (node, record, pointer_inert) = {
                    // SAFETY: `ElemTag::Div` is only assigned in `AnyElement::new::<Div>`.
                    let div =
                        unsafe { self.inner.downcast_mut_unchecked::<crate::elements::Div>() };
                    if let Some(slot) = div.stable_id_mut() {
                        slot.adopt(id);
                    }
                    let node = div.layout(cx);
                    match (start, &cx.retained) {
                        (Some(start), Some(pass)) => {
                            let capabilities = div.capabilities();
                            let children = div.children_slice();
                            let (
                                all_memo,
                                all_paint_pure,
                                all_hit_layout_pure,
                                all_state_paint_pure,
                                all_inert,
                            ) = if children.len() >= 64
                                && let Some(flags) = div.cached_child_layout_flags(pass.kept.epoch)
                            {
                                flags
                            } else {
                                let mut memo = true;
                                let mut paint_pure = true;
                                let mut hit_pure = true;
                                let mut state_pure = true;
                                let mut inert = true;
                                for child in children {
                                    if let Some(record) = child.layout_record.as_ref() {
                                        paint_pure &= record.paint_pure;
                                        hit_pure &= record.hit_layout_pure;
                                        state_pure &= record.state_paint_pure;
                                        inert &= record.pointer_inert;
                                    } else {
                                        memo = false;
                                        paint_pure = false;
                                        inert = false;
                                        if hit_pure {
                                            hit_pure = child.hit_layout_pure_subtree();
                                        }
                                        if state_pure {
                                            state_pure = child.state_paint_pure_subtree();
                                        }
                                    }
                                }
                                (memo, paint_pure, hit_pure, state_pure, inert)
                            };
                            let pointer_inert = capabilities.pointer_inert && all_inert;
                            let rec = all_memo.then(|| LayoutRecord {
                                epoch: pass.kept.epoch,
                                last: node,
                                start: start as u32,
                                end: pass.cursor() as u32,
                                text_style: Rc::clone(&cx.text_style),
                                child_index: child_idx_u32,
                                pointer_inert,
                                paint_pure: all_paint_pure,
                                hit_layout_pure: all_hit_layout_pure,
                                state_paint_pure: all_state_paint_pure,
                            });
                            (node, rec, pointer_inert)
                        }
                        _ => (node, None, false),
                    }
                };
                cx.identity_parent = parent;
                cx.parent_id_unchanged = parent_unchanged;
                cx.next_child_index = next_child_index;
                if pointer_inert {
                    self.paint_record.set_may_need_cleanup(false);
                }
                self.layout_record = record;
                return node;
            }
            _ => {}
        }
        if !id_unchanged || !self.inner.hit_layout_pure() {
            cx.tree_clean = false;
        }
        if let Some(slot) = self.inner.stable_id_mut() {
            slot.adopt(id);
        }
        let parent = std::mem::replace(&mut cx.identity_parent, id);
        let parent_unchanged = std::mem::replace(&mut cx.parent_id_unchanged, id_unchanged);
        let next_child_index = std::mem::replace(&mut cx.next_child_index, 0);
        let start = cx.retained.as_ref().map(|pass| pass.cursor());
        let node = self.inner.layout(cx);
        cx.identity_parent = parent;
        cx.parent_id_unchanged = parent_unchanged;
        cx.next_child_index = next_child_index;
        self.layout_record = match (start, &cx.retained) {
            (Some(start), Some(pass)) => {
                let capabilities = self.inner.capabilities();
                let (layout_pure, hit_layout_pure, state_paint_pure) = if capabilities.pure {
                    (true, true, true)
                } else {
                    (
                        self.inner.layout_pure(),
                        self.inner.hit_layout_pure(),
                        self.inner.state_paint_pure(),
                    )
                };
                let children = if self.paint_record.is_simple_leaf() {
                    &[][..]
                } else {
                    self.inner.children()
                };
                let (all_memo, all_paint_pure, all_hit_layout_pure, all_state_paint_pure, all_inert) =
                    if children.len() >= 64
                        && let Some(div) =
                            (&*self.inner as &dyn Any).downcast_ref::<crate::elements::Div>()
                        && let Some(flags) = div.cached_child_layout_flags(pass.kept.epoch)
                    {
                        flags
                    } else {
                        let mut memo = true;
                        let mut paint_pure = true;
                        let mut hit_pure = true;
                        let mut state_pure = true;
                        let mut inert = true;
                        for child in children {
                            if let Some(record) = child.layout_record.as_ref() {
                                paint_pure &= record.paint_pure;
                                hit_pure &= record.hit_layout_pure;
                                state_pure &= record.state_paint_pure;
                                inert &= record.pointer_inert;
                            } else {
                                memo = false;
                                paint_pure = false;
                                inert = false;
                                if hit_pure {
                                    hit_pure = child.hit_layout_pure_subtree();
                                }
                                if state_pure {
                                    state_pure = child.state_paint_pure_subtree();
                                }
                            }
                        }
                        (memo, paint_pure, hit_pure, state_pure, inert)
                    };
                let pointer_inert = capabilities.pointer_inert && all_inert;
                if pointer_inert {
                    self.paint_record.set_may_need_cleanup(false);
                }
                (layout_pure && all_memo).then(|| LayoutRecord {
                    epoch: pass.kept.epoch,
                    last: node,
                    start: start as u32,
                    end: pass.cursor() as u32,
                    text_style: Rc::clone(&cx.text_style),
                    child_index: child_idx_u32,
                    pointer_inert,
                    paint_pure: capabilities.pure && all_paint_pure,
                    hit_layout_pure: hit_layout_pure && all_hit_layout_pure,
                    state_paint_pure: state_paint_pure && all_state_paint_pure,
                })
            }
            _ => None,
        };
        node
    }

    /// The node of a memoizable subtree laid out unchanged in the previous
    /// retained pass, handed back without visiting the subtree. Its nodes must
    /// be the ones this pass reaches next, so the pass keeps them.
    fn keep_layout(
        &mut self,
        cx: &mut LayoutContext,
        child_index: u32,
        id_unchanged: bool,
    ) -> Option<NodeId> {
        let record = self.layout_record.as_mut()?;
        let pass = cx.retained.as_mut()?;
        let (start, end) = (record.start as usize, record.end as usize);
        let kept_start = pass.cursor();
        let node = (pass.kept.epoch == record.epoch
            && id_unchanged
            && (Rc::ptr_eq(&cx.text_style, &record.text_style)
                || *cx.text_style == *record.text_style))
            .then(|| pass.keep_range(start, end, record.last))
            .flatten();
        let Some(node) = node else {
            self.layout_record = None;
            return None;
        };
        // The subtree's nodes now sit where this pass put them. Its descendants'
        // records keep the old places, which only holds while it does not move.
        record.start = kept_start as u32;
        record.end = pass.cursor() as u32;
        record.child_index = child_index;
        if !cx.previous_measured_text.is_empty() {
            for (_, node) in &pass.kept.nodes[kept_start..] {
                if let Some(text) = cx.previous_measured_text.remove(node) {
                    cx.measured_text.insert(*node, text);
                }
            }
        }
        Some(node)
    }

    #[inline]
    fn kind(&self) -> TypeId {
        match self.paint_record.tag {
            ElemTag::Div => TypeId::of::<crate::elements::Div>(),
            ElemTag::Text => TypeId::of::<crate::elements::Text>(),
            ElemTag::View => TypeId::of::<crate::elements::ViewElement>(),
            ElemTag::VirtualList => TypeId::of::<crate::elements::VirtualList>(),
            ElemTag::VariableList => TypeId::of::<crate::elements::VariableList>(),
            ElemTag::Other => (*self.inner).type_id(),
        }
    }

}

pub(crate) fn dispatch_action_to_children(
    children: &mut [AnyElement],
    cx: &mut EventContext,
    action: &ActionId,
) -> ActionOutcome {
    let focused_index = cx.focused_id().and_then(|focused| {
        children
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, child)| child.contains_id(focused).then_some(index))
    });

    if let Some(index) = focused_index {
        let outcome = children[index].dispatch_action(cx, action);
        if outcome.is_handled() {
            return outcome;
        }
    }

    for (index, child) in children.iter_mut().enumerate().rev() {
        if Some(index) == focused_index {
            continue;
        }
        let outcome = child.dispatch_action(cx, action);
        if outcome.is_handled() {
            return outcome;
        }
    }

    ActionOutcome::Ignored
}

impl<E: Element> From<E> for AnyElement {
    fn from(element: E) -> Self {
        AnyElement::new(element)
    }
}
