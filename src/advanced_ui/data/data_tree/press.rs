use super::{DataTree, StableId};

impl crate::advanced_ui::transient::PressState for DataTree {
    fn press_state(
        &mut self,
    ) -> (
        StableId,
        &mut crate::advanced_ui::state::InteractionState,
        Option<&mut crate::advanced_ui::state::IndexedInteractionState>,
    ) {
        (self.id, &mut self.state, Some(&mut self.indexed_state))
    }

    fn same_item(&self, previous: &Self, index: usize) -> bool {
        let (Some(new), Some(old)) = (self.visible_item_at(index), previous.visible_item_at(index))
        else {
            return false;
        };
        // Values are unique across the whole tree. Automatic ids are assigned
        // during layout, so only app-provided ids can be compared here.
        let explicit_id = |id: StableId| id.is_explicit().then_some(id);
        let (item, prior) = (new.item, old.item);
        new.depth == old.depth
            && item.can_activate()
            && item.value == prior.value
            && item.label == prior.label
            && explicit_id(item.id) == explicit_id(prior.id)
            && item.children.is_empty() == prior.children.is_empty()
            && (item.children.is_empty() || item.expanded == prior.expanded)
    }
}
