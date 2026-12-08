//! Pairing freshly built children with the previous ones, by key or position.

use super::AnyElement;
use crate::core::ElementId;
use crate::core::entity::EntityId;
use crate::renderer::text::FastMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum ReconcileKey {
    Id(ElementId),
    View(EntityId),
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
    let min_len = children.len().min(previous.len());
    while index < min_len && children[index].reconcile_key() == previous[index].reconcile_key() {
        same &= children[index].reconcile(&mut previous[index]);
        index += 1;
    }
    if index == children.len() {
        return same;
    }
    // When lengths match, also pair any identical suffix in place so a local swap
    // near the front (e.g. swapping rows 0 and 1 of a 2 000-row list) does not
    // hash the remaining unchanged tail.
    let mut end = children.len();
    if children.len() == previous.len() {
        while end > index && children[end - 1].reconcile_key() == previous[end - 1].reconcile_key()
        {
            end -= 1;
            same &= children[end].reconcile(&mut previous[end]);
        }
        if index == end {
            return same;
        }
    }

    let old_end = if children.len() == previous.len() {
        end
    } else {
        previous.len()
    };
    let remaining = end - index;
    if remaining <= 8 && old_end - index <= 8 {
        // Small middle diff: match on the stack without allocating a HashMap.
        let mut old_keys: [Option<ReconcileKey>; 8] = [None; 8];
        for (slot, old) in old_keys.iter_mut().zip(&previous[index..old_end]) {
            *slot = old.reconcile_key();
        }
        for (at, child) in children[index..end].iter_mut().enumerate() {
            let abs_at = index + at;
            let old = match child.reconcile_key() {
                Some(key) => {
                    // Match the last occurrence first if duplicate keys ever appeared,
                    // mirroring HashMap::collect semantics.
                    let mut found = None;
                    for j in (0..(old_end - index)).rev() {
                        if old_keys[j] == Some(key) {
                            old_keys[j] = None;
                            found = Some(index + j);
                            break;
                        }
                    }
                    found
                }
                None => (abs_at < old_end && old_keys[at].is_none()).then_some(abs_at),
            };
            match old {
                Some(old) => {
                    let kept = child.reconcile(&mut previous[old]);
                    same &= kept && old == abs_at;
                }
                None => same = false,
            }
        }
        return same;
    }

    let old_end = if children.len() == previous.len() {
        end
    } else {
        previous.len()
    };
    let mut keyed = FastMap::with_capacity_and_hasher(old_end - index, Default::default());
    for (offset, old) in previous[index..old_end].iter().enumerate() {
        if let Some(key) = old.reconcile_key() {
            keyed.insert(key, index + offset);
        }
    }
    for (offset, child) in children[index..end].iter_mut().enumerate() {
        let at = index + offset;
        let old = match child.reconcile_key() {
            Some(key) => keyed.remove(&key),
            None => previous
                .get(at)
                .is_some_and(|old| old.reconcile_key().is_none())
                .then_some(at),
        };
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
    /// What pairs this element with the one it replaces when its siblings
    /// move: its explicit id, or the view it shows.
    fn reconcile_key(&self) -> Option<ReconcileKey> {
        if !self.paint_record.is_keyed() {
            return None;
        }
        if self.paint_record.has_explicit_id()
            && let Some(id) = self.inner.id()
            && !id.is_ephemeral()
        {
            return Some(ReconcileKey::Id(id));
        }
        crate::elements::view_element::view_of(&*self.inner).map(ReconcileKey::View)
    }
}
