use super::*;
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
    let root = div()
        .w(200.0)
        .h(100.0)
        .flex_row()
        .child(div().w(100.0).h(100.0).on_drop_files(|_| {
            panic!("a drop on the second target must not reach the first target")
        }))
        .child(div().w(100.0).h(100.0).on_drop_files({
            let output = Rc::clone(&output);
            move |paths| output.borrow_mut().push(paths.to_vec())
        }));
    let size = Size::new(200.0, 100.0);
    let mut presenter = Presenter::with_root(size, root);
    presenter.layout(size).expect("drop targets lay out");
    presenter.paint();
    let mut ordered = Vec::new();
    FileDrop {
        position: Some(Point::new(150.0, 50.0)),
        paths: paths.clone(),
    }
    .append(&mut ordered);
    for event in ordered {
        let OrderedInputEvent::FileDrag(event) = event else {
            panic!("the file drop should reach the presenter");
        };
        presenter.dispatch_file_drag(&event);
    }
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

    let mut ordered = Vec::new();
    FileDrop {
        position: None,
        paths,
    }
    .append(&mut ordered);
    assert!(matches!(
        ordered.as_slice(),
        [OrderedInputEvent::FileDrag(FileDragEvent::Exited)]
    ));
    presenter.dispatch_file_drag(&FileDragEvent::Exited);
    // A later release at the last hovered point cannot deliver the old drag.
    presenter.dispatch_file_drag(&FileDragEvent::Dropped {
        position: Point::new(50.0, 50.0),
    });
}
