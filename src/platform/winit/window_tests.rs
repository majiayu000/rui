use super::*;
use crate::core::drag::ExternalPaths;
use crate::elements::{div, input};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn composition_updates_then_commits_once_in_the_focused_input() {
    let id = ElementId(1);
    let mut presenter =
        Presenter::with_root(Size::new(200.0, 100.0), input().id(id).value("例"));
    presenter.set_focused_element(Some(id));
    let mut session = ImeSession::Waiting(id);
    session.dispatch(&mut presenter, &Ime::Enabled);
    let mut ordered = Vec::new();
    for event in [
        Ime::Preedit("p".into(), None),
        Ime::Preedit("pin".into(), None),
        Ime::Preedit(String::new(), None),
        Ime::Commit("拼".into()),
    ] {
        append_winit_ime(event, &mut ordered);
    }
    assert_eq!(ordered.len(), 3);
    for (event, (expected, composing)) in
        ordered
            .iter()
            .zip([("例p", true), ("例pin", true), ("例拼", false)])
    {
        let OrderedInputEvent::WinitIme(event) = event else {
            panic!("composition should reach the text input");
        };
        assert!(session.dispatch(&mut presenter, event).0);
        let text = presenter
            .root()
            .text_input_snapshot(id)
            .expect("text field");
        assert_eq!(text.text(), expected);
        assert_eq!(text.composition().is_some(), composing);
    }
    assert!(
        session
            .dispatch(&mut presenter, &Ime::Preedit("音".into(), None))
            .0
    );
    assert!(
        session
            .dispatch(&mut presenter, &Ime::Preedit(String::new(), None))
            .0
    );
    let text = presenter
        .root()
        .text_input_snapshot(id)
        .expect("text field");
    assert_eq!(text.text(), "例拼");
    assert!(text.composition().is_none());
}

#[test]
fn a_native_drop_delivers_all_paths_together_to_the_target_at_its_position() {
    let paths = vec![PathBuf::from("first.txt"), PathBuf::from("second.txt")];
    let output = Rc::new(RefCell::new(Vec::new()));
    let hover = Rc::new(RefCell::new(Vec::new()));
    let root = div()
        .w(200.0)
        .h(100.0)
        .flex_row()
        .child(
            div()
                .w(100.0)
                .h(100.0)
                .on_drag_over::<ExternalPaths>({
                    let hover = Rc::clone(&hover);
                    move |over| hover.borrow_mut().push(over)
                })
                .on_drop_files(|_| {
                    panic!("a drop on the second target must not reach the first target")
                }),
        )
        .child(div().w(100.0).h(100.0).on_drop_files({
            let output = Rc::clone(&output);
            move |paths| output.borrow_mut().push(paths.to_vec())
        }));
    let size = Size::new(200.0, 100.0);
    let mut presenter = Presenter::with_root(size, root);
    presenter.layout(size).expect("drop targets lay out");
    presenter.paint();
    let mut dispatch = |events: &mut Vec<QueuedEvent>| {
        for event in events.drain(..) {
            let QueuedEvent::FileDrag(event) = event else {
                panic!("expected a file drag event");
            };
            presenter.dispatch_winit_file_drag(&event);
        }
    };
    let mut drag = NativeFileDrag::default();
    let mut events = Vec::new();
    for path in &paths {
        drag.push(
            &WindowEvent::HoveredFile(path.clone()),
            || Some(Point::new(50.0, 50.0)),
            &mut events,
        );
    }
    dispatch(&mut events);
    assert_eq!(*hover.borrow(), [true]);

    let mut location = Some(Point::new(150.0, 50.0));
    for path in &paths {
        drag.push(
            &WindowEvent::DroppedFile(path.clone()),
            || Some(location.take().expect("sample the drop position once")),
            &mut events,
        );
    }
    drag.finish_drop(&mut events);
    dispatch(&mut events);
    assert_eq!(*hover.borrow(), [true, false]);
    assert_eq!(*output.borrow(), [paths]);
}

#[test]
fn a_native_drop_without_position_cancels_hover_without_delivering_paths() {
    let size = Size::new(200.0, 100.0);
    let root = div()
        .w(200.0)
        .h(100.0)
        .on_drop_files(|_| panic!("a drop without a native position must not reach a target"));
    let mut presenter = Presenter::with_root(size, root);
    presenter.layout(size).expect("drop target lays out");
    presenter.paint();
    let paths = vec![PathBuf::from("first.txt"), PathBuf::from("second.txt")];
    presenter.dispatch_file_drag(&FileDragEvent::Entered {
        position: Point::new(50.0, 50.0),
        paths: paths.clone(),
    });

    let mut drag = NativeFileDrag::default();
    let mut events = Vec::new();
    for path in paths {
        drag.push(&WindowEvent::DroppedFile(path), || None, &mut events);
    }
    drag.finish_drop(&mut events);
    assert!(matches!(
        events.as_slice(),
        [QueuedEvent::FileDrag(FileDragEvent::Exited)]
    ));
    presenter.dispatch_file_drag(&FileDragEvent::Exited);
    // A later release at the last hovered point cannot deliver the old drag.
    presenter.dispatch_file_drag(&FileDragEvent::Dropped {
        position: Point::new(50.0, 50.0),
    });
}

#[test]
fn a_cancelled_hover_cannot_supply_paths_for_the_next_drop() {
    let mut drag = NativeFileDrag::default();
    let mut events = Vec::new();
    let position = || Some(Point::new(20.0, 30.0));
    for event in [
        WindowEvent::HoveredFile("cancelled".into()),
        WindowEvent::HoveredFileCancelled,
        WindowEvent::DroppedFile("first".into()),
        WindowEvent::DroppedFile("second".into()),
        WindowEvent::HoveredFile("next".into()),
    ] {
        drag.push(&event, position, &mut events);
    }
    assert!(matches!(
        events.as_slice(),
        [
            QueuedEvent::FileDrag(FileDragEvent::Entered { .. }),
            QueuedEvent::FileDrag(FileDragEvent::Exited),
            QueuedEvent::FileDrag(FileDragEvent::Entered { paths, .. }),
            QueuedEvent::FileDrag(FileDragEvent::Dropped { .. }),
            QueuedEvent::FileDrag(FileDragEvent::Entered { paths: next, .. }),
        ] if paths == &[PathBuf::from("first"), PathBuf::from("second")]
            && next == &[PathBuf::from("next")]
    ));
}

#[test]
fn a_drop_reestablishes_its_payload_if_the_presenter_lost_the_hover() {
    use crate::core::event::MouseButton;
    use crate::elements::element::PointerEvent;

    for blur in [true, false] {
        let output = Rc::new(RefCell::new(Vec::new()));
        let root = div().w(100.0).h(100.0).on_drop_files({
            let output = Rc::clone(&output);
            move |paths| output.borrow_mut().push(paths.to_vec())
        });
        let size = Size::new(100.0, 100.0);
        let mut presenter = Presenter::with_root(size, root);
        presenter.layout(size).expect("drop target lays out");
        presenter.paint();
        let mut drag = NativeFileDrag::default();
        let mut events = Vec::new();
        let position = || Some(Point::new(50.0, 50.0));
        drag.push(&WindowEvent::HoveredFile("a".into()), position, &mut events);
        let QueuedEvent::FileDrag(hover) = events.pop().unwrap() else {
            unreachable!()
        };
        presenter.dispatch_winit_file_drag(&hover);
        assert!(presenter.is_dragging());

        if blur {
            for focused in [false, true] {
                assert!(!drag.push(&WindowEvent::Focused(focused), position, &mut events));
                presenter.handle_window_focus(focused);
            }
        } else {
            presenter.dispatch_pointer_event(&PointerEvent {
                kind: PointerEventKind::Up,
                position: Point::new(-1.0, -1.0),
                button: Some(MouseButton::Left),
            });
        }
        assert!(!presenter.is_dragging());
        drag.push(&WindowEvent::DroppedFile("a".into()), position, &mut events);
        drag.finish_drop(&mut events);
        for event in events {
            let QueuedEvent::FileDrag(event) = event else {
                unreachable!()
            };
            presenter.dispatch_winit_file_drag(&event);
        }
        assert_eq!(*output.borrow(), [vec![PathBuf::from("a")]], "blur={blur}");
    }
}
