use super::*;
use crate::core::Point;
use crate::core::event::{MouseButton, ScrollEvent};
use crate::core::text_editing::TextInputCommand;
use crate::elements::element::{PointerEvent, PointerEventKind};
use crate::elements::{VirtualList, VirtualListHandle, input, virtual_list};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[test]
fn a_scroll_in_the_same_batch_as_a_rebuild_uses_the_new_rows() {
    for clear in [false, true] {
        for wheel_first in [false, true] {
            edit_then_scroll(clear, wheel_first, None);
        }
    }
}

#[test]
fn a_late_focus_or_blur_request_gets_one_more_frame() {
    edit_then_scroll(false, false, Some(ElementId(406)));
}

fn edit_then_scroll(clear: bool, wheel_first: bool, focus: Option<ElementId>) {
    let size = Size::new(240., 120.);
    let mut app = AppContext::new();
    let list = VirtualListHandle::new();
    let values = Rc::new(RefCell::new(vec![String::new(); 16]));
    let changes = Rc::new(Cell::new(0));
    let builds = Cell::new(0);
    let mut build = |_: &mut AppContext| {
        builds.set(builds.get() + 1);
        let rows = values.clone();
        let events = changes.clone();
        let count = rows.borrow().len();
        virtual_list(&list, count, 40., move |i| {
            let changed = rows.clone();
            let events = events.clone();
            input()
                .accessibility_label("Field")
                .id(ElementId(400 + i as u64))
                .value(rows.borrow()[i].clone())
                .on_change(move |s| {
                    events.set(events.get() + 1);
                    changed.borrow_mut()[i] = s.to_owned();
                })
        })
        .w(240.)
        .h(120.)
    };
    let root = FramePipeline::build_first_tree(&mut app, &mut build);
    let mut presenter = Presenter::with_root(size, root);
    presenter.layout(size).unwrap();
    presenter.paint();
    let position = Point::new(80., 20.);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        presenter.dispatch_pointer_event(&PointerEvent {
            kind,
            position,
            button: Some(MouseButton::Left),
        });
    }
    let edit = |p: &mut Presenter<VirtualList>, command| {
        p.with_event_context(|row, cx| row.handle_text_input_command(cx, &command))
            .0
    };
    assert!(edit(
        &mut presenter,
        TextInputCommand::BeginComposition("pin".into())
    ));
    assert_eq!(values.borrow()[0], "pin");
    assert_eq!(changes.get(), 1);
    let wheel = ScrollEvent {
        position,
        delta_x: 0.,
        delta_y: 240.,
        modifiers: Default::default(),
    };
    FramePipeline::run_frame(
        &mut app,
        &mut presenter,
        &mut build,
        size,
        IdlePolicy::AlwaysDraw,
        |p, cx| {
            if wheel_first {
                assert!(p.dispatch_scroll_event(&wheel).0);
            }
            if clear {
                values.borrow_mut().clear();
            } else {
                values.borrow_mut()[0] = "server".into();
            }
            cx.request_rebuild();
            if let Some(id) = focus {
                cx.focus(id);
            }
            if !wheel_first {
                assert!(p.dispatch_scroll_event(&wheel).0);
            }
            Ok(())
        },
        |_, _| Ok(FramePresentation::Presented(None)),
    )
    .unwrap();
    assert_eq!(presenter.focused_element(), None);
    assert!(!edit(
        &mut presenter,
        TextInputCommand::CommitComposition("拼".into())
    ));
    if clear {
        assert!(values.borrow().is_empty());
        assert!(presenter.root().children().is_empty());
        assert_eq!(list.offset(), 0.);
    } else {
        assert_eq!(values.borrow()[0], "server");
        assert!(presenter.root().contains_id(ElementId(406)));
        assert_eq!(list.offset(), 240.);
    }
    if let Some(id) = focus {
        for expected in [Some(id), None] {
            let frame = FramePipeline::run_frame(
                &mut app,
                &mut presenter,
                &mut build,
                size,
                IdlePolicy::SkipWhenIdle,
                |p, cx| {
                    assert_eq!(p.focused_element(), expected);
                    if expected.is_some() {
                        cx.blur();
                    }
                    Ok(())
                },
                |_, _| Ok(FramePresentation::Presented(None)),
            )
            .unwrap();
            assert!(frame.is_some());
        }
    }
    assert_eq!(changes.get(), 1);
    assert_eq!(builds.get(), 2);
    assert!(!app.has_frame_work());
}

#[test]
fn relayout_observes_the_change_once_and_preserves_reentrant_rebuilds() {
    let mut app = AppContext::new();
    let model = app.create(0u32);
    let _watch = app.observe(model, |m, cx| *cx.get_mut(m).unwrap() += 1);
    let reads = RefCell::new(Vec::new());
    let list = VirtualListHandle::new();
    let mut build = |cx: &mut AppContext| {
        reads.borrow_mut().push(*cx.get(model).unwrap());
        if matches!(reads.borrow().len(), 2 | 3) {
            cx.request_rebuild();
        }
        virtual_list(&list, 16, 40., |i| {
            crate::div().id(ElementId(400 + i as u64))
        })
        .w(240.)
        .h(120.)
    };
    let size = Size::new(240., 120.);
    let root = FramePipeline::build_first_tree(&mut app, &mut build);
    let mut presenter = Presenter::with_root(size, root);
    for turn in 0..3 {
        FramePipeline::run_frame(
            &mut app,
            &mut presenter,
            &mut build,
            size,
            IdlePolicy::SkipWhenIdle,
            |p, cx| {
                if turn == 0 {
                    cx.notify(model.id());
                }
                // The second wheel must still lay out its destination even
                // though the builder has queued work for the next frame.
                if turn < 2 {
                    let wheel = ScrollEvent {
                        position: Point::new(80., 20.),
                        delta_x: 0.,
                        delta_y: if turn == 0 { 240. } else { -240. },
                        modifiers: Default::default(),
                    };
                    assert!(p.dispatch_scroll_event(&wheel).0);
                }
                Ok(())
            },
            |_, _| Ok(FramePresentation::Presented(None)),
        )
        .unwrap();
        let visible = ElementId(if turn == 0 { 406 } else { 400 });
        assert!(presenter.root().contains_id(visible));
        assert_eq!(*reads.borrow(), [0, 1, 1, 1][..turn + 2]);
        assert_eq!(app.has_frame_work(), turn < 2);
    }
}
