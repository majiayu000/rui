//! Root layout and focus handoff into the shared layout context.
use super::*;

impl FramePipeline {
    pub fn layout_root<E>(
        root: &mut E,
        taffy: &mut TaffyTree<ElementId>,
        viewport_size: Size,
    ) -> Result<Bounds, FramePipelineError>
    where
        E: Element,
    {
        let mut text_measurer = TextMeasureCache::new();
        Self::layout_root_with_text_measurer(root, taffy, &mut text_measurer, viewport_size)
    }

    /// [`Self::layout_root_with_text_measurer`] keeping the layout tree across
    /// frames: nodes are reused from the previous pass and only changed ones are
    /// restyled, so taffy recomputes just the dirty parts. `taffy` and `nodes` must
    /// be kept together from frame to frame.
    pub fn layout_root_retained<E>(
        root: &mut E,
        taffy: &mut TaffyTree<ElementId>,
        nodes: &mut LayoutNodes,
        text_measurer: &mut TextMeasureCache,
        viewport_size: Size,
    ) -> Result<Bounds, FramePipelineError>
    where
        E: Element,
    {
        Self::layout_root_retained_with_focus(
            root,
            taffy,
            nodes,
            text_measurer,
            viewport_size,
            &mut None,
        )
    }

    pub(crate) fn layout_root_retained_with_focus<E: Element>(
        root: &mut E,
        taffy: &mut TaffyTree<ElementId>,
        nodes: &mut LayoutNodes,
        text_measurer: &mut TextMeasureCache,
        viewport_size: Size,
        focused: &mut Option<ElementId>,
    ) -> Result<Bounds, FramePipelineError> {
        Self::layout_root_in(
            root,
            taffy,
            Some(nodes),
            text_measurer,
            viewport_size,
            focused,
        )
    }

    pub fn layout_root_with_text_measurer<E>(
        root: &mut E,
        taffy: &mut TaffyTree<ElementId>,
        text_measurer: &mut TextMeasureCache,
        viewport_size: Size,
    ) -> Result<Bounds, FramePipelineError>
    where
        E: Element,
    {
        Self::layout_root_in(root, taffy, None, text_measurer, viewport_size, &mut None)
    }

    fn layout_root_in<E: Element>(
        root: &mut E,
        taffy: &mut TaffyTree<ElementId>,
        mut nodes: Option<&mut LayoutNodes>,
        text_measurer: &mut TextMeasureCache,
        viewport_size: Size,
        focused: &mut Option<ElementId>,
    ) -> Result<Bounds, FramePipelineError> {
        text_measurer.begin_frame();
        // A new sibling can change the shared height of a list elsewhere in
        // the tree. Allow one correction per viewport, then settle focus.
        let mut pass = 0;
        let mut viewports = 0;
        let mut confirm_focus = false;
        loop {
            let mut cx = match nodes.as_deref_mut() {
                Some(nodes) => LayoutContext::retained(taffy, viewport_size, text_measurer, nodes),
                None => {
                    taffy.clear();
                    LayoutContext::with_text_measurer(taffy, viewport_size, text_measurer)
                }
            };
            cx.focused = *focused;
            cx.confirm_list_focus = confirm_focus;
            let root_node = root.layout(&mut cx);
            *focused = cx.focused;
            let lists = std::mem::take(&mut cx.list_viewports);
            viewports = viewports.max(lists.len());
            for list in &lists {
                list.fit_parent(cx.taffy);
            }
            Self::compute_root_layout(cx, root_node, viewport_size)?;
            // Decide after every sibling has reported its actual height.
            for list in &lists {
                list.measure(taffy);
            }
            let resize = pass < viewports && lists.iter().any(|list| list.needs_layout());
            let changed = resize || lists.iter().any(|list| list.confirm_focus);
            let mut new_request = false;
            for list in lists {
                new_request |= list.finish(changed);
            }
            // A row callback can reveal another sibling on the next pass.
            confirm_focus = !resize && (!new_request || pass >= viewports);
            pass += 1;
            if !changed {
                return Self::root_bounds(taffy, root_node);
            }
        }
    }

    fn compute_root_layout(
        layout_cx: LayoutContext<'_>,
        root_node: NodeId,
        viewport_size: Size,
    ) -> Result<(), FramePipelineError> {
        layout_cx
            .compute_layout(
                root_node,
                taffy::Size {
                    width: AvailableSpace::Definite(viewport_size.width),
                    height: AvailableSpace::Definite(viewport_size.height),
                },
            )
            .map_err(|err| FramePipelineError::layout(err.to_string()))
    }

    fn root_bounds(
        taffy: &TaffyTree<ElementId>,
        root_node: NodeId,
    ) -> Result<Bounds, FramePipelineError> {
        let layout = taffy
            .layout(root_node)
            .map_err(|err| FramePipelineError::layout(err.to_string()))?;
        Ok(Bounds::from_xywh(
            layout.location.x,
            layout.location.y,
            layout.size.width,
            layout.size.height,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::entity::Entity;
    use crate::core::{View, ViewContext};
    use crate::elements::{Div, div, view};
    use crate::testing::mount_view;

    #[test]
    fn root_notification_during_rebuild_reaches_the_next_layout() {
        #[derive(Default)]
        struct Panel {
            renders: u32,
            observed: bool,
            child: Option<Entity<Child>>,
        }

        struct Child(Entity<Panel>);

        impl View for Child {
            type Element = Div;

            fn render(&mut self, cx: &mut ViewContext<Self>) -> Div {
                let _ = cx.app().get(self.0);
                div()
            }
        }

        impl View for Panel {
            type Element = Div;

            fn render(&mut self, cx: &mut ViewContext<Self>) -> Div {
                self.renders += 1;
                if self.renders == 2 {
                    cx.notify();
                }
                let panel = div().w(20.0 * self.renders as f32).h(20.0);
                if !self.observed {
                    return panel;
                }
                let parent = cx.entity();
                let child = *self
                    .child
                    .get_or_insert_with(|| cx.app_mut().new_view(Child(parent)));
                panel.child(view(child))
            }
        }

        for observed in [false, true] {
            let panel = Panel {
                observed,
                ..Panel::default()
            };
            let mut session = mount_view(Size::new(120.0, 80.0), panel).expect("mount");
            assert_eq!(session.root_bounds().width(), 20.0);
            session.app_context_mut().request_rebuild();
            session.frame().expect("rebuild");
            assert_eq!(session.root_bounds().width(), 40.0);
            session.frame().expect("notified frame");
            assert_eq!(session.root_bounds().width(), 60.0, "observed: {observed}");
            assert!(!session.app_context().has_frame_work());
        }
    }
}
