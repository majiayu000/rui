//! Running child views' queued listener updates before a frame works out what
//! to render, so an entity one updates reaches every view that reads it in
//! that frame (#341).

use super::AppContext;
use crate::core::entity::EntityId;
use crate::core::view::DirtyViews;
use std::collections::HashSet;

impl AppContext {
    /// Apply the queued listener updates of the child views this window has
    /// pending, and of any view those updates notify in turn. What they change
    /// joins the window's pending notifications; the views render later.
    pub(crate) fn apply_child_view_updates(&mut self) {
        let mut applied = HashSet::<EntityId>::new();
        loop {
            let next: Vec<EntityId> = self
                .frame
                .pending_updates
                .iter()
                .copied()
                .filter(|id| self.child_views.contains_key(id) && !applied.contains(id))
                .collect();
            if next.is_empty() {
                return;
            }
            for id in next {
                applied.insert(id);
                if self.apply_child_listeners(id) {
                    self.flush_effects();
                }
            }
        }
    }

    /// Observers may have queued listeners after the first pass. Finish those
    /// before any placement renders, leaving events from render for the next frame.
    pub(crate) fn apply_listeners_before_render(&mut self, dirty: &DirtyViews) -> Vec<EntityId> {
        if dirty.is_empty() || self.notified_views.borrow().is_empty() {
            return Vec::new();
        }
        // These notifications still belong to the next frame. Only revisit
        // listeners queued since the previous round, in their arrival order.
        let mut notified = self.notified_views.take();
        let mut start = 0;
        let mut apply = |app: &mut Self| {
            notified.append(&mut app.notified_views.borrow_mut());
            for &id in &notified[start..] {
                if dirty.contains(&id) {
                    app.apply_child_listeners(id);
                }
            }
            start = notified.len();
            // A listener may call another view's listener without emitting an event.
            !app.notified_views.borrow().is_empty()
        };
        apply(self);
        self.flush_effects_and_updates(apply);
        notified
    }

    /// A clean view's listener and any queued during render still need a frame.
    /// Preserve the original order for observers in the next prepare pass.
    pub(crate) fn defer_view_listeners(&mut self, dirty: &DirtyViews, mut before: Vec<EntityId>) {
        let mut queued = self.notified_views.borrow_mut();
        let clean = before.iter().filter(|id| !dirty.contains(id));
        for &id in clean.chain(queued.iter()) {
            if self.child_views.contains_key(&id) {
                self.frame.pending_updates.insert(id);
            }
        }
        if !before.is_empty() {
            before.append(&mut queued);
            *queued = before;
        }
    }

    fn apply_child_listeners(&mut self, id: EntityId) -> bool {
        let Some(mut view) = self.child_views.remove(&id) else {
            return false;
        };
        view.apply_updates(self);
        // A released view must drop its subscriptions before dispatch.
        self.restore_child_view(id, view);
        true
    }
}
