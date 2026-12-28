use super::support::*;

// ==================== Position ====================

#[test]
fn test_div_absolute() {
    let d = Div::new().absolute();
    assert_eq!(d.style.position, Position::Absolute);
}

#[test]
fn test_div_relative() {
    let d = Div::new().relative();
    assert_eq!(d.style.position, Position::Relative);
}

#[test]
fn test_div_position_default() {
    let d = Div::new();
    assert_eq!(d.style.position, Position::Relative);
}

// ==================== Children ====================

#[test]
fn test_div_child() {
    let child = Div::new().w(50.0);
    let parent = Div::new().child(child);
    assert_eq!(parent.children.len(), 1);
}

#[test]
fn test_div_multiple_children() {
    let parent = Div::new()
        .child(Div::new().w(50.0))
        .child(Div::new().w(60.0))
        .child(Div::new().w(70.0));
    assert_eq!(parent.children.len(), 3);
}

#[test]
fn test_div_children_from_iterator() {
    let child_divs = vec![Div::new().w(10.0), Div::new().w(20.0), Div::new().w(30.0)];
    let parent = Div::new().children(child_divs);
    assert_eq!(parent.children.len(), 3);
}

#[test]
fn relayout_reuses_child_storage_and_replaces_the_nodes() {
    use crate::core::frame_pipeline::FramePipeline;

    let mut app = crate::AppContext::new();
    let mut parent = div();
    let mut tree = TaffyTree::new();
    for count in [8, 2, 0] {
        // A smaller tree replaces its parent and releases the old heap buffer.
        app.request_rebuild();
        FramePipeline::rebuild_if_needed(&mut app, &mut parent, &mut |_| {
            div().children((0..count).map(|_| div()))
        });
        let mut cx = LayoutContext::new(&mut tree, Size::new(320.0, 480.0));
        parent.layout(&mut cx);
        assert_eq!(parent.child_nodes.spilled(), count == 8);
        let storage = parent.child_nodes.as_ptr();
        let previous = parent.child_nodes.clone();

        // A second, non-retained pass assigns fresh IDs to every child.
        let node = parent.layout(&mut cx);
        assert_eq!(parent.child_nodes.as_ptr(), storage);
        assert_eq!(parent.child_nodes.len(), count);
        assert!(parent.child_nodes.iter().all(|id| !previous.contains(id)));
        assert_eq!(
            tree.children(node).expect("parent"),
            parent.child_nodes.as_slice()
        );
    }
}

#[test]
fn test_div_children_empty_iterator() {
    let empty: Vec<Div> = vec![];
    let parent = Div::new().children(empty);
    assert!(parent.children.is_empty());
}

#[test]
fn test_div_children_combined() {
    let parent = Div::new()
        .child(Div::new())
        .children(vec![Div::new(), Div::new()]);
    assert_eq!(parent.children.len(), 3);
}

#[test]
fn test_div_element_trait_children() {
    let parent = Div::new().child(Div::new()).child(Div::new());
    let children = <Div as Element>::children(&parent);
    assert_eq!(children.len(), 2);
}

// ==================== Event Handlers ====================

#[test]
fn test_div_on_click() {
    let d = Div::new().on_click(|| {});
    assert!(d.on_click.is_some());
}

#[test]
fn test_div_on_hover() {
    let d = Div::new().on_hover(|_hovered| {});
    assert!(d.on_hover.is_some());
}

#[test]
fn test_div_no_event_handlers_by_default() {
    let d = Div::new();
    assert!(d.on_click.is_none());
    assert!(d.on_hover.is_none());
}

// ==================== Element Trait ====================

#[test]
fn test_div_element_trait_style() {
    let d = Div::new().w(100.0).h(50.0);
    let style = d.style();
    assert_eq!(style.width, Some(100.0));
    assert_eq!(style.height, Some(50.0));
}

// ==================== Chained Builder Pattern ====================

#[test]
fn test_div_chained_builder_comprehensive() {
    let d = div()
        .id(ElementId::from(1u64))
        .w(400.0)
        .h(300.0)
        .min_w(100.0)
        .min_h(50.0)
        .max_w(800.0)
        .max_h(600.0)
        .flex_col()
        .gap(12.0)
        .justify_center()
        .items_center()
        .p(16.0)
        .m(8.0)
        .bg(Color::WHITE)
        .border(1.0, Color::BLACK)
        .rounded(8.0)
        .shadow_md()
        .opacity(0.9)
        .overflow_hidden();

    assert_eq!(d.id, Some(ElementId::from(1u64)));
    assert_eq!(d.style.width, Some(400.0));
    assert_eq!(d.style.height, Some(300.0));
    assert_eq!(d.style.min_width, Some(100.0));
    assert_eq!(d.style.min_height, Some(50.0));
    assert_eq!(d.style.max_width, Some(800.0));
    assert_eq!(d.style.max_height, Some(600.0));
    assert_eq!(d.style.display, Display::Flex);
    assert_eq!(d.style.flex_direction, FlexDirection::Column);
    assert_eq!(d.style.gap, 12.0);
    assert_eq!(d.style.justify_content, JustifyContent::Center);
    assert_eq!(d.style.align_items, AlignItems::Center);
    assert_eq!(d.style.padding, Edges::all(16.0));
    assert_eq!(d.style.margin, Edges::all(8.0));
    assert_eq!(d.style.border.width, Edges::all(1.0));
    assert_eq!(d.style.border.color, Color::BLACK);
    assert_eq!(d.style.border.radius, Corners::all(8.0));
    assert!(d.style.shadow.is_some());
    assert_eq!(d.style.opacity, 0.9);
    assert_eq!(d.style.overflow_x, Overflow::Hidden);
    assert_eq!(d.style.overflow_y, Overflow::Hidden);
}

#[test]
fn test_div_layout_with_children() {
    let parent = div()
        .flex_row()
        .gap(8.0)
        .child(div().w(100.0).h(50.0))
        .child(div().w(100.0).h(50.0))
        .child(div().w(100.0).h(50.0));

    assert_eq!(parent.children.len(), 3);
    assert_eq!(parent.style.flex_direction, FlexDirection::Row);
    assert_eq!(parent.style.gap, 8.0);
}

#[test]
fn test_div_nested_layout() {
    let layout = div()
        .flex_col()
        .child(div().flex_row().child(div().w(50.0)).child(div().w(50.0)))
        .child(div().flex_row().child(div().w(50.0)).child(div().w(50.0)));

    assert_eq!(layout.children.len(), 2);
}

// ==================== Style Default Values ====================

#[test]
fn test_div_style_default_values() {
    let d = Div::new();
    let style = d.style();

    // Default flex shrink should be 1.0 from Style::new()
    assert_eq!(style.flex_shrink, 1.0);
    // Default opacity should be 1.0 from Style::new()
    assert_eq!(style.opacity, 1.0);
    // Default display is Flex
    assert_eq!(style.display, Display::Flex);
    // Default flex direction is Row
    assert_eq!(style.flex_direction, FlexDirection::Row);
    // Default justify content is FlexStart
    assert_eq!(style.justify_content, JustifyContent::FlexStart);
    // Default align items is Stretch
    assert_eq!(style.align_items, AlignItems::Stretch);
}

#[test]
fn modal_dialog_receives_wheel_before_a_later_background_sibling() {
    use crate::advanced_ui::Dialog;
    use crate::core::event::ScrollEvent;
    use crate::elements::scroll_view;
    use std::cell::Cell;
    use std::rc::Rc;

    for open in [false, true] {
        let current = Cell::new(!open);
        let scrolled = Rc::new(Cell::new(""));
        let mut session = crate::testing::mount(Size::new(160.0, 120.0), |_| {
            let pane = |w, h, name| {
                let scrolled = Rc::clone(&scrolled);
                scroll_view()
                    .w(w)
                    .h(h)
                    .child(div().w(w).h(320.0))
                    .on_scroll(move |_, _| scrolled.set(name))
            };
            div()
                .w(160.0)
                .h(120.0)
                .child(Dialog::new("Details", pane(80.0, 60.0, "dialog")).open(current.get()))
                .child(pane(160.0, 120.0, "page"))
        })
        .expect("layout");
        // Dispatch on the new layout, before the next regular paint.
        current.set(open);
        session.app_context_mut().request_rebuild();
        let wheel = |point| ScrollEvent {
            position: point,
            delta_x: 0.0,
            delta_y: 10.0,
            modifiers: Default::default(),
        };
        assert!(session.dispatch_scroll_event(&wheel(Point::new(80.0, 60.0))));
        assert_eq!(scrolled.get(), if open { "dialog" } else { "page" });
        scrolled.set("");
        session.dispatch_scroll_event(&wheel(Point::new(10.0, 10.0)));
        assert_eq!(scrolled.get(), if open { "" } else { "page" });
    }
}
