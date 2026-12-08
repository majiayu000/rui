//! Layout: the context elements lay out in, kept layout nodes, measured text
//! and the conversion from [`Style`] to taffy.

use super::*;
use crate::core::SharedStr;
use crate::renderer::text::FastMap;
use smallvec::SmallVec;


#[path = "layout_style.rs"]
mod layout_style;
#[path = "layout_text.rs"]
mod layout_text;
pub use layout_style::style_to_taffy;
pub(crate) use layout_style::style_dimension_or;
use layout_style::{style_to_taffy_with_size, taffy_style_matches};
pub(crate) use layout_text::{RichLines, RichWrapRequest, TextWrapRequest, WrappedLines};
pub(super) use layout_text::MeasuredText;
use layout_text::OwnedNodes;
/// Source of [`LayoutNodes`] epochs: a new one whenever the kept nodes are
/// started over, so layout recorded against old nodes is never reused.
static NEXT_LAYOUT_EPOCH: AtomicU64 = AtomicU64::new(1);

fn next_layout_epoch() -> u64 {
    NEXT_LAYOUT_EPOCH.fetch_add(1, Ordering::Relaxed)
}

/// Layout context passed during layout phase
pub struct LayoutContext<'a> {
    pub(crate) taffy: &'a mut TaffyTree<ElementId>,
    pub(crate) available_space: Size,
    pub(crate) focused: Option<ElementId>,
    text_measurer: LayoutTextMeasurer<'a>,
    pub(super) retained: Option<RetainedPass<'a>>,
    /// Text style inherited by the element being laid out. Shared, so layout
    /// records can keep the one they were laid out with cheaply.
    pub(super) text_style: Rc<TextStyle>,
    /// Wrapped text in this pass, measured by taffy in [`Self::compute_layout`].
    pub(super) measured_text: FastMap<NodeId, MeasuredText>,
    /// Wrapped text of the previous retained pass, to dirty nodes whose text
    /// changed while their taffy style did not.
    pub(super) previous_measured_text: FastMap<NodeId, MeasuredText>,
    /// Identity of the element whose children are being laid out.
    pub(crate) identity_parent: ElementId,
    /// Position the next child laid out under `identity_parent` takes.
    pub(super) next_child_index: u64,
    /// Whether `identity_parent` is unchanged since the parent's previous layout.
    pub(crate) parent_id_unchanged: bool,
    /// Whether an element computed a detached subtree during this pass.
    subtree_computed: bool,
    /// True while this retained pass kept every node and element layout unchanged.
    pub(crate) tree_clean: bool,
}

#[derive(Debug)]
/// Layout nodes kept from one frame to the next.
///
/// A retained layout pass hands each element the nodes the element with the same
/// identity created in the previous pass, in creation order, and only restyles or
/// rewires them when their style or children changed. Taffy then dirties just those
/// nodes and their ancestors, so unchanged subtrees keep their cached layout, also
/// when they moved: a scrolled list's rows keep their nodes. A change of tree shape
/// costs more restyling but stays correct: every node's style and children are
/// still written.
pub struct LayoutNodes {
    /// Nodes of the last pass in creation order, each with the element that made it.
    pub(super) nodes: Vec<(ElementId, NodeId)>,
    /// Emptied storage of the pass before, reused so a pass does not allocate it.
    spare_nodes: Vec<(ElementId, NodeId)>,
    spare_owners: FastMap<ElementId, OwnedNodes>,
    spare_claimed: Vec<bool>,
    /// Changes whenever `nodes` are started over.
    pub(super) epoch: u64,
    /// Node count of the tree after the last retained pass. Anything else means the
    /// tree was changed outside a retained pass and the kept ids are stale.
    tree_node_count: usize,
    last_computed: Option<(NodeId, taffy::Size<AvailableSpace>)>,
    measured_text: FastMap<NodeId, MeasuredText>,
}

impl Default for LayoutNodes {
    fn default() -> Self {
        Self {
            nodes: Vec::new(),
            spare_nodes: Vec::new(),
            spare_owners: FastMap::default(),
            spare_claimed: Vec::new(),
            epoch: next_layout_epoch(),
            tree_node_count: 0,
            last_computed: None,
            measured_text: FastMap::default(),
        }
    }
}

impl LayoutNodes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Nodes created in the last retained pass.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
}

pub(super) struct RetainedPass<'a> {
    /// Collects this pass's nodes.
    pub(super) kept: &'a mut LayoutNodes,
    /// Nodes of the previous pass in creation order.
    pub(super) previous: Vec<(ElementId, NodeId)>,
    /// Which of `previous` this pass reused.
    claimed: Vec<bool>,
    /// Highest `index + 1` claimed so far, so `start >= max_claimed` skips scanning `claimed`.
    max_claimed: usize,
    /// Total count of claimed nodes, so `claimed_count == previous.len()` skips removal scan.
    claimed_count: usize,
    /// Where the next element's nodes most likely are in `previous`: right after
    /// the last ones reused, as long as the tree keeps its order.
    next: usize,
    /// `previous` by the element that made each node, built the first time an
    /// element's nodes are not at `next`.
    owners: FastMap<ElementId, OwnedNodes>,
    owners_built: bool,
}

impl<'a> RetainedPass<'a> {
    fn new(kept: &'a mut LayoutNodes) -> Self {
        let previous = std::mem::replace(&mut kept.nodes, std::mem::take(&mut kept.spare_nodes));
        kept.nodes.reserve(previous.len());
        let mut claimed = std::mem::take(&mut kept.spare_claimed);
        claimed.resize(previous.len(), false);
        let owners = std::mem::take(&mut kept.spare_owners);
        Self {
            kept,
            previous,
            claimed,
            max_claimed: 0,
            claimed_count: 0,
            next: 0,
            owners,
            owners_built: false,
        }
    }

    /// Where the next node of this pass goes in [`LayoutNodes::nodes`].
    pub(super) fn cursor(&self) -> usize {
        self.kept.nodes.len()
    }

    /// The first node `owner` made in the previous pass that this pass has not
    /// reused yet.
    fn take_previous(&mut self, owner: ElementId) -> Option<NodeId> {
        if self.previous.is_empty() {
            return None;
        }
        let index = match self.previous.get(self.next) {
            Some((made_by, _)) if *made_by == owner && !self.claimed[self.next] => self.next,
            _ => self.find(owner)?,
        };
        self.claimed[index] = true;
        self.max_claimed = self.max_claimed.max(index + 1);
        self.claimed_count += 1;
        self.next = index + 1;
        Some(self.previous[index].1)
    }

    fn find(&mut self, owner: ElementId) -> Option<usize> {
        if !self.owners_built {
            self.owners_built = true;
            for (index, (made_by, _)) in self.previous.iter().enumerate() {
                self.owners.entry(*made_by).or_default().push(index as u32);
            }
        }
        let claimed = &self.claimed;
        self.owners
            .get(&owner)?
            .iter()
            .map(|index| *index as usize)
            .find(|index| !claimed[*index])
    }

    fn push(&mut self, owner: ElementId, node: NodeId) {
        self.kept.nodes.push((owner, node));
    }

    /// Reuse the previous pass's nodes `start..end`, in order, when they are a
    /// subtree that ends with `last`: a subtree's nodes are made together, its
    /// root's last, so they are when `last` still sits at the end. Not when one
    /// was reused already. Returns `last`.
    pub(super) fn keep_range(&mut self, start: usize, end: usize, last: NodeId) -> Option<NodeId> {
        if start >= end || end > self.previous.len() || self.previous[end - 1].1 != last {
            return None;
        }
        if start < self.max_claimed && self.claimed[start..end].iter().any(|claimed| *claimed) {
            return None;
        }
        self.claimed[start..end].fill(true);
        self.max_claimed = self.max_claimed.max(end);
        self.claimed_count += end - start;
        self.kept.nodes.extend_from_slice(&self.previous[start..end]);
        self.next = end;
        Some(last)
    }

    /// Fast path to claim `expected_node` when it sits next for `owner`.
    fn claim_expected(&mut self, owner: ElementId, expected_node: NodeId) -> bool {
        if let Some((made_by, node)) = self.previous.get(self.next)
            && *made_by == owner
            && *node == expected_node
            && !self.claimed[self.next]
        {
            let index = self.next;
            self.claimed[index] = true;
            self.max_claimed = self.max_claimed.max(index + 1);
            self.claimed_count += 1;
            self.next = index + 1;
            self.kept.nodes.push((owner, expected_node));
            return true;
        }
        false
    }

    /// Whether every node from `previous` was reused.
    #[inline]
    fn all_claimed(&self) -> bool {
        self.claimed_count == self.previous.len()
    }

    /// Remove nodes the previous pass had and this one did not reuse.
    fn finish(self, taffy: &mut TaffyTree<ElementId>) -> &'a mut LayoutNodes {
        let Self {
            kept,
            mut previous,
            mut claimed,
            claimed_count,
            mut owners,
            ..
        } = self;
        if claimed_count < previous.len() {
            kept.last_computed = None;
            for ((_, node), claimed) in previous.iter().zip(&claimed) {
                if !claimed {
                    let _ = taffy.remove(*node);
                }
            }
        }
        previous.clear();
        claimed.clear();
        owners.clear();
        kept.spare_nodes = previous;
        kept.spare_claimed = claimed;
        kept.spare_owners = owners;
        kept.tree_node_count = taffy.total_node_count();
        kept
    }
}

/// Where a layout pass gets its text measurement cache from.
///
/// Frame-driving callers hold one cache across frames and pass it in as
/// [`LayoutTextMeasurer::Borrowed`], so measurements survive between frames.
/// One-off layout passes own a throwaway cache instead.
enum LayoutTextMeasurer<'a> {
    Owned(Box<TextMeasureCache>),
    Borrowed(&'a mut TextMeasureCache),
}

thread_local! {
    static DEFAULT_TEXT_STYLE: Rc<TextStyle> = Rc::default();
}

fn default_text_style() -> Rc<TextStyle> {
    DEFAULT_TEXT_STYLE.with(Rc::clone)
}

impl<'a> LayoutContext<'a> {
    pub fn new(taffy: &'a mut TaffyTree<ElementId>, available_space: Size) -> Self {
        Self::with_measurer(
            taffy,
            available_space,
            LayoutTextMeasurer::Owned(Box::default()),
            None,
        )
    }

    fn with_measurer(
        taffy: &'a mut TaffyTree<ElementId>,
        available_space: Size,
        text_measurer: LayoutTextMeasurer<'a>,
        retained: Option<RetainedPass<'a>>,
    ) -> Self {
        let tree_clean = retained.is_some();
        Self {
            taffy,
            available_space,
            focused: None,
            text_measurer,
            retained,
            text_style: default_text_style(),
            measured_text: FastMap::default(),
            previous_measured_text: FastMap::default(),
            identity_parent: ElementId::ROOT,
            next_child_index: 0,
            parent_id_unchanged: true,
            subtree_computed: false,
            tree_clean,
        }
    }

    /// A pass that reuses the nodes `kept` from the previous pass over `taffy`.
    /// Call [`Self::finish`] once the root is laid out.
    pub fn retained(
        taffy: &'a mut TaffyTree<ElementId>,
        available_space: Size,
        text_measurer: &'a mut TextMeasureCache,
        kept: &'a mut LayoutNodes,
    ) -> Self {
        if kept.tree_node_count != taffy.total_node_count()
            || kept
                .nodes
                .last()
                .is_some_and(|(_, node)| taffy.style(*node).is_err())
        {
            taffy.clear();
            kept.nodes.clear();
            kept.measured_text.clear();
            kept.last_computed = None;
            kept.epoch = next_layout_epoch();
        }
        let previous_measured_text = std::mem::take(&mut kept.measured_text);
        let mut cx = Self::with_measurer(
            taffy,
            available_space,
            LayoutTextMeasurer::Borrowed(text_measurer),
            Some(RetainedPass::new(kept)),
        );
        // Most passes measure the same texts as the last.
        cx.measured_text.reserve(previous_measured_text.len());
        cx.previous_measured_text = previous_measured_text;
        cx
    }

    /// End a retained pass, dropping nodes this pass did not reuse.
    ///
    /// Wrapped text is only measured by [`Self::compute_layout`], which also
    /// finishes the pass.
    pub fn finish(mut self) {
        if let Some(pass) = self.retained.take() {
            let kept = pass.finish(self.taffy);
            kept.last_computed = None;
            kept.measured_text = std::mem::take(&mut self.measured_text);
        }
    }

    /// Finish the pass and lay out the tree under `root`, measuring wrapped text
    /// against the width its parent offers it.
    pub fn compute_layout(
        self,
        root: NodeId,
        available_space: taffy::Size<AvailableSpace>,
    ) -> taffy::TaffyResult<()> {
        self.compute_layout_with_status(root, available_space)
            .map(|_| ())
    }

    /// Finish the pass, compute layout if dirty, and return whether the entire
    /// retained tree and every pure element's layout stayed completely unchanged.
    pub(crate) fn compute_layout_with_status(
        mut self,
        root: NodeId,
        available_space: taffy::Size<AvailableSpace>,
    ) -> taffy::TaffyResult<bool> {
        let subtree_computed = self.subtree_computed;
        let all_claimed = self.retained.as_ref().is_some_and(RetainedPass::all_claimed);
        let mut kept = self.retained.take().map(|pass| pass.finish(self.taffy));
        let clean_root = kept
            .as_ref()
            .is_some_and(|k| k.last_computed == Some((root, available_space)))
            && !self.taffy.dirty(root).unwrap_or(true);
        if !clean_root {
            self.compute_subtree(root, available_space)?;
        }
        if !self.measured_text.is_empty() {
            let measurer = match &mut self.text_measurer {
                LayoutTextMeasurer::Owned(cache) => cache,
                LayoutTextMeasurer::Borrowed(cache) => &mut **cache,
            };
            let font_gen = measurer.current_font_generation();
            let break_all = !clean_root || subtree_computed;
            for (node, text) in &self.measured_text {
                if break_all || text.needs_lines() {
                    text.break_lines(
                        measurer,
                        self.taffy.unrounded_layout(*node).size.width,
                        font_gen,
                    );
                }
            }
        }
        if let Some(kept) = &mut kept {
            kept.last_computed = Some((root, available_space));
            kept.measured_text = std::mem::take(&mut self.measured_text);
        }
        Ok(self.tree_clean && all_claimed && clean_root && !subtree_computed)
    }

    /// Measure a subtree without ending the retained pass. Final root layout
    /// remains responsible for reclamation and final wrapped-text geometry.
    pub(crate) fn compute_subtree(
        &mut self,
        root: NodeId,
        available_space: taffy::Size<AvailableSpace>,
    ) -> taffy::TaffyResult<()> {
        self.subtree_computed = true;
        self.tree_clean = false;
        let measured = &self.measured_text;
        if measured.is_empty() {
            self.taffy.compute_layout(root, available_space)?;
        } else {
            let measurer = match &mut self.text_measurer {
                LayoutTextMeasurer::Owned(cache) => cache,
                LayoutTextMeasurer::Borrowed(cache) => &mut **cache,
            };
            self.taffy.compute_layout_with_measure(
                root,
                available_space,
                |known, available, node, _, _| {
                    let Some(text) = measured.get(&node) else {
                        return taffy::Size::ZERO;
                    };
                    let width = known.width.unwrap_or(match available.width {
                        AvailableSpace::Definite(width) => width,
                        AvailableSpace::MinContent => 0.0,
                        AvailableSpace::MaxContent => f32::INFINITY,
                    });
                    let wrapped = text.size(measurer, width);
                    taffy::Size {
                        width: known.width.unwrap_or(wrapped.width),
                        height: known.height.unwrap_or(wrapped.height),
                    }
                },
            )?;
        }
        Ok(())
    }

    /// Text style the element being laid out inherits.
    pub fn text_style(&self) -> &TextStyle {
        &self.text_style
    }

    /// Run `f` with `refinement` applied over the inherited text style.
    pub fn with_text_style<R>(
        &mut self,
        refinement: &TextStyleRefinement,
        f: impl FnOnce(&mut Self) -> R,
    ) -> R {
        if refinement.is_empty() {
            return f(self);
        }
        let inherited = Rc::new(self.text_style.refined(refinement));
        let parent = std::mem::replace(&mut self.text_style, inherited);
        let result = f(self);
        self.text_style = parent;
        result
    }

    /// Lay out `child` as the child at `index` of the element being laid out,
    /// instead of at the next position. For elements that build only some of
    /// their children, such as the rows in view, so each keeps its identity.
    pub fn layout_child_at(&mut self, index: u64, child: &mut AnyElement) -> NodeId {
        child.layout_at(self, index)
    }

    /// A layout node without children.
    pub fn new_leaf(&mut self, style: taffy::Style) -> taffy::TaffyResult<NodeId> {
        self.new_with_children(style, &[])
    }

    /// Like [`Self::new_leaf`], comparing directly against `&Style` on retained
    /// hits so no `taffy::Style` is constructed when unchanged.
    pub(crate) fn new_leaf_with_style(
        &mut self,
        style: &Style,
        size_override: Option<taffy::Size<Dimension>>,
    ) -> taffy::TaffyResult<NodeId> {
        self.new_with_children_style(style, size_override, &[])
    }

    /// A leaf measured by taffy as text wrapped to the width it is offered.
    /// `lines` receives the final lines in [`Self::compute_layout`].
    pub(crate) fn new_wrapped_text_leaf_style(
        &mut self,
        style: &Style,
        request: TextWrapRequest,
        lines: WrappedLines,
    ) -> taffy::TaffyResult<NodeId> {
        *lines.borrow_mut() = None;
        self.new_measured_text_leaf_style(
            style,
            MeasuredText::Plain {
                request,
                lines,
                last_broken: Cell::new(None),
            },
        )
    }

    /// A leaf measured by taffy as rich text wrapped to the width it is
    /// offered. `lines` receives the final lines in [`Self::compute_layout`].
    pub(crate) fn new_rich_text_leaf_style(
        &mut self,
        style: &Style,
        request: RichWrapRequest,
        lines: RichLines,
    ) -> taffy::TaffyResult<NodeId> {
        *lines.borrow_mut() = None;
        self.new_measured_text_leaf_style(
            style,
            MeasuredText::Rich {
                request,
                lines,
                last_broken: Cell::new(None),
            },
        )
    }

    fn new_measured_text_leaf_style(
        &mut self,
        style: &Style,
        text: MeasuredText,
    ) -> taffy::TaffyResult<NodeId> {
        let node = self.reuse_or_create_style(style, None, &[])?;
        let previous = self.previous_measured_text.remove(&node);
        if let Some(previous) = previous
            && previous.same_request(&text)
        {
            text.copy_cached_hash_from(&previous);
        } else {
            self.tree_clean = false;
            self.taffy.mark_dirty(node)?;
        }
        self.measured_text.insert(node, text);
        Ok(node)
    }

    /// Current retained pass epoch, or `0` for non-retained passes.
    #[inline]
    pub(crate) fn retained_epoch(&self) -> u64 {
        self.retained.as_ref().map_or(0, |pass| pass.kept.epoch)
    }

    /// Whether the previous retained pass recorded no wrapped/rich measured text.
    #[inline]
    pub(crate) fn previous_measured_text_is_empty(&self) -> bool {
        self.previous_measured_text.is_empty()
    }

    /// Inherited text style pointer for chunk equivalence checks.
    #[inline]
    pub(crate) fn text_style_rc(&self) -> &Rc<TextStyle> {
        &self.text_style
    }

    /// Keep a contiguous chunk `start..end` of retained nodes ending at `last`,
    /// advancing `next_child_index` to `end_child_index`.
    #[inline]
    pub(crate) fn keep_chunk_range(
        &mut self,
        start: usize,
        end: usize,
        last: NodeId,
        end_child_index: u64,
    ) -> bool {
        let Some(pass) = self.retained.as_mut() else {
            return false;
        };
        if pass.cursor() != start || pass.keep_range(start, end, last).is_none() {
            return false;
        }
        self.next_child_index = end_child_index;
        true
    }

    /// Reuse `expected_node` without restyling or scanning `child_count` children
    /// when the caller knows neither its style nor its `NodeId` child list changed
    /// since `expected_node` was updated in `expected_epoch`.
    pub(crate) fn reuse_unchanged_container(
        &mut self,
        expected_node: NodeId,
        expected_epoch: u64,
        child_count: usize,
    ) -> Option<NodeId> {
        let pass = self.retained.as_mut()?;
        if expected_epoch == 0
            || pass.kept.epoch != expected_epoch
            || self.taffy.child_count(expected_node) != child_count
            || (!self.previous_measured_text.is_empty()
                && self.previous_measured_text.contains_key(&expected_node))
        {
            return None;
        }
        pass.claim_expected(self.identity_parent, expected_node)
            .then_some(expected_node)
    }

    /// A layout node with `children`, reused from the previous pass when retained.
    pub fn new_with_children(
        &mut self,
        style: taffy::Style,
        children: &[NodeId],
    ) -> taffy::TaffyResult<NodeId> {
        let node = self.reuse_or_create(style, children)?;
        // A node that was wrapped text last pass keeps its measured size cached.
        if !self.previous_measured_text.is_empty()
            && self.previous_measured_text.remove(&node).is_some()
        {
            self.tree_clean = false;
            self.taffy.mark_dirty(node)?;
        }
        Ok(node)
    }

    /// Like [`Self::new_with_children`], comparing directly against `&Style` on
    /// retained hits without constructing a temporary `taffy::Style`.
    pub(crate) fn new_with_children_style(
        &mut self,
        style: &Style,
        size_override: Option<taffy::Size<Dimension>>,
        children: &[NodeId],
    ) -> taffy::TaffyResult<NodeId> {
        let node = self.reuse_or_create_style(style, size_override, children)?;
        if !self.previous_measured_text.is_empty()
            && self.previous_measured_text.remove(&node).is_some()
        {
            self.tree_clean = false;
            self.taffy.mark_dirty(node)?;
        }
        Ok(node)
    }

    fn reuse_or_create_style(
        &mut self,
        style: &Style,
        size_override: Option<taffy::Size<Dimension>>,
        children: &[NodeId],
    ) -> taffy::TaffyResult<NodeId> {
        let Some(pass) = self.retained.as_mut() else {
            self.tree_clean = false;
            let taffy_style = style_to_taffy_with_size(style, size_override);
            return if children.is_empty() {
                self.taffy.new_leaf(taffy_style)
            } else {
                self.taffy.new_with_children(taffy_style, children)
            };
        };
        let owner = self.identity_parent;
        let Some(node) = pass.take_previous(owner) else {
            self.tree_clean = false;
            let taffy_style = style_to_taffy_with_size(style, size_override);
            let node = if children.is_empty() {
                self.taffy.new_leaf(taffy_style)?
            } else if pass.previous.is_empty() {
                self.taffy.new_with_children(taffy_style, children)?
            } else {
                let node = self.taffy.new_leaf(taffy_style)?;
                self.taffy.set_children(node, children)?;
                node
            };
            pass.push(owner, node);
            return Ok(node);
        };
        pass.push(owner, node);
        if !taffy_style_matches(self.taffy.style(node)?, style, size_override) {
            self.tree_clean = false;
            self.taffy
                .set_style(node, style_to_taffy_with_size(style, size_override))?;
        }
        let same_children = self.taffy.child_count(node) == children.len()
            && children
                .iter()
                .enumerate()
                .all(|(index, child)| self.taffy.child_at_index(node, index).ok() == Some(*child));
        if !same_children {
            self.tree_clean = false;
            self.taffy.set_children(node, children)?;
        }
        Ok(node)
    }

    fn reuse_or_create(
        &mut self,
        style: taffy::Style,
        children: &[NodeId],
    ) -> taffy::TaffyResult<NodeId> {
        let Some(pass) = self.retained.as_mut() else {
            self.tree_clean = false;
            return self.taffy.new_with_children(style, children);
        };
        // Nodes belong to the element being laid out.
        let owner = self.identity_parent;
        let Some(node) = pass.take_previous(owner) else {
            self.tree_clean = false;
            // `set_children`, unlike `new_with_children`, detaches each child from
            // the parent it had last pass, which that parent may still list.
            let node = self.taffy.new_leaf(style)?;
            if !children.is_empty() {
                self.taffy.set_children(node, children)?;
            }
            pass.push(owner, node);
            return Ok(node);
        };
        pass.push(owner, node);
        if *self.taffy.style(node)? != style {
            self.tree_clean = false;
            self.taffy.set_style(node, style)?;
        }
        let same_children = self.taffy.child_count(node) == children.len()
            && children
                .iter()
                .enumerate()
                .all(|(index, child)| self.taffy.child_at_index(node, index).ok() == Some(*child));
        if !same_children {
            self.tree_clean = false;
            self.taffy.set_children(node, children)?;
        }
        Ok(node)
    }

    /// Layout against a text measurement cache owned by the caller, so cached
    /// metrics outlive this single layout pass.
    pub fn with_text_measurer(
        taffy: &'a mut TaffyTree<ElementId>,
        available_space: Size,
        text_measurer: &'a mut TextMeasureCache,
    ) -> Self {
        Self::with_measurer(
            taffy,
            available_space,
            LayoutTextMeasurer::Borrowed(text_measurer),
            None,
        )
    }

    pub fn text_measurer(&mut self) -> &mut TextMeasureCache {
        match &mut self.text_measurer {
            LayoutTextMeasurer::Owned(cache) => cache,
            LayoutTextMeasurer::Borrowed(cache) => cache,
        }
    }
}

