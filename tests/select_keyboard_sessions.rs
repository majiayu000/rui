use rui::ElementId;
use rui::advanced_ui::Select;
use rui::core::event::{KeyCode, KeyEvent, Modifiers};
use rui::core::geometry::Size;
use rui::testing::{HeadlessSession, mount};

const SELECT: ElementId = ElementId(7_451);

fn fruit(_: &mut rui::core::AppContext) -> Select {
    Select::new(
        "Fruit",
        [
            ("apple", "Apple"),
            ("banana", "Banana"),
            ("blueberry", "Blueberry"),
            ("cherry", "Cherry"),
        ],
        "apple",
    )
    .id(SELECT)
}

fn press<F>(session: &mut HeadlessSession<F, Select>, code: KeyCode, character: Option<char>)
where
    F: FnMut(&mut rui::core::AppContext) -> Select,
{
    let mut event = KeyEvent::new(code, Modifiers::none());
    event.char = character;
    assert!(session.dispatch_key_event(&event), "unhandled {code:?}");
}

fn expanded<F>(session: &HeadlessSession<F, Select>) -> bool
where
    F: FnMut(&mut rui::core::AppContext) -> Select,
{
    session
        .accessibility_tree()
        .expect("select accessibility tree")
        .find(SELECT)
        .expect("select node")
        .a11y_expanded()
        .expect("expanded state")
}

fn selected<F>(session: &HeadlessSession<F, Select>) -> String
where
    F: FnMut(&mut rui::core::AppContext) -> Select,
{
    session
        .accessibility_tree()
        .expect("select accessibility tree")
        .find(SELECT)
        .expect("select node")
        .a11y_value()
        .expect("selected label")
        .to_owned()
}

#[test]
fn escape_ends_search_so_space_reopens_the_select() {
    let mut session = mount(Size::new(320.0, 280.0), fruit).expect("headless select");
    press(&mut session, KeyCode::Tab, None);
    press(&mut session, KeyCode::B, Some('b'));
    assert!(expanded(&session));
    press(&mut session, KeyCode::Escape, None);
    assert!(!expanded(&session));
    assert_eq!(session.focused_element(), Some(SELECT));
    press(&mut session, KeyCode::Space, None);
    assert!(expanded(&session));
}

#[test]
fn committing_a_choice_does_not_pollute_the_next_type_ahead_search() {
    let mut session = mount(Size::new(320.0, 280.0), fruit).expect("headless select");
    press(&mut session, KeyCode::Tab, None);
    press(&mut session, KeyCode::B, Some('b'));
    press(&mut session, KeyCode::L, Some('l'));
    press(&mut session, KeyCode::Enter, None);
    assert!(!expanded(&session));
    assert_eq!(selected(&session), "Blueberry");
    press(&mut session, KeyCode::C, Some('c'));
    press(&mut session, KeyCode::Enter, None);
    assert!(!expanded(&session));
    assert_eq!(selected(&session), "Cherry");
}
