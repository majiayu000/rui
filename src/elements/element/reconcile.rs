//! Pairing freshly built children with the previous ones, by key or position.

use super::AnyElement;
use crate::core::ElementId;
use crate::core::entity::EntityId;
use crate::elements::{VariableList, VirtualList};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ReconcileKey {
    Id(ElementId),
    View(EntityId),
    // The previous and next lists both hold the allocation throughout pairing.
    List(*const ()),
}

/// Reconcile freshly built `children` with the `previous` ones, as
/// [`AnyElement::reconcile`] does for each pair. Children with a key (an
/// explicit id, or the view they show) pair with the previous child of the same
/// key wherever it was; the others pair by position. Returns true when every
/// child pairs in place and is kept, so the parent can keep `previous` whole.
pub(crate) fn reconcile_children(children: &mut [AnyElement], previous: &mut [AnyElement]) -> bool {
    let mut same = children.len() == previous.len();
    // Pair in place while the keys agree, which is all of a list that did not move.
    let mut index = 0;
    while index < children.len().min(previous.len())
        && children[index].reconcile_key() == previous[index].reconcile_key()
    {
        same &= children[index].reconcile(&mut previous[index]);
        index += 1;
    }
    if index == children.len() {
        return same;
    }
    let key_count = previous[index..]
        .iter()
        .filter(|child| child.paint_record.keyed)
        .count();
    let mut keyed = HashMap::with_capacity(key_count);
    // Repeated views or shared list handles pair in their original order.
    // Only duplicates need links. An explicit element id still keeps its last match.
    let mut next_match = Vec::new();
    for at in (index..previous.len()).rev() {
        match previous[at].reconcile_key() {
            Some(key @ (ReconcileKey::View(_) | ReconcileKey::List(_))) => {
                if let Some(next) = keyed.insert(key, at) {
                    if next_match.is_empty() {
                        next_match.resize(at - index + 1, None);
                    }
                    next_match[at - index] = Some(next);
                }
            }
            Some(key) => {
                keyed.entry(key).or_insert(at);
            }
            None => {}
        }
    }
    for (at, child) in children.iter_mut().enumerate().skip(index) {
        let old = match child.reconcile_key() {
            Some(key) => keyed.remove(&key).inspect(|&old| {
                if let Some(&Some(next)) = next_match.get(old - index) {
                    keyed.insert(key, next);
                }
            }),
            None => previous
                .get(at)
                .is_some_and(|old| old.reconcile_key().is_none())
                .then_some(at),
        };
        if old != Some(at) && (old.is_some() || child.list_handle().is_some()) {
            VariableList::prepare_move(child, false);
        }
        match old {
            Some(old) => {
                let kept = child.reconcile(&mut previous[old]);
                same &= kept && old == at;
            }
            None => same = false,
        }
    }
    same
}

impl AnyElement {
    pub(in crate::elements) fn list_handle(&self) -> Option<*const ()> {
        self.downcast_ref::<VirtualList>()
            .map(VirtualList::handle_key)
            .or_else(|| {
                self.downcast_ref::<VariableList>()
                    .map(VariableList::handle_key)
            })
    }

    pub(in crate::elements) fn has_key_on_path(&self, owner: ElementId) -> bool {
        if self
            .id()
            .is_some_and(|id| !id.is_derived() && !id.is_ephemeral())
        {
            return self.contains_id(owner);
        }
        self.children()
            .iter()
            .any(|child| child.has_key_on_path(owner))
    }

    /// Explicit IDs take precedence over a list handle or the view being shown.
    fn reconcile_key(&self) -> Option<ReconcileKey> {
        if !self.paint_record.keyed {
            return None;
        }
        let id = self.inner.id().filter(|id| !id.is_ephemeral());
        if id.is_none_or(ElementId::is_derived)
            && let Some(key) = self.list_handle()
        {
            return Some(ReconcileKey::List(key));
        }
        id.map(ReconcileKey::Id).or_else(|| {
            crate::elements::view_element::view_of(&*self.inner).map(ReconcileKey::View)
        })
    }
}
