//! Editors keep their focused state across view rebuilds and lose it when
//! focus moves, so the caret (and the caret geometry the macOS input method
//! places its candidate window at) follows the focused editor.

use rui::core::accessibility::AccessibilityRole;
use rui::prelude::*;
use rui::renderer::Primitive;
use rui::testing::{HeadlessViewSession, mount_view};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Input and TextArea paint their caret as a quad this wide.
const CARET_WIDTH: f32 = 1.5;

/// Two controlled editors in a view that renders again on every change.
struct Editors {
    first: Rc<RefCell<String>>,
    notes: Rc<RefCell<String>>,
    first_blurs: Rc<Cell<u32>>,
}

impl Editors {
    fn new() -> Self {
        Self {
            first: Rc::default(),
            notes: Rc::default(),
            first_blurs: Rc::default(),
        }
    }
}

impl View for Editors {
    type Element = Div;

    fn render(&mut self, cx: &mut ViewContext<Self>) -> Div {
        let (first, notes) = (Rc::clone(&self.first), Rc::clone(&self.notes));
        let (first_changed, notes_changed) = (cx.notifier(), cx.notifier());
        let blurs = Rc::clone(&self.first_blurs);
        div()
            .p(10.0)
            .flex_col()
            .gap(10.0)
            .child(
                input()
                    .w(200.0)
                    .accessibility_label("Name")
                    .value(self.first.borrow().clone())
                    .on_change(move |text| {
                        *first.borrow_mut() = text.to_string();
                        first_changed.notify();
                    })
                    .on_blur(move || blurs.set(blurs.get() + 1)),
            )
            // No explicit id: a text area is still focusable and exposed.
            .child(
                text_area()
                    .w(200.0)
                    .h(60.0)
                    .accessibility_label("Notes")
                    .value(self.notes.borrow().clone())
                    .on_change(move |text| {
                        *notes.borrow_mut() = text.to_string();
                        notes_changed.notify();
                    }),
            )
    }
}

fn carets(session: &HeadlessViewSession<Editors>) -> usize {
    session
        .primitives()
        .iter()
        .filter(|primitive| {
            matches!(primitive, Primitive::Quad { bounds, .. }
                if (bounds.width() - CARET_WIDTH).abs() < 0.01)
        })
        .count()
}

fn click(session: &mut HeadlessViewSession<Editors>, point: Point) {
    session.pointer_down(point);
    session.pointer_up(point);
    session.frame().expect("frame after click");
}

fn type_char(session: &mut HeadlessViewSession<Editors>, key: KeyCode, ch: char) {
    session.dispatch_key_event(&KeyEvent::new(key, Modifiers::none()).with_char(ch));
    session.frame().expect("frame after typing");
}

#[test]
fn controlled_input_keeps_its_caret_after_the_view_renders_again() {
    let mut session = mount_view(Size::new(300.0, 200.0), Editors::new()).expect("mount");
    click(&mut session, Point::new(50.0, 25.0));
    assert_eq!(carets(&session), 1);

    type_char(&mut session, KeyCode::A, 'a');

    assert_eq!(
        carets(&session),
        1,
        "typing rebuilt the input without its caret"
    );
}

#[test]
fn caret_and_blur_follow_focus_to_a_text_area_without_an_id() {
    let editors = Editors::new();
    let (notes, first_blurs) = (Rc::clone(&editors.notes), Rc::clone(&editors.first_blurs));
    let mut session = mount_view(Size::new(300.0, 200.0), editors).expect("mount");
    click(&mut session, Point::new(50.0, 25.0));
    type_char(&mut session, KeyCode::A, 'a');

    click(&mut session, Point::new(50.0, 90.0));
    type_char(&mut session, KeyCode::B, 'b');

    assert_eq!(notes.borrow().as_str(), "b");
    assert_eq!(
        carets(&session),
        1,
        "only the focused editor paints a caret"
    );
    assert_eq!(first_blurs.get(), 1);
    let tree = session.accessibility_tree().expect("accessibility tree");
    let mut stack: Vec<_> = tree.roots().iter().collect();
    let mut area = None;
    while let Some(node) = stack.pop() {
        if node.a11y_label() == Some("Notes") {
            area = Some(node);
        }
        stack.extend(node.a11y_children());
    }
    let area = area.expect("a text area without an id is exposed");
    assert_eq!(area.a11y_role(), AccessibilityRole::TextInput);
    assert!(area.a11y_multiline());
    assert!(area.a11y_focused());
}

#[test]
fn disabled_root_editors_release_focus_until_the_user_returns() {
    fn check<E: Element>(field: impl Fn(bool) -> E) {
        let disabled = Cell::new(false);
        let mut s = rui::testing::mount(Size::new(280.0, 80.0), |_| field(disabled.get())).unwrap();
        let tab = KeyEvent::new(KeyCode::Tab, Modifiers::none());
        let typing = KeyEvent::new(KeyCode::A, Modifiers::none()).with_char('a');
        let has_caret = |scene: &[Primitive]| {
            scene.iter().any(|p| {
            matches!(p, Primitive::Quad { bounds, .. } if (bounds.width() - CARET_WIDTH).abs() < 0.01)
        })
        };
        assert!(s.dispatch_key_event(&tab));
        s.frame().unwrap();
        let id = s.focused_element().unwrap();
        assert!(has_caret(s.primitives()));
        disabled.set(true);
        s.app_context_mut().request_rebuild();
        s.frame().unwrap();
        let tree = s.accessibility_tree().unwrap();
        let node = tree.find(id).unwrap();
        assert!(!node.a11y_enabled());
        assert!(!node.a11y_focused());
        assert_eq!(s.focused_element(), None);
        assert!(!has_caret(s.primitives()));
        disabled.set(false);
        s.app_context_mut().request_rebuild();
        s.frame().unwrap();
        assert!(!s.dispatch_key_event(&typing));
        assert_eq!(
            s.accessibility_tree()
                .unwrap()
                .find(id)
                .unwrap()
                .a11y_value(),
            Some("")
        );
        assert!(s.dispatch_key_event(&tab));
        assert!(s.dispatch_key_event(&typing));
        s.frame().unwrap();
        assert!(has_caret(s.primitives()));
        assert_eq!(
            s.accessibility_tree()
                .unwrap()
                .find(id)
                .unwrap()
                .a11y_value(),
            Some("a")
        );
    }
    check(|disabled| {
        input()
            .id("field")
            .accessibility_label("Name")
            .disabled(disabled)
    });
    check(|disabled| {
        text_area()
            .id("field")
            .accessibility_label("Notes")
            .disabled(disabled)
    });
}

#[test]
fn app_focus_blurs_the_previous_editor_before_focusing_in_either_direction() {
    for in_list in [false, true] {
        let name = ElementId::new();
        let notes = ElementId::new();
        let calls = Rc::new(RefCell::new(Vec::new()));
        let mut session = rui::testing::mount(Size::new(280.0, 140.0), |_| {
            let record = |label| {
                let calls = Rc::clone(&calls);
                move || calls.borrow_mut().push(label)
            };
            let first = input()
                .id(name)
                .accessibility_label("Name")
                .on_focus(record("focus name"))
                .on_blur(record("blur name"));
            let second = text_area()
                .id(notes)
                .accessibility_label("Notes")
                .on_focus(record("focus notes"))
                .on_blur(record("blur notes"));
            if in_list {
                div().child(rui::elements::list().no_marker().item(first).item(second))
            } else {
                div().flex_col().child(first).child(second)
            }
        })
        .unwrap();
        for id in [name, notes, name] {
            session.app_context_mut().focus(id);
            session.frame().unwrap();
            assert_eq!(session.focused_element(), Some(id));
        }
        assert_eq!(
            *calls.borrow(),
            [
                "focus name",
                "blur name",
                "focus notes",
                "blur notes",
                "focus name"
            ]
        );
    }
}

#[test]
fn losing_editability_cancels_marked_text_before_the_next_composition() {
    use TextInputEvent::{BeginComposition, CommitComposition};
    use rui::testing::headless_app;

    for multiline in [false, true] {
        for disabled in [false, true] {
            let mut app = headless_app();
            let id = ElementId::new();
            let locked = Rc::new(Cell::new(false));
            let value = Rc::new(RefCell::new(String::from("原")));
            let model = Rc::clone(&value);
            let lock = Rc::clone(&locked);
            let on_change = move |text: &str| *model.borrow_mut() = text.to_owned();
            let current = Rc::clone(&value);
            let window = if multiline {
                app.open_window(WindowOptions::default(), move |_| {
                    text_area()
                        .id(id)
                        .accessibility_label("Notes")
                        .value(current.borrow().clone())
                        .read_only(lock.get() && !disabled)
                        .disabled(lock.get() && disabled)
                        .on_change(on_change.clone())
                })
            } else {
                app.open_window(WindowOptions::default(), move |_| {
                    input()
                        .id(id)
                        .accessibility_label("Name")
                        .value(current.borrow().clone())
                        .read_only(lock.get() && !disabled)
                        .disabled(lock.get() && disabled)
                        .on_change(on_change.clone())
                })
            }
            .unwrap();
            let tab = KeyEvent::new(KeyCode::Tab, Modifiers::none());
            assert!(app.dispatch_key_event(window, &tab).unwrap());
            assert!(
                app.dispatch_text_input_event(window, &BeginComposition("pin".into()))
                    .unwrap()
            );
            assert_eq!(&*value.borrow(), "原pin");

            locked.set(true);
            app.app_context_mut().request_rebuild();
            app.frame().unwrap();
            assert_eq!(
                app.focused_element(window).unwrap(),
                (!disabled).then_some(id)
            );
            let tree = app.accessibility_tree(window).unwrap();
            let node = tree.find(id).unwrap();
            assert_eq!(node.a11y_value(), Some("原"));
            assert!(node.a11y_text_composition().is_none());
            app.dispatch_text_input_event(window, &CommitComposition("拼".into()))
                .unwrap();
            assert_eq!(&*value.borrow(), "原");

            locked.set(false);
            app.app_context_mut().request_rebuild();
            app.frame().unwrap();
            if disabled {
                assert!(app.dispatch_key_event(window, &tab).unwrap());
            }
            assert!(
                app.dispatch_text_input_event(window, &BeginComposition("new".into()))
                    .unwrap()
            );
            assert_eq!(&*value.borrow(), "原new");
        }
    }
}

#[test]
fn a_moved_read_only_editor_keeps_focus_after_cancelling_its_mark() {
    use rui::elements::{AnyElement, VirtualListHandle, virtual_list};
    use rui::testing::headless_app;

    for multiline in [false, true] {
        for (moved, replacement) in [(false, None), (true, Some("server")), (true, None)] {
            let mut app = headless_app();
            let handle = VirtualListHandle::new();
            let id = ElementId::named("draft");
            let value = Rc::new(RefCell::new(String::from("原")));
            let model = value.clone();
            let locked = Rc::new(Cell::new(false));
            let read_only = locked.clone();
            let window = app
                .open_window(WindowOptions::new().size(240.0, 80.0), move |_| {
                    let locked = read_only.get();
                    let model = model.clone();
                    virtual_list(&handle, 2, 40.0, move |index| -> AnyElement {
                        if index != usize::from(locked && moved) {
                            return input()
                                .id("neighbor")
                                .accessibility_label("Neighbor")
                                .into();
                        }
                        let text = model.borrow().clone();
                        let target = model.clone();
                        let changed = move |s: &str| *target.borrow_mut() = s.to_owned();
                        if multiline {
                            text_area()
                                .id(id)
                                .h(40.0)
                                .accessibility_label("Draft")
                                .value(text)
                                .read_only(locked)
                                .on_change(changed)
                                .into()
                        } else {
                            input()
                                .id(id)
                                .accessibility_label("Draft")
                                .value(text)
                                .read_only(locked)
                                .on_change(changed)
                                .into()
                        }
                    })
                    .w(240.0)
                    .h(80.0)
                })
                .unwrap();
            app.click(window, Point::new(80.0, 20.0)).unwrap();
            assert!(
                app.dispatch_text_input_event(
                    window,
                    &TextInputEvent::BeginComposition("pin".into())
                )
                .unwrap()
            );
            assert_eq!(&*value.borrow(), "原pin");

            if let Some(text) = replacement {
                *value.borrow_mut() = text.to_owned();
            }
            locked.set(true);
            app.app_context_mut().request_rebuild();
            app.frame().unwrap();

            let tree = app.accessibility_tree(window).unwrap();
            let editor = tree.find(id).unwrap();
            assert_eq!(editor.a11y_value(), Some(replacement.unwrap_or("原")));
            assert!(editor.a11y_text_composition().is_none());
            assert_eq!(
                app.focused_element(window).unwrap(),
                replacement.is_none().then_some(id)
            );
        }
    }
}
