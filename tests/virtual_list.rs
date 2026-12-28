use rui::Color;
use rui::advanced_ui::Button;
use rui::core::event::{Modifiers, ScrollEvent};
use rui::core::frame_pipeline::FramePipeline;
use rui::core::{ElementId, Point, Size, View, ViewContext};
use rui::elements::{VirtualList, VirtualListHandle, div, scroll_view, virtual_list};
use rui::renderer::{Primitive, Scene};
use rui::testing::mount_view;
use std::cell::Cell;
use std::rc::Rc;

const ROW: f32 = 20.0;

type Session = rui::testing::HeadlessViewSession<Rows>;
type Mounted = (Session, Rc<Cell<usize>>, Rc<Cell<Option<usize>>>);

fn row_id(index: usize) -> ElementId {
    ElementId::from(1_000_000 + index as u64)
}

struct Rows {
    count: usize,
    handle: VirtualListHandle,
    built: Rc<Cell<usize>>,
    clicked: Rc<Cell<Option<usize>>>,
}

impl View for Rows {
    type Element = VirtualList;

    fn render(&mut self, _cx: &mut ViewContext<Self>) -> Self::Element {
        let built = Rc::clone(&self.built);
        let clicked = Rc::clone(&self.clicked);
        virtual_list(&self.handle, self.count, ROW, move |index| {
            built.set(built.get() + 1);
            let clicked = Rc::clone(&clicked);
            Button::new(format!("row {index}"))
                .id(row_id(index))
                .on_click(move || clicked.set(Some(index)))
        })
        .w(200.0)
        .h(200.0)
    }
}

fn mount(count: usize, handle: &VirtualListHandle) -> Mounted {
    let built = Rc::new(Cell::new(0));
    let clicked = Rc::new(Cell::new(None));
    let view = Rows {
        count,
        handle: handle.clone(),
        built: Rc::clone(&built),
        clicked: Rc::clone(&clicked),
    };
    let session = mount_view(Size::new(400.0, 400.0), view).expect("mount view");
    (session, built, clicked)
}

fn scroll(session: &mut Session, delta_y: f32) -> bool {
    session.dispatch_scroll_event(&ScrollEvent {
        position: Point::new(50.0, 50.0),
        delta_x: 0.0,
        delta_y,
        modifiers: Modifiers::default(),
    })
}

fn has_row(session: &Session, index: usize) -> bool {
    session
        .accessibility_tree()
        .expect("accessibility tree")
        .find(row_id(index))
        .is_some()
}

#[test]
fn overscan_keeps_row_contents_and_clicks_centered_in_a_flex_viewport() {
    let handle = VirtualListHandle::new();
    let clicked = Rc::new(Cell::new(None));
    let mut session = rui::testing::mount(Size::new(100.0, 60.0), |_| {
        let clicked = Rc::clone(&clicked);
        div().flex_col().w(100.0).h(60.0).child(
            virtual_list(&handle, 100, ROW, move |index| {
                let clicked = Rc::clone(&clicked);
                let row = div().flex_row().items_center();
                let row = if index.is_multiple_of(2) {
                    row.h(ROW)
                } else {
                    row
                };
                row.child(
                    div()
                        .w(10.0)
                        .h(4.0)
                        .bg(Color::WHITE)
                        .on_click(move || clicked.set(Some(index))),
                )
            })
            .w(100.0)
            .flex_grow(1.0),
        )
    })
    .expect("mount list");
    for first in [0, 50, 97] {
        handle.scroll_to(first as f32 * ROW);
        session.frame().expect("frame");
        let markers: Vec<_> = session
            .primitives()
            .iter()
            .filter_map(|primitive| match primitive {
                Primitive::Quad { bounds, .. } if bounds.width() == 10.0 => Some(bounds.y()),
                _ => None,
            })
            .collect();
        assert_eq!(markers, [8.0, 28.0, 48.0], "first visible row {first}");
        let center = Point::new(5.0, 30.0);
        session.pointer_down(center);
        session.pointer_up(center);
        assert_eq!(clicked.take(), Some(first + 1));
    }
}

#[test]
fn overscan_does_not_add_scroll_range_to_the_parent() {
    let handle = VirtualListHandle::new();
    handle.scroll_to(50.0 * ROW);
    let size = Size::new(100.0, 60.0);
    for (width, height) in [(100.0, 60.0), (100.0, 80.0), (140.0, 60.0)] {
        let list = virtual_list(&handle, 100, ROW, |_| div().w(140.0).h(ROW)).w(width);
        let list = if height > size.height {
            list.h(height)
        } else {
            list.h_full()
        };
        let mut parent = scroll_view().both().w(100.0).h(60.0).child(list);
        let mut tree = taffy::TaffyTree::new();
        let bounds = FramePipeline::layout_root(&mut parent, &mut tree, size).expect("layout");
        FramePipeline::paint_root(&mut parent, &tree, &mut Scene::new(), bounds);
        let metrics = parent.scroll_metrics().expect("measured scroll range");
        assert_eq!(metrics.max_x, width - size.width);
        assert_eq!(metrics.max_y, height - size.height);
    }
}

#[test]
fn lists_reach_the_last_row_in_a_parent_taller_than_the_window() {
    for parent in ["fixed", "scroll", "minimum", "percent", "centered"] {
        for fill in [false, true] {
            let handle = VirtualListHandle::new();
            let clicked = Rc::new(Cell::new(None));
            let mut session = rui::testing::mount(Size::new(100.0, 60.0), |_| {
                let clicked = clicked.clone();
                let list = virtual_list(&handle, 4, ROW, move |index| {
                    let hit = clicked.clone();
                    div()
                        .h(ROW)
                        .bg(Color::WHITE)
                        .on_click(move || hit.set(Some(index)))
                })
                .w(100.0);
                let list = if fill { list.h_full() } else { list };
                let column = div().flex_col().w(100.0);
                let inner: rui::elements::AnyElement = match parent {
                    "centered" => column.flex_row().h(80.0).items_center().child(list).into(),
                    "scroll" => scroll_view().w(100.0).h(80.0).child(list).into(),
                    "minimum" => column.h_full().min_h(80.0).child(list).into(),
                    "percent" => column.h_percent(400.0 / 3.0).child(list).into(),
                    _ => column.h(80.0).child(list).into(),
                };
                scroll_view().w(100.0).h(60.0).offset(0.0, ROW).child(inner)
            })
            .expect("mount scroll view");
            assert!(session.primitives().iter().any(|primitive| matches!(
                primitive, Primitive::Quad { bounds, .. } if bounds.y() == 40.0 && bounds.height() == ROW
            )), "last row in {parent}, fill={fill}");
            let bottom = Point::new(5.0, 50.0);
            session.pointer_down(bottom);
            session.pointer_up(bottom);
            assert_eq!(
                clicked.get(),
                Some(3),
                "last click in {parent}, fill={fill}"
            );
        }
    }
}

#[test]
fn auto_height_root_does_not_grow_with_its_overscan() {
    let handle = VirtualListHandle::new();
    let mut list = virtual_list(&handle, 100_000, ROW, |_| div().h(12.0)).w(100.0);
    for height in [60.0, 60.0, 60.0, 40.0] {
        let size = Size::new(100.0, height);
        let mut tree = taffy::TaffyTree::new();
        let bounds = FramePipeline::layout_root(&mut list, &mut tree, size).expect("layout");
        FramePipeline::paint_root(&mut list, &tree, &mut Scene::new(), bounds);
        assert_eq!(bounds.height(), height);
        assert!(list.built_rows().len() <= 5);
    }
}

#[test]
fn an_auto_height_column_does_not_expand_with_the_built_rows() {
    for fill in [false, true] {
        let handle = VirtualListHandle::new();
        let mut session = rui::testing::mount(Size::new(100.0, 60.0), |_| {
            let list = virtual_list(&handle, 100, ROW, |_| div().h(12.0)).w(100.0);
            div()
                .flex_col()
                .w(100.0)
                .child(if fill { list.h_full() } else { list })
        })
        .expect("mount column");
        for offset in [0.0, 0.0, 241.0, 241.0] {
            handle.scroll_to(offset);
            session.frame().expect("frame");
            assert_eq!(session.root_bounds().height(), 60.0);
        }
    }
}

#[test]
fn a_growing_parent_does_not_cap_the_list_at_its_initial_height() {
    for basis in [0.0, ROW] {
        let handle = VirtualListHandle::new();
        let session = rui::testing::mount(Size::new(100.0, 60.0), |_| {
            let list = virtual_list(&handle, 100, ROW, |_| div().h(ROW).bg(Color::WHITE))
                .w(100.0)
                .h_full();
            div().flex_col().w(100.0).h(60.0).child(
                div()
                    .flex_col()
                    .w(100.0)
                    .h(basis)
                    .flex_grow(1.0)
                    .child(list),
            )
        })
        .expect("mount growing column");
        let rows = session.primitives().iter().filter(|primitive| matches!(
            primitive, Primitive::Quad { bounds, .. } if bounds.width()==100.0 && bounds.height()==ROW
        )).count();
        assert_eq!(rows, 3);
    }
}

#[test]
fn auto_height_lists_stretch_across_a_row_even_when_empty() {
    for count in [0, 1, 2, 4] {
        let handle = VirtualListHandle::new();
        let session = rui::testing::mount(Size::new(100.0, 60.0), |_| {
            let list = virtual_list(&handle, count, ROW, |_| div().h(ROW))
                .w(80.0)
                .bg(Color::WHITE)
                .scrollbar(rui::elements::ScrollbarVisibility::Always);
            div().w(100.0).h(120.0).flex_row().child(list)
        })
        .expect("mount horizontal list");
        let quad = |width| {
            session.primitives().iter().any(|primitive| matches!(
            primitive, Primitive::Quad { bounds, .. } if bounds.width() == width && bounds.height() == 120.0
        ))
        };
        assert!(quad(80.0), "background for {count} rows");
        assert!(quad(8.0), "scrollbar for {count} rows");
    }
}

#[test]
fn a_growing_short_list_leaves_room_for_a_shrinkable_header() {
    let handle = VirtualListHandle::new();
    let session = rui::testing::mount(Size::new(100.0, 60.0), |_| {
        div()
            .w(100.0)
            .h(60.0)
            .flex_col()
            .child(div().h(ROW))
            .child(virtual_list(&handle, 1, ROW, |_| div().bg(Color::WHITE)).flex_grow(1.0))
    })
    .expect("mount short list");
    assert!(session.primitives().iter().any(|primitive| matches!(
        primitive, Primitive::Quad { bounds, .. } if bounds.y() == ROW && bounds.height() == ROW
    )));
}

#[test]
fn all_lists_use_the_measured_viewport_on_the_first_resized_frame() {
    let handles = [VirtualListHandle::new(), VirtualListHandle::new()];
    for handle in &handles {
        handle.scroll_to_item(99);
    }
    let mut session = rui::testing::mount(Size::new(200.0, 60.0), |cx| {
        let mut root = div().flex_row().w(200.0).h_full();
        for handle in &handles {
            let list = virtual_list(handle, 100, ROW, |_| div().h(ROW).bg(Color::WHITE))
                .w(100.0)
                .h_full();
            root = root.child(
                div()
                    .flex_col()
                    .w(100.0)
                    .h(cx.viewport_size().height)
                    .child(div().h(ROW).flex_shrink(0.0))
                    .child(list),
            );
        }
        root
    })
    .expect("mount two lists");
    for handle in &handles {
        assert_eq!(handle.offset(), 98.0 * ROW);
    }
    session.resize(Size::new(200.0, 120.0));
    session.frame().expect("first frame after growing");
    for handle in &handles {
        assert_eq!(handle.offset(), 95.0 * ROW);
    }
    let rows = session
        .primitives()
        .iter()
        .filter(|primitive| {
            matches!(primitive, Primitive::Quad { bounds, .. }
            if bounds.width() == 100.0 && bounds.height() == ROW)
        })
        .count();
    assert_eq!(rows, 10);
}

#[test]
fn only_rows_in_view_are_built_however_long_the_list() {
    let handle = VirtualListHandle::new();
    let (mut session, built, _) = mount(100_000, &handle);
    built.set(0);
    session.frame().expect("frame");
    // 200 px of 20 px rows, plus overscan on each side.
    assert!(built.get() <= 14, "built {} rows", built.get());
    assert!(has_row(&session, 0));
    assert!(!has_row(&session, 50));
}

#[test]
fn scrolling_moves_the_built_rows_and_clicks_hit_the_row_under_the_pointer() {
    let handle = VirtualListHandle::new();
    let (mut session, _, clicked) = mount(1_000, &handle);
    assert!(scroll(&mut session, 1_000.0));
    session.frame().expect("frame after scroll");
    assert_eq!(handle.offset(), 1_000.0);
    assert!(has_row(&session, 55));
    assert!(!has_row(&session, 0));

    // y = 30 inside the list is offset 1030, row 51.
    assert!(session.pointer_down(Point::new(10.0, 30.0)));
    assert!(session.pointer_up(Point::new(10.0, 30.0)));
    assert_eq!(clicked.get(), Some(51));
}

#[test]
fn scroll_position_survives_rebuilds_and_is_clamped_when_data_shrinks() {
    let handle = VirtualListHandle::new();
    {
        let (mut session, _, _) = mount(1_000, &handle);
        assert!(scroll(&mut session, 5_000.0));
        session.frame().expect("frame after scroll");
    }
    assert_eq!(handle.offset(), 5_000.0);

    // A new tree for the same data keeps the position.
    let (session, _, _) = mount(1_000, &handle);
    assert_eq!(handle.offset(), 5_000.0);
    assert!(has_row(&session, 255));
    drop(session);

    // Fewer rows than the position needs: it clamps to the last full view.
    let (session, _, _) = mount(100, &handle);
    assert_eq!(handle.offset(), 100.0 * ROW - 200.0);
    assert!(has_row(&session, 99));
}

#[test]
fn scrolling_past_either_end_is_not_handled() {
    let handle = VirtualListHandle::new();
    let (mut session, _, _) = mount(5, &handle);
    assert!(
        !scroll(&mut session, 40.0),
        "content shorter than the list cannot scroll"
    );
    let (mut session, _, _) = mount(50, &handle);
    assert!(!scroll(&mut session, -10.0));
}

/// The scrollbar's track and thumb, as painted: quads along the list's right
/// edge, the 200 px list's x 192 to 200.
fn scrollbar(session: &Session) -> Option<(rui::Bounds, rui::Bounds)> {
    let quads: Vec<rui::Bounds> = session
        .primitives()
        .iter()
        .filter_map(|primitive| match primitive {
            Primitive::Quad { bounds, .. } if bounds.x() == 192.0 && bounds.width() == 8.0 => {
                Some(*bounds)
            }
            _ => None,
        })
        .collect();
    match quads.as_slice() {
        [] => None,
        [track, thumb] => Some((*track, *thumb)),
        other => panic!("unexpected scrollbar quads: {other:?}"),
    }
}

fn press(session: &mut Session, position: Point) {
    assert!(session.pointer_down(position));
}

#[test]
fn the_scrollbar_shows_position_and_size_and_hides_when_rows_fit() {
    let handle = VirtualListHandle::new();
    let (mut session, _, _) = mount(40, &handle);
    // 200 px of 800: the thumb is a quarter of the track, at the top.
    let (track, thumb) = scrollbar(&session).expect("rows overflow");
    assert_eq!((track.y(), track.height()), (0.0, 200.0));
    assert_eq!((thumb.y(), thumb.height()), (0.0, 50.0));

    handle.scroll_to(300.0);
    session.frame().expect("frame");
    let (_, thumb) = scrollbar(&session).expect("rows overflow");
    // 300 of 600 scrolled: halfway along the 150 px the thumb can travel.
    assert_eq!(thumb.y(), 75.0);

    let (session, _, _) = mount(5, &VirtualListHandle::new());
    assert!(scrollbar(&session).is_none(), "five rows fit");
}

#[test]
fn a_long_list_keeps_a_thumb_that_can_be_grabbed() {
    let handle = VirtualListHandle::new();
    let (mut session, _, _) = mount(100_000, &handle);
    let (_, thumb) = scrollbar(&session).expect("rows overflow");
    assert_eq!(thumb.height(), 20.0, "a tenth of the track at least");

    // Dragging the thumb to the bottom reaches the last row.
    press(&mut session, Point::new(196.0, 5.0));
    session.pointer_move(Point::new(196.0, 400.0));
    session.pointer_up(Point::new(196.0, 400.0));
    session.frame().expect("frame");
    assert_eq!(handle.offset(), 100_000.0 * ROW - 200.0);
    assert!(has_row(&session, 99_999));
}

#[test]
fn dragging_the_thumb_scrolls_and_clicks_no_row() {
    let handle = VirtualListHandle::new();
    let (mut session, _, clicked) = mount(40, &handle);
    // Take the 50 px thumb 10 px from its top and move it down 75 px.
    press(&mut session, Point::new(196.0, 10.0));
    assert!(handle.is_dragging());
    session.pointer_move(Point::new(196.0, 85.0));
    session.frame().expect("frame while dragging");
    assert_eq!(handle.offset(), 300.0);
    let (_, thumb) = scrollbar(&session).expect("rows overflow");
    assert_eq!(thumb.y(), 75.0, "the thumb follows the pointer");

    // The drag goes on outside the list, and ends at the release.
    session.pointer_move(Point::new(300.0, 500.0));
    assert_eq!(handle.offset(), 600.0);
    session.pointer_up(Point::new(300.0, 500.0));
    assert!(!handle.is_dragging());
    session.pointer_move(Point::new(196.0, 10.0));
    assert_eq!(handle.offset(), 600.0);
    assert_eq!(clicked.get(), None);
}

#[test]
fn a_press_on_the_track_moves_a_page_toward_it() {
    let handle = VirtualListHandle::new();
    let (mut session, _, clicked) = mount(40, &handle);
    press(&mut session, Point::new(196.0, 150.0));
    session.pointer_up(Point::new(196.0, 150.0));
    session.frame().expect("frame");
    assert_eq!(handle.offset(), 200.0);
    assert!(has_row(&session, 15));

    // Above the thumb, now at 50 to 100: back a page.
    press(&mut session, Point::new(196.0, 20.0));
    session.pointer_up(Point::new(196.0, 20.0));
    session.frame().expect("frame");
    assert_eq!(handle.offset(), 0.0);
    assert_eq!(clicked.get(), None, "the rows under the track see nothing");

    // Left of the track, the row gets the click.
    press(&mut session, Point::new(100.0, 30.0));
    session.pointer_up(Point::new(100.0, 30.0));
    assert_eq!(clicked.get(), Some(1));
}

#[test]
fn scroll_to_item_moves_as_little_as_it_needs() {
    let handle = VirtualListHandle::new();
    let (mut session, _, _) = mount(1_000, &handle);

    // Below the view: the row comes to its bottom.
    handle.scroll_to_item(500);
    session.frame().expect("frame");
    assert_eq!(handle.offset(), 501.0 * ROW - 200.0);
    assert!(has_row(&session, 500));

    // Already in view: nothing moves.
    handle.scroll_to_item(495);
    session.frame().expect("frame");
    assert_eq!(handle.offset(), 501.0 * ROW - 200.0);

    // Above the view: the row comes to its top.
    handle.scroll_to_item(10);
    session.frame().expect("frame");
    assert_eq!(handle.offset(), 10.0 * ROW);

    // Past the end: the last row.
    handle.scroll_to_item(5_000);
    session.frame().expect("frame");
    assert_eq!(handle.offset(), 1_000.0 * ROW - 200.0);
    assert!(has_row(&session, 999));
}

#[test]
fn moving_an_implicit_editor_clears_positional_focus() {
    check_implicit_editor(false, None);
    check_implicit_editor(true, None);
}

#[test]
fn moving_an_implicit_editor_under_a_stable_key_preserves_composition() {
    check_implicit_editor(true, Some(Anchor::List));
    check_implicit_editor(true, Some(Anchor::Row));
}

#[derive(Clone, Copy)]
enum Anchor {
    List,
    Row,
}

fn check_implicit_editor(composing: bool, anchor: Option<Anchor>) {
    use rui::core::WindowOptions;
    use rui::core::text_editing::TextInputEvent::{
        BeginComposition, CommitComposition, InsertText,
    };
    use rui::elements::{AnyElement, input};
    use rui::testing::headless_app;
    use std::cell::RefCell;

    let mut app = headless_app();
    let outer = VirtualListHandle::new();
    let inner = [VirtualListHandle::new(), VirtualListHandle::new()];
    let order = Rc::new(Cell::new([0usize, 1]));
    let keys = order.clone();
    let values = Rc::new(RefCell::new([String::new(), String::new()]));
    let rows = values.clone();
    let window = app
        .open_window(WindowOptions::new().size(240.0, 160.0), move |_| {
            let order = keys.get();
            let inner = inner.clone();
            let rows = rows.clone();
            virtual_list(&outer, 2, 80.0, move |i| {
                let item = order[i];
                let rows = rows.clone();
                let list = virtual_list(&inner[item], 1, 40.0, move |_| -> AnyElement {
                    let changed = rows.clone();
                    let field = input()
                        .accessibility_label(["A", "B"][item])
                        .value(rows.borrow()[item].clone())
                        .on_change(move |s| changed.borrow_mut()[item] = s.to_owned());
                    if matches!(anchor, Some(Anchor::Row)) {
                        div()
                            .id(["row-A", "row-B"][item])
                            .w_full()
                            .child(field)
                            .into()
                    } else {
                        field.into()
                    }
                })
                .w(240.0)
                .h(80.0);
                if matches!(anchor, Some(Anchor::List)) {
                    list.id(["inner-A", "inner-B"][item])
                } else {
                    list
                }
            })
            .w(240.0)
            .h(160.0)
        })
        .unwrap();
    app.click(window, Point::new(80.0, 100.0)).unwrap();
    let owner = app.focused_element(window).unwrap().unwrap();
    assert!(owner.is_derived());
    let (first, late) = if composing {
        (
            BeginComposition("pin".into()),
            CommitComposition("拼".into()),
        )
    } else {
        (InsertText("pin".into()), InsertText("晚".into()))
    };
    assert!(app.dispatch_text_input_event(window, &first).unwrap());
    assert_eq!(values.borrow()[1], "pin");

    // A rebuild at the same position keeps the editor even without a key.
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();
    assert_eq!(app.focused_element(window).unwrap(), Some(owner));
    order.set([1, 0]);
    app.app_context_mut().request_rebuild();
    app.frame().unwrap();

    let keyed = anchor.is_some();
    let tree = app.accessibility_tree(window).unwrap();
    let fields = tree.roots();
    assert_eq!(fields.len(), 2);
    assert_eq!(fields[0].a11y_label(), Some("B"));
    assert_eq!(fields[1].a11y_label(), Some("A"));
    assert_ne!(fields[0].a11y_id(), fields[1].a11y_id());
    assert_eq!(fields[0].a11y_focused(), keyed);
    assert_eq!(fields[0].a11y_text_composition().is_some(), keyed);
    assert!(!fields[1].a11y_focused());
    assert!(fields[1].a11y_text_composition().is_none());
    assert_eq!(app.focused_element(window).unwrap(), keyed.then_some(owner));
    assert_eq!(app.dispatch_text_input_event(window, &late).unwrap(), keyed);
    assert_eq!(values.borrow()[0], "");
    assert_eq!(values.borrow()[1], if keyed { "拼" } else { "pin" });

    app.click(window, Point::new(80.0, 20.0)).unwrap();
    let insert = InsertText("x".into());
    assert!(app.dispatch_text_input_event(window, &insert).unwrap());
    assert_eq!(values.borrow()[0], "");
    assert_eq!(values.borrow()[1], if keyed { "拼x" } else { "pinx" });
}
